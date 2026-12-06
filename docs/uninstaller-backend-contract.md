# Uninstaller and removal backend contract

The policy and orchestration live in `silo-core::removal`; the operating-system
work lives in `silo-platform::removal`. Tauri and Iced call the same service, so
neither frontend owns path policy or deletion logic.

## Uninstaller discovery

`discover_uninstallers(game_id)` returns one-time opaque candidate IDs for
executable-looking uninstaller files directly in the canonical game root. A new
scan replaces only that game's prior tokens; tokens for other games remain until
TTL expiry or global capacity eviction. The cache is bounded to 512 entries and
tokens expire after five minutes.

## Uninstaller execution

`launch_uninstaller(game_id, candidate_id)` consumes the token before
validation, checks game ownership and the unchanged canonical root, then
revalidates containment, regular-file status, supported executable extension,
size, modification time, and file identity. Unix identity is `(device, inode)`;
Windows identity uses volume serial and file index when the OS supplies them.
Windows reparse-point candidates are rejected.

Immediately before spawning, the backend opens the path and compares
metadata/identity from that same open handle to the scanned identity. On Windows
it also rejects `FILE_ATTRIBUTE_REPARSE_POINT` on the held handle and opens with
sharing that denies write and delete/rename replacement while the handle remains
alive through process creation. **Residual limitation:** `std::process::Command`
still launches by pathname, not by the verified handle; this is not a fully
handle-based launch and remains dependent on Windows pathname resolution
semantics. Use only in trusted game directories.

No arguments are supplied to the child process, and no shell is used. Discovery
output includes the filename and relative path for display; callers must pass
the opaque candidate ID, not construct executable paths. The service returns as
soon as the process exists; `UninstallerProcess::wait` reports the exit status,
which the caller separates from "the uninstall succeeded" by re-checking whether
the installation is still present afterwards.

## Remove from SILO

`remove_from_library(game_id)` deletes only the matching library record through
the locked store. Installation files, artwork and SaveGuard archives are not
touched. Removing a record that is already absent is treated as the requested
end state and succeeds.

## Permanent game-folder deletion policy

`plan_delete_installation(games, game_id, policy)` derives the target only from
the matching library record's configured `exePath`; it does not accept a
caller-supplied filesystem path. Deletion is allowed only when the executable
path is absolute, resolves to an existing regular file, and its canonical parent
can be established. The target leaf itself must identify the game; a matching
ancestor does not establish ownership (so an ordinary `Games/Example Game`
layout is accepted only because `Example Game` is the leaf). Generic/shared leaf
names such as `Games`, `SteamApps`, `Common`, `Applications`, `Apps`,
`Program Files`, and `Library` are refused independently of game-name matching.

Filesystem volume roots are refused. Targets equal to or beneath named OS,
system and program-install roots are refused, as are SILO's own data, backup and
executable directories. The home/profile directory itself and its `Desktop`,
`Documents`, `Downloads`, `Videos`, `Pictures`, and `Music` directories
(including descendants) are refused; other ordinary home descendants such as
`HOME/Games/Example Game` are not rejected merely because they are beneath the
home directory. A target containing another registered game's configured
executable, or being an ancestor or descendant of another game's install root,
is refused. Any symlink or Windows reparse-point component in the configured
path or resolved target is refused. All containment checks are component-based
and case-insensitive on Windows, after stripping the Windows verbatim path
prefix from canonical paths.

"Valid game-folder delete" therefore means deleting only that verified dedicated
game directory, not the common library containing it. If the executable or
install root is missing, non-absolute, linked, or otherwise ambiguous, the
backend fails closed with an actionable error; UI confirmation does not override
these checks.

`delete_installation(plan, ...)` removes entries itself rather than calling
`remove_dir_all`: links are removed as links and never followed, the root's
identity is re-checked immediately before the root itself is removed, and a
`DeletionReport` states what was removed, the first failure, and whether the
deletion completed. The library record is removed only after a complete
deletion; a partial result leaves the record and reports the remaining paths.

This remains pathname-based protection: the final re-resolution, identity
re-check and checks narrow but do not eliminate races between validation and the
last removal; deletion is not handle-relative, and filesystem changes in that
interval may still redirect or alter the affected tree.

## Frontends

Tauri's `delete_game` and `delete_game_folder` delegate to these services while
keeping their IPC signatures. Iced presents the three operations behind the
900 ms hold, gives the uninstaller and permanent deletion their own confirmation,
and returns to browsing only after the service reports success.
