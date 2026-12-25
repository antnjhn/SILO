//! SteamGridDB access shared by both frontends.
//!
//! The decisions (title matching, ordering, which still image is usable, the
//! file name an applied image gets) live in [`silo_core::metadata`]. This module
//! performs the requests and writes a chosen image into the artwork folder.
//!
//! The client is blocking on purpose. The Iced application runs it inside
//! `Task::perform`, on a worker thread, and the Tauri commands wrap it in
//! `spawn_blocking`; neither frontend has to own an async runtime just to fetch
//! artwork. Every request has a connect and a total timeout, and the API key is
//! only ever placed in an `Authorization` header — never in a URL, an error
//! message or a log line.

use std::path::{Path, PathBuf};
use std::time::Duration;

use silo_core::metadata::{
    self, normalize_art_kind, parse_sgdb_art_page, parse_sgdb_game_list, MetadataError, SgdbArt,
    SgdbArtPage, SgdbGame, SGDB_DEFAULT_LIMIT, SGDB_MAX_LIMIT,
};

/// The largest artwork SILO will store. The desktop application used the same
/// limit for a wallpaper.
pub const MAX_ARTWORK_BYTES: u64 = 15 * 1024 * 1024;

/// A SteamGridDB session: one pooled client and one API key.
#[derive(Debug, Clone)]
pub struct SteamGridDb {
    base: String,
    key: String,
    client: reqwest::blocking::Client,
}

impl SteamGridDb {
    /// Build a client for `key`. An empty key is [`MetadataError::NoApiKey`],
    /// which the interface turns into "add your key in Settings".
    pub fn new(key: impl Into<String>) -> Result<Self, MetadataError> {
        Self::with_base_url(key, metadata::SGDB_BASE)
    }

    /// The same client against another base URL. Tests use a loopback fixture;
    /// nothing else should.
    pub fn with_base_url(
        key: impl Into<String>,
        base: impl Into<String>,
    ) -> Result<Self, MetadataError> {
        let key = key.into().trim().to_string();
        if key.is_empty() {
            return Err(MetadataError::NoApiKey);
        }
        let client = artwork_client()?;
        Ok(Self {
            base: base.into().trim_end_matches('/').to_string(),
            key,
            client,
        })
    }

    /// Check a key without downloading anything. A 401/403 is reported as a
    /// rejected key so the settings screen can say exactly that.
    pub fn validate_key(key: &str) -> Result<String, MetadataError> {
        let client = Self::new(key)?;
        let response = client
            .client
            .get(format!(
                "{}/search/autocomplete/{}",
                client.base,
                urlencoding::encode("portal")
            ))
            .header("Authorization", format!("Bearer {}", client.key))
            .send()
            .map_err(|error| MetadataError::Network(error.to_string()))?;
        let status = response.status();
        if status.is_success() {
            return Ok("Key works.".to_string());
        }
        Err(status_error(status.as_u16()))
    }

    fn get_json(&self, url: &str) -> Result<serde_json::Value, MetadataError> {
        let response = self
            .client
            .get(url)
            .header("Authorization", format!("Bearer {}", self.key))
            .send()
            .map_err(|error| MetadataError::Network(error.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(status_error(status.as_u16()));
        }
        response
            .json::<serde_json::Value>()
            .map_err(|error| MetadataError::Malformed(error.to_string()))
    }

    /// Search games by title, ordered the way the picker shows them.
    pub fn search_games(&self, query: &str) -> Result<Vec<SgdbGame>, MetadataError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!(
            "{}/search/autocomplete/{}",
            self.base,
            urlencoding::encode(query)
        );
        let json = self.get_json(&url)?;
        Ok(metadata::order_sgdb_games(
            query,
            parse_sgdb_game_list(&json),
        ))
    }

    /// One page of a game's artwork catalogue.
    pub fn art(
        &self,
        game_id: &str,
        kind: &str,
        page: u32,
        limit: u32,
    ) -> Result<SgdbArtPage, MetadataError> {
        let kind = normalize_art_kind(kind)
            .map_err(|_| MetadataError::UnsupportedKind(kind.trim().to_string()))?;
        let limit = if limit == 0 {
            SGDB_DEFAULT_LIMIT
        } else {
            limit.clamp(1, SGDB_MAX_LIMIT)
        };
        let url = format!(
            "{}/{}/game/{}?page={}&limit={}",
            self.base,
            kind,
            game_id.trim(),
            page,
            limit
        );
        let url = if kind == "logos" {
            format!("{url}&types=static,animated")
        } else {
            url
        };
        let json = self.get_json(&url)?;
        Ok(parse_sgdb_art_page(&json, page, limit))
    }

    /// Download the bytes of a chosen art. The URL is a CDN asset, so no key is
    /// sent with it. A response larger than [`MAX_ARTWORK_BYTES`] is refused
    /// before it is read into memory.
    pub fn download(&self, url: &str) -> Result<Vec<u8>, MetadataError> {
        download_bytes(&self.client, url)
    }

    /// Fetch the first still art of `kind` for a game, if there is one.
    pub fn first_static_art(
        &self,
        game_id: &str,
        kind: &str,
    ) -> Result<Option<SgdbArt>, MetadataError> {
        let page = self.art(game_id, kind, 0, SGDB_DEFAULT_LIMIT)?;
        Ok(metadata::first_static_art(page.arts))
    }
}

/// One pooled client with the artwork timeouts and user agent.
fn artwork_client() -> Result<reqwest::blocking::Client, MetadataError> {
    reqwest::blocking::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|error| MetadataError::Network(error.to_string()))
}

