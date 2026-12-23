/* ── api.js — the renderer ↔ Rust IPC surface (all invoke/listen calls) ────── */

/* ── Tauri IPC Shim ────────────────────────────────────────────────────────*/
let pendingOperations = 0;
export const hasPendingOperations = () => pendingOperations > 0;
export const invoke = async (...args) => {
  pendingOperations++;
  try { return await window.__TAURI__.core.invoke(...args); }
  finally { pendingOperations--; }
};
export const listen = window.__TAURI__.event.listen;
window.vault = {
  getGames: () => invoke('get_games'),
  addGame: (data) => invoke('add_game', { name: data.name, exePath: data.exePath || null, wallpaper: data.wallpaper || null, logoPath: data.logoPath || null, fontFamily: data.fontFamily || null, fontColor: data.fontColor || null, savePath: data.savePath || null, launchTarget: data.launchTarget || null }),
  updateGame: (id, updates) => invoke('update_game', { id, updates }),
  detectLaunchTarget: (exePath) => invoke('detect_launch_target', { exePath }),
  deleteGame: (id) => invoke('delete_game', { id }),
  pickExe: () => invoke('pick_exe'),
  pickSaveFolder: () => invoke('pick_save_folder'),
  pickWallpaper: (gameId) => invoke('pick_wallpaper', { gameId }),
  pickLogo: (gameId) => invoke('pick_logo', { gameId }),
  launchGame: (gameId) => invoke('launch_game', { gameId }),
  listSessions: () => invoke('list_sessions'),
  getSystemFonts: () => invoke('get_system_fonts'),
  onPlaytimeUpdated: async (cb) => await listen('playtime-updated', (event) => cb(event.payload)),
  windowMinimize: () => invoke('window_minimize'),
  windowMaximize: () => invoke('window_maximize'),
  windowClose: () => invoke('window_close'),
  windowStartDragging: () => invoke('window_start_dragging'),
  quitApp: () => invoke('quit_app'),
  systemSleep: () => invoke('system_sleep'),
  systemShutdown: () => invoke('system_shutdown'),
  getGameBackups: (gameId) => invoke('get_game_backups', { gameId }),
  restoreBackup: (gameId, backupName) => invoke('restore_backup', { gameId, backupName }),
  surveySaveFolders: () => invoke('survey_save_folders'),
  proposeSaveFolder: (gameId) => invoke('propose_save_folder', { gameId }),
  relinkSaveFolders: () => invoke('relink_save_folders'),
  planSaveImport: (sourceDir) => invoke('plan_save_import', { sourceDir: sourceDir || null }),
  bringSavesAcross: (sourceDir) => invoke('bring_saves_across', { sourceDir: sourceDir || null }),
  backupLibrary: () => invoke('backup_library'),
  restoreLibrary: () => invoke('restore_library'),
  listLibrarySnapshots: () => invoke('list_library_snapshots'),
  restoreLibrarySnapshot: (name) => invoke('restore_library_snapshot', { name }),
  fetchMetadata: (name) => invoke('fetch_metadata', { name }),
  getSettings: () => invoke('get_settings'),
  setSettings: async (data) => {
    const current = await invoke('get_settings');
    return invoke('set_settings', { settings: { ...current, ...data.settings } });
  },
  confirmClose: (choice, remember) => invoke('confirm_close', { choice, remember }),
  openLogsFolder: () => invoke('open_logs_folder'),
  openExternalUrl: (url) => invoke('open_external_url', { url }),
  getAllBackups: () => invoke('get_all_backups'),
  deleteGameBackups: (gameId) => invoke('delete_game_backups', { gameId }),
  importSteamLibrary: () => invoke('import_steam_library'),
  importEpicLibrary: () => invoke('import_epic_library'),
  importGogLibrary: () => invoke('import_gog_library'),
  getDisplayInfo: () => invoke('get_display_info'),
  sgdbSearchGames: (query) => invoke('sgdb_search_games', { query }),
  sgdbArt: (gameId, kind, page, limit) => invoke('sgdb_art', { gameId, kind, page, limit }),
  discoverUninstallers: (gameId) => invoke('discover_uninstallers', { gameId }),
  runUninstallerCandidate: (gameId, candidateId) => invoke('run_uninstaller_candidate', { gameId, candidateId }),
  autoArtForGame: (gameId) => invoke('auto_art_for_game', { gameId }),
  sweepArt: () => invoke('sweep_art'),
  validateSgdbKey: (key) => invoke('validate_sgdb_key', { key }),
  artStatus: () => invoke('art_status'),
  setGameSgdbId: (gameId, sgdbId) => invoke('set_game_sgdb_id', { gameId, sgdbId }),
  verifySaveBackups: () => invoke('verify_save_backups'),
  checkForUpdate: () => invoke('check_for_update'),
  previewArt: (name) => invoke('preview_art', { name }),
  getDiscoveryState: () => invoke('get_discovery_state'),
  discoveryAddFolder: (path) => invoke('discovery_add_folder', { path }),
  discoveryRemoveFolder: (path) => invoke('discovery_remove_folder', { path }),
  discoverySetEnabled: (enabled) => invoke('discovery_set_enabled', { enabled }),
  discoverGames: () => invoke('discover_games'),
  recordDiscoveryDecision: (candidate, state) => invoke('record_discovery_decision', { candidate, state }),
  clearDiscoveryDecision: (key) => invoke('clear_discovery_decision', { key }),
  resetIgnoredDiscoveries: () => invoke('reset_ignored_discoveries'),
};
/* Resolve an asset path to a plain URL without touching an <img>. */
export function getSrcUrl(path) {
  if (!path) return null;
  if (path.startsWith('http://') || path.startsWith('https://')) return path;
  try { return window.__TAURI__.core.convertFileSrc(path); } catch { return path; }
}

export function getFileSrc(path, imgElement) {
  if (!path) return;
  if (path.startsWith('http://') || path.startsWith('https://')) {
    imgElement.src = path;
  } else {
    imgElement.src = window.__TAURI__.core.convertFileSrc(path);
  }
}

