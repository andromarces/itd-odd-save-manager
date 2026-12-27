export interface AppConfig {
  save_path: string | null;
  auto_launch_game: boolean;
  auto_close: boolean;
  max_backups_per_game: number;
}

/** Whether Steam starts this app with the game. `other_copy`: it starts a copy at another path. */
export type SteamLaunch = "on" | "off" | "other_copy";

export interface SteamAccount {
  id: string;
  name: string;
}

export interface BackupInfo {
  path: string;
  filename: string;
  original_filename: string;
  modified: string;
  game_number: number;
  locked: boolean;
  hash: string;
  note?: string | null;
}

/** The backups of the configured save folder, with the path they were listed from. */
export interface BackupList {
  save_path: string | null;
  backups: BackupInfo[];
}

export type StatusType = "info" | "success" | "error";
