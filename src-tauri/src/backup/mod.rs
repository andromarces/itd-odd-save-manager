pub mod cleanup;
pub mod common;
pub mod create;
pub mod data;
pub mod hashing;
pub mod index;
pub mod listing;
pub mod notes;
pub mod path_check;
pub mod restore;

#[cfg(test)]
mod tests;

// Re-export public API to maintain compatibility or ease of use
pub use cleanup::{delete_backup, delete_backups_batch};
pub use data::BackupInfo;
pub use listing::{ListingError, get_backups, get_backups_for_games};
pub use notes::{set_backup_lock, set_backup_note};
pub use restore::restore_backup;

// Internal exports needed for other modules
pub(crate) use create::{perform_backup_for_game_internal, remove_stale_staging_dirs};
pub(crate) use index::{ensure_backup_root, load_index, lock_store, save_index};
pub(crate) use path_check::verify_backup_path;
