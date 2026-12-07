export type ProviderKind = "telegram";

export type AccountAuthMethod = "qr_code" | "phone_number";

export type AccountStatus =
  | { state: "disconnected" }
  | { state: "connecting" }
  | { state: "waiting_qr_scan"; qr_link: string; qr_svg: string }
  | { state: "waiting_phone_approval" }
  | { state: "waiting_code"; phone_hint: string; code_type: string }
  | { state: "waiting_password"; hint: string }
  | { state: "connected" }
  | { state: "failed"; reason: string };

export interface AccountRecord {
  id: string;
  provider: ProviderKind;
  display_name: string;
  username: string | null;
  phone_masked: string | null;
  telegram_user_id: number | null;
  session_dir: string;
  status: AccountStatus;
  created_at: string;
  last_connected_at: string | null;
}

export interface TelegramApiCredentialStatus {
  configured: boolean;
  source: string;
  api_id_masked: string | null;
}

export type DriveStatus = "disconnected" | "connecting" | "mounted" | "error";

export interface MountConfig {
  windows_drive_letter: string | null;
  linux_mount_point: string | null;
  macos_mount_name: string | null;
  android_display_name: string | null;
}

export interface DriveRecord {
  id: string;
  name: string;
  provider: ProviderKind;
  account_id: string;
  remote_container_id: string;
  mount_config: MountConfig;
  status: DriveStatus;
  status_message: string | null;
  created_at: string;
  last_activity_at: string | null;
}

export type NodeKind = "folder" | "file";

export interface VfsNode {
  id: string;
  drive_id: string;
  parent_id: string | null;
  name: string;
  kind: NodeKind;
  size_bytes: number;
  blake3_hash: string | null;
  mime_type: string | null;
  remote_message_id: number | null;
  remote_file_id: string | null;
  remote_unique_id: string | null;
  remote_container_id?: string | null;
  is_synced: boolean;
  created_at: string;
  modified_at: string;
}

export type TransferDirection = "upload" | "download";

export type TransferStatus =
  | "queued"
  | "in_progress"
  | "paused"
  | "verifying"
  | "completed"
  | "failed"
  | "cancelled";

export interface TransferRecord {
  id: string;
  drive_id: string;
  node_id: string | null;
  file_name: string;
  direction: TransferDirection;
  total_bytes: number;
  transferred_bytes: number;
  speed_bytes_per_sec: number;
  status: TransferStatus;
  error_message: string | null;
  local_path: string;
  blake3_hash: string | null;
  created_at: string;
  updated_at: string;
}

export interface ActivityEntry {
  id: string;
  drive_id: string | null;
  account_id: string | null;
  category: string;
  message: string;
  level: "info" | "warning" | "error";
  created_at: string;
}

export type ThemePreference = "system" | "dark" | "light";

export interface AppSettings {
  theme: ThemePreference;
  launch_on_startup: boolean;
  default_mount_drive_letter: string | null;
  max_cache_size_mb: number;
  cache_ttl_seconds: number;
  max_concurrent_transfers: number;
  enable_notifications: boolean;
  auto_download: boolean;
  log_level: string;
}

export interface OverviewStats {
  total_drives: number;
  mounted_drives: number;
  connected_accounts: number;
  total_accounts: number;
  active_uploads: number;
  active_downloads: number;
  cache_bytes_used: number;
}

export type AllmountEvent =
  | { type: "account_updated"; payload: AccountRecord }
  | { type: "account_removed"; payload: { account_id: string } }
  | { type: "drive_updated"; payload: DriveRecord }
  | { type: "drive_removed"; payload: { drive_id: string } }
  | { type: "drive_tree_changed"; payload: { drive_id: string; parent_id: string | null } }
  | { type: "transfer_updated"; payload: TransferRecord }
  | { type: "transfer_removed"; payload: { transfer_id: string } }
  | { type: "activity_logged"; payload: ActivityEntry };

export interface UploadDiagEntry {
  transfer_id: string;
  seq: number;
  event_type: string;
  transferred_bytes: number;
  total_bytes: number;
  percentage: number | null;
  status: string;
  timestamp: string;
  layer?: string;
  detail?: string;
}

export type NavSection =
  | "overview"
  | "drives"
  | "accounts"
  | "files"
  | "transfers"
  | "activity"
  | "settings"
  | "about";
