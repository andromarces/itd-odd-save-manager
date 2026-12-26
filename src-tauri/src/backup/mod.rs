mod cleanup;
mod common;
mod create;
mod data;
mod hashing;
mod index;
mod listing;
mod notes;
mod path_check;
mod restore;

#[cfg(test)]
mod tests;

// Re-export public API to maintain compatibility or ease of use
pub use cleanup::{delete_backups_batch, delete_verified_backup};
pub use data::BackupInfo;
pub use listing::{ListingError, get_backups, get_backups_for_games};
pub use notes::{set_backup_lock, set_backup_note};
pub use restore::restore_backup;

// Internal exports needed for other modules
pub(crate) use common::BACKUP_DIR_NAME;
pub(crate) use create::{perform_backup_for_game_internal, remove_stale_staging_dirs};
pub(crate) use index::{ensure_backup_root, load_index, lock_store, save_index};
pub(crate) use path_check::verify_backup_path;

// Exports for the tests of other modules
#[cfg(test)]
pub(crate) use cleanup::enforce_backup_limit;
#[cfg(test)]
pub(crate) use index::BackupIndex;
#[cfg(test)]
pub(crate) use listing::{FAILING_GAMES, sort_newest_first};
