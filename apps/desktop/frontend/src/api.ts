import { invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  AccountAuthMethod,
  AccountRecord,
  ActivityEntry,
  AllmountEvent,
  AppSettings,
  DriveRecord,
  OverviewStats,
  TelegramApiCredentialStatus,
  TransferRecord,
  UploadDiagEntry,
  VfsNode,
} from "./types";

export const api = {
  getOverviewStats: () => invoke<OverviewStats>("get_overview_stats"),
  getTelegramApiStatus: () => invoke<TelegramApiCredentialStatus>("get_telegram_api_status"),
  saveTelegramApiCredentials: (apiId: number, apiHash: string) =>
    invoke<TelegramApiCredentialStatus>("save_telegram_api_credentials", { apiId, apiHash }),
  clearTelegramApiCredentials: () =>
    invoke<TelegramApiCredentialStatus>("clear_telegram_api_credentials"),

  listAccounts: () => invoke<AccountRecord[]>("list_accounts"),
  addTelegramAccount: (
    displayName: string | null,
    method: AccountAuthMethod,
    phoneNumber: string | null,
  ) => invoke<AccountRecord>("add_telegram_account", { displayName, method, phoneNumber }),
  reconnectAccount: (accountId: string) => invoke<AccountRecord>("reconnect_account", { accountId }),
  submitPhoneNumber: (accountId: string, phoneNumber: string) =>
    invoke<void>("submit_phone_number", { accountId, phoneNumber }),
  refreshQrCode: (accountId: string) => invoke<void>("refresh_qr_code", { accountId }),
  submitAuthCode: (accountId: string, code: string) =>
    invoke<void>("submit_auth_code", { accountId, code }),
  submitAuthPassword: (accountId: string, password: string) =>
    invoke<void>("submit_auth_password", { accountId, password }),
  disconnectAccount: (accountId: string) => invoke<void>("disconnect_account", { accountId }),
  logoutAccount: (accountId: string) => invoke<void>("logout_account", { accountId }),
  removeAccount: (accountId: string, deleteLocalSession: boolean) =>
    invoke<void>("remove_account", { accountId, deleteLocalSession }),

  listDrives: () => invoke<DriveRecord[]>("list_drives"),
  createDrive: (
    name: string,
    accountId: string,
    windowsDriveLetter: string | null,
    existingContainerId: string | null,
  ) =>
    invoke<DriveRecord>("create_drive", {
      name,
      accountId,
      windowsDriveLetter,
      existingContainerId,
    }),
  mountDrive: (driveId: string) => invoke<DriveRecord>("mount_drive", { driveId }),
  unmountDrive: (driveId: string) => invoke<DriveRecord>("unmount_drive", { driveId }),
  renameDrive: (driveId: string, newName: string) =>
    invoke<DriveRecord>("rename_drive", { driveId, newName }),
  updateDriveLetter: (driveId: string, driveLetter: string | null) =>
    invoke<DriveRecord>("update_drive_letter", { driveId, driveLetter }),
  removeDrive: (driveId: string) => invoke<void>("remove_drive", { driveId }),
  openDriveInExplorer: (driveId: string) => invoke<void>("open_drive_in_explorer", { driveId }),

  listDirectory: (driveId: string, parentId: string | null) =>
    invoke<VfsNode[]>("list_directory", { driveId, parentId }),
  createFolder: (driveId: string, parentId: string | null, name: string) =>
    invoke<VfsNode>("create_folder", { driveId, parentId, name }),
  renameNode: (driveId: string, nodeId: string, newName: string) =>
    invoke<VfsNode>("rename_node", { driveId, nodeId, newName }),
  deleteNode: (driveId: string, nodeId: string, deleteRemote: boolean) =>
    invoke<void>("delete_node", { driveId, nodeId, deleteRemote }),
  uploadFiles: (driveId: string, parentId: string | null, paths: string[]) =>
    invoke<VfsNode[]>("upload_files", { driveId, parentId, paths }),
  downloadFile: (driveId: string, nodeId: string, destinationPath: string) =>
    invoke<void>("download_file", { driveId, nodeId, destinationPath }),
  downloadFiles: (driveId: string, nodeIds: string[], destinationDir: string) =>
    invoke<number>("download_files", { driveId, nodeIds, destinationDir }),
  syncDriveFromRemote: (driveId: string) =>
    invoke<number>("sync_drive_from_remote", { driveId }),

  listTransfers: (limit = 200) => invoke<TransferRecord[]>("list_transfers", { limit }),
  pauseTransfer: (transferId: string) => invoke<void>("pause_transfer", { transferId }),
  resumeTransfer: (transferId: string) => invoke<void>("resume_transfer", { transferId }),
  cancelTransfer: (transferId: string) => invoke<void>("cancel_transfer", { transferId }),
  clearFinishedTransfers: () => invoke<number>("clear_finished_transfers"),

  listActivity: (limit = 200) => invoke<ActivityEntry[]>("list_activity", { limit }),
  getSettings: () => invoke<AppSettings>("get_settings"),
  saveSettings: (settings: AppSettings) => invoke<AppSettings>("save_settings", { settings }),
  clearCache: () => invoke<number>("clear_cache"),
  recordUploadDiag: (entry: UploadDiagEntry) => invoke<void>("record_upload_diag", { entry }),

  pickFiles: async (): Promise<string[]> => {
    const selected = await open({ multiple: true, directory: false });
    if (!selected) return [];
    return Array.isArray(selected) ? selected : [selected];
  },

  pickDirectory: async (): Promise<string | null> => {
    const selected = await open({ multiple: false, directory: true });
    if (!selected) return null;
    return Array.isArray(selected) ? selected[0] ?? null : selected;
  },

  pickSaveDestination: async (defaultName: string): Promise<string | null> => {
    const chosen = await save({ defaultPath: defaultName });
    return chosen ?? null;
  },

  subscribeEvents: (handler: (ev: AllmountEvent) => void): Promise<UnlistenFn> => {
    return listen<AllmountEvent>("allmount://event", (event) => {
      handler(event.payload);
    });
  },
};

export function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const idx = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  const val = bytes / Math.pow(1024, idx);
  return `${val >= 10 || idx === 0 ? val.toFixed(0) : val.toFixed(1)} ${units[idx]}`;
}

export function formatTime(iso: string | null): string {
  if (!iso) return "—";
  const d = new Date(iso);
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}