/// Fetch a CDN asset with no API key, refusing anything over the size cap
/// before it is read into memory.
fn download_bytes(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>, MetadataError> {
    let response = client
        .get(url)
        .send()
        .map_err(|error| MetadataError::Network(error.to_string()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(MetadataError::Http(status.as_u16()));
    }
    if let Some(length) = response.content_length() {
        if length > MAX_ARTWORK_BYTES {
            return Err(MetadataError::TooLarge(length));
        }
    }
    let bytes = response
        .bytes()
        .map_err(|error| MetadataError::Network(error.to_string()))?;
    if bytes.len() as u64 > MAX_ARTWORK_BYTES {
        return Err(MetadataError::TooLarge(bytes.len() as u64));
    }
    Ok(bytes.to_vec())
}

/// Download artwork stored as a plain URL (an `http`/`https` logo path kept in
/// the library record). No API key is needed: the CDN URL is the whole address.
/// This is what the reference's `<img src="https://…">` does.
pub fn fetch_artwork(url: &str) -> Result<Vec<u8>, MetadataError> {
    let client = artwork_client()?;
    download_bytes(&client, url)
}

fn status_error(status: u16) -> MetadataError {
    if status == 401 || status == 403 {
        MetadataError::RejectedApiKey
    } else {
        MetadataError::Http(status)
    }
}

/// Write downloaded artwork into the wallpapers folder under the same name the
/// desktop application uses, returning the stored path.
pub fn store_artwork(
    wallpapers_dir: &Path,
    game_id: &str,
    kind: &str,
    art: &SgdbArt,
    bytes: &[u8],
) -> Result<PathBuf, MetadataError> {
    if bytes.is_empty() {
        return Err(MetadataError::Malformed(
            "the downloaded image is empty".to_string(),
        ));
    }
    std::fs::create_dir_all(wallpapers_dir)
        .map_err(|error| MetadataError::Io(error.to_string()))?;
    let extension = metadata::art_extension(&art.url, &art.mime);
    let name = metadata::artwork_file_name(game_id, kind, extension);
    let path = wallpapers_dir.join(name);
    // Written beside the destination first, so a failed write cannot leave a
    // half image where the interface will try to decode it.
    let partial = path.with_extension(format!("{extension}.partial"));
    std::fs::write(&partial, bytes).map_err(|error| MetadataError::Io(error.to_string()))?;
    std::fs::rename(&partial, &path).map_err(|error| MetadataError::Io(error.to_string()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    /// Serves one canned HTTP response on loopback and returns its base URL.
    fn fixture(status: &'static str, body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0u8; 2048];
                let _ = stream.read(&mut request);
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        format!("http://{address}")
    }

    #[test]
    fn an_empty_key_is_refused_before_any_request() {
        assert_eq!(SteamGridDb::new("  ").unwrap_err(), MetadataError::NoApiKey);
    }

    #[test]
    fn a_search_response_is_parsed_and_ordered() {
        let base = fixture(
            "200 OK",
            r#"{"success":true,"data":[{"id":2,"name":"Portal 2","release_date":"2011-04-19"},{"id":1,"name":"Portal","release_date":"2007-10-10"}]}"#,
        );
        let client = SteamGridDb::with_base_url("key", base).unwrap();
        let games = client.search_games("Portal").unwrap();
        assert_eq!(games[0].id, "1");
        assert_eq!(games[0].year.as_deref(), Some("2007"));
        assert_eq!(games.len(), 2);
    }

    #[test]
    fn an_art_page_keeps_the_native_size_and_the_kind_is_validated() {
        let base = fixture(
            "200 OK",
            r#"{"data":[{"id":5,"url":"https://cdn/a.png","thumb":"https://cdn/t.png","width":1920,"height":620,"mime":"image/png"}],"page":0,"limit":50,"total":1}"#,
        );
        let client = SteamGridDb::with_base_url("key", base).unwrap();
        let page = client.art("7", "heroes", 0, 0).unwrap();
        assert_eq!(page.arts[0].width, 1920);
        let client = SteamGridDb::with_base_url("key", "http://127.0.0.1:1").unwrap();
        assert!(matches!(
            client.art("7", "banners", 0, 0).unwrap_err(),
            MetadataError::UnsupportedKind(_)
        ));
    }

    #[test]
    fn a_rejected_key_is_reported_as_such() {
        let base = fixture("401 Unauthorized", r#"{"success":false}"#);
        let client = SteamGridDb::with_base_url("bad", base).unwrap();
        assert_eq!(
            client.search_games("Portal").unwrap_err(),
            MetadataError::RejectedApiKey
        );
    }

    #[test]
    fn artwork_is_stored_under_the_desktop_name_and_replaces_cleanly() {
        let root = std::env::temp_dir().join(format!(
            "silo-art-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let art = SgdbArt {
            id: 1,
            url: "https://cdn/a.png".to_string(),
            thumb: "https://cdn/a.png".to_string(),
            width: 1,
            height: 1,
            mime: "image/png".to_string(),
            style: None,
            author: None,
            animated: false,
        };
        let path = store_artwork(&root, "game-1", "logos", &art, b"png-bytes").unwrap();
        assert_eq!(
            path.file_name().unwrap().to_string_lossy(),
            "logo_game-1.png"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"png-bytes");
        assert_eq!(
            std::fs::read_dir(&root).unwrap().count(),
            1,
            "no partial left"
        );
        // An empty body is never published as artwork.
        assert!(store_artwork(&root, "game-1", "heroes", &art, b"").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
