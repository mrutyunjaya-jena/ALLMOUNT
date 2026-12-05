import { useState } from "react";
import { FolderOpen, HardDrive, Pencil, Plus, RefreshCw, Trash2 } from "lucide-react";
import { api, formatTime } from "../api";
import { Modal } from "../components/Modal";
import type { AccountRecord, DriveRecord } from "../types";

interface DrivesPageProps {
  drives: DriveRecord[];
  accounts: AccountRecord[];
  onRefresh: () => Promise<void>;
  onOpenFiles: (driveId: string) => void;
}

const DRIVE_LETTERS = "DEFGHIJKLMNOPQRSTUVWXYZ".split("");

export function DrivesPage({ drives, accounts, onRefresh, onOpenFiles }: DrivesPageProps) {
  const [showAdd, setShowAdd] = useState(false);
  const [driveName, setDriveName] = useState("");
  const [accountId, setAccountId] = useState("");
  const [driveLetter, setDriveLetter] = useState("T");
  const [existingChannelId, setExistingChannelId] = useState("");
  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const [renameTarget, setRenameTarget] = useState<DriveRecord | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [removeTarget, setRemoveTarget] = useState<DriveRecord | null>(null);

  const connectedAccounts = accounts.filter((a) => a.status.state === "connected");

  const accountLabel = (id: string) => {
    const acc = accounts.find((a) => a.id === id);
    if (!acc) return id;
    return acc.username ? `${acc.display_name} (@${acc.username})` : acc.display_name;
  };

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    const chosenAccount = accountId || connectedAccounts[0]?.id;
    if (!chosenAccount) {
      setError("Connect a Telegram account before creating a drive.");
      return;
    }
    try {
      setBusyId("create");
      await api.createDrive(
        driveName,
        chosenAccount,
        driveLetter || null,
        existingChannelId.trim() ? existingChannelId.trim() : null,
      );
      setShowAdd(false);
      setDriveName("");
      setExistingChannelId("");
      await onRefresh();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyId(null);
    }
  };

  const runAction = async (id: string, fn: () => Promise<unknown>) => {
    setError(null);
    setBusyId(id);
    try {
      await fn();
      await onRefresh();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyId(null);
    }
  };

  return (
    <div className="space-y-5">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">Drives</h1>
          <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
            Configure virtual drives and mount them in Windows File Explorer via WinFsp.
          </p>
        </div>
        <button
          onClick={() => {
            setAccountId(connectedAccounts[0]?.id ?? "");
            setShowAdd(true);
          }}
          className="mono-btn-primary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
        >
          <Plus className="h-3.5 w-3.5" />
          Add Drive
        </button>
      </div>

      {error && (
        <div className="mono-card rounded-md border px-3 py-2 text-xs" style={{ borderColor: "var(--text-primary)" }}>
          {error}
        </div>
      )}

      {drives.length === 0 ? (
        <div className="mono-card flex flex-col items-center justify-center rounded-lg py-14 text-center">
          <HardDrive className="mb-3 h-8 w-8" style={{ color: "var(--text-muted)" }} />
          <div className="text-sm font-medium">No drives configured</div>
          <p className="mt-1 max-w-md text-xs" style={{ color: "var(--text-secondary)" }}>
            Create a virtual drive backed by a private Telegram channel and assign a Windows drive letter such as T:.
          </p>
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-3">
          {drives.map((drive) => {
            const isMounted = drive.status === "mounted";
            const letter = drive.mount_config.windows_drive_letter;
            return (
              <div key={drive.id} className="mono-card rounded-lg p-4">
                <div className="flex flex-wrap items-start justify-between gap-4">
                  <div className="space-y-1">
                    <div className="flex items-center gap-2.5">
                      <span className="font-mono text-sm font-semibold">
                        {letter ? `${letter}:\\` : "—"}
                      </span>
                      <span className="text-base font-semibold tracking-tight">{drive.name}</span>
                      <span
                        className="rounded border px-2 py-0.5 font-mono text-[11px] uppercase"
                        style={{
                          borderColor: isMounted ? "var(--text-primary)" : "var(--border-subtle)",
                          backgroundColor: isMounted ? "var(--text-primary)" : "transparent",
                          color: isMounted ? "var(--bg-main)" : "var(--text-secondary)",
                        }}
                      >
                        {drive.status}
                      </span>
                    </div>
                    <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                      Account: {accountLabel(drive.account_id)} · Provider: Telegram · 1 PB Virtual Quota · Channel:{" "}
                      <span className="font-mono">{drive.remote_container_id}</span>
                    </div>
                    <div className="text-xs" style={{ color: "var(--text-muted)" }}>
                      Created {formatTime(drive.created_at)} · Last activity{" "}
                      {formatTime(drive.last_activity_at)}
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-2">
                    {isMounted ? (
                      <>
                        <button
                          disabled={busyId === drive.id}
                          onClick={() => runAction(drive.id, () => api.openDriveInExplorer(drive.id))}
                          className="mono-btn-primary flex items-center gap-1.5 rounded-md px-2.5 py-1.5 text-xs font-medium"
                        >
                          <FolderOpen className="h-3.5 w-3.5" />
                          Open {letter}:
                        </button>
                        <button
                          disabled={busyId === drive.id}
                          onClick={() => runAction(drive.id, () => api.unmountDrive(drive.id))}
                          className="mono-btn-secondary rounded-md px-2.5 py-1.5 text-xs font-medium"
                        >
                          Unmount
                        </button>
                      </>
                    ) : (
                      <button
                        disabled={busyId === drive.id}
                        onClick={() => runAction(drive.id, () => api.mountDrive(drive.id))}
                        className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
                      >
                        {busyId === drive.id ? "Mounting..." : "Mount"}
                      </button>
                    )}

                    <button
                      onClick={() => onOpenFiles(drive.id)}
                      className="mono-btn-secondary rounded-md px-2.5 py-1.5 text-xs font-medium"
                    >
                      Browse Files
                    </button>

                    <button
                      disabled={busyId === drive.id}
                      onClick={() => runAction(drive.id, () => api.syncDriveFromRemote(drive.id))}
                      title="Sync index from Telegram channel"
                      className="mono-btn-secondary rounded-md p-1.5"
                    >
                      <RefreshCw className="h-3.5 w-3.5" />
                    </button>

                    <button
                      onClick={() => {
                        setRenameTarget(drive);
                        setRenameValue(drive.name);
                      }}
                      title="Rename drive"
                      className="mono-btn-secondary rounded-md p-1.5"
                    >
                      <Pencil className="h-3.5 w-3.5" />
                    </button>

                    <button
                      onClick={() => setRemoveTarget(drive)}
                      title="Remove drive configuration"
                      className="mono-btn-secondary rounded-md p-1.5"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}

      <Modal open={showAdd} title="Create Virtual Drive" onClose={() => setShowAdd(false)}>
        <form onSubmit={handleCreate} className="space-y-4">
          <div>
            <label className="mb-1 block text-xs font-medium">Drive Name</label>
            <input
              required
              value={driveName}
              onChange={(e) => setDriveName(e.target.value)}
              placeholder="MANTU CLOUD"
              className="mono-input w-full rounded-md px-3 py-2 text-sm"
            />
          </div>

          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="mb-1 block text-xs font-medium">Telegram Account</label>
              <select
                value={accountId || connectedAccounts[0]?.id || ""}
                onChange={(e) => setAccountId(e.target.value)}
                className="mono-input w-full rounded-md px-3 py-2 text-sm"
              >
                {connectedAccounts.length === 0 && (
                  <option value="">No connected account</option>
                )}
                {connectedAccounts.map((acc) => (
                  <option key={acc.id} value={acc.id}>
                    {acc.display_name}
                  </option>
                ))}
              </select>
            </div>
            <div>
              <label className="mb-1 block text-xs font-medium">Windows Drive Letter</label>
              <select
                value={driveLetter}
                onChange={(e) => setDriveLetter(e.target.value)}
                className="mono-input w-full rounded-md px-3 py-2 font-mono text-sm"
              >
                {DRIVE_LETTERS.map((l) => (
                  <option key={l} value={l}>
                    {l}:
                  </option>
                ))}
              </select>
            </div>
          </div>

          <div>
            <label className="mb-1 block text-xs font-medium">
              Existing Telegram Channel ID (optional)
            </label>
            <input
              value={existingChannelId}
              onChange={(e) => setExistingChannelId(e.target.value)}
              placeholder="Leave blank to auto-reconnect matching drive name or create new"
              className="mono-input w-full rounded-md px-3 py-2 font-mono text-xs"
            />
          </div>

          <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
            Telegram storage is subject to Telegram API limits, file-size limits (~2 GB per document), and account policies. Do not treat it as unlimited or permanent archival storage.
          </p>

          <div className="flex justify-end gap-2 pt-2">
            <button
              type="button"
              onClick={() => setShowAdd(false)}
              className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Cancel
            </button>
            <button
              type="submit"
              disabled={busyId === "create" || connectedAccounts.length === 0}
              className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              {busyId === "create" ? "Creating..." : "Create Drive"}
            </button>
          </div>
        </form>
      </Modal>

      <Modal
        open={renameTarget !== null}
        title="Rename Drive"
        onClose={() => setRenameTarget(null)}
      >
        <form
          onSubmit={async (e) => {
            e.preventDefault();
            if (!renameTarget) return;
            await runAction(renameTarget.id, () => api.renameDrive(renameTarget.id, renameValue));
            setRenameTarget(null);
          }}
          className="space-y-4"
        >
          <div>
            <label className="mb-1 block text-xs font-medium">New Drive Name</label>
            <input
              required
              value={renameValue}
              onChange={(e) => setRenameValue(e.target.value)}
              className="mono-input w-full rounded-md px-3 py-2 text-sm"
            />
          </div>
          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={() => setRenameTarget(null)}
              className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Cancel
            </button>
            <button type="submit" className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium">
              Save Name
            </button>
          </div>
        </form>
      </Modal>

      <Modal
        open={removeTarget !== null}
        title="Remove Drive Configuration"
        onClose={() => setRemoveTarget(null)}
      >
        <div className="space-y-4">
          <p className="text-sm" style={{ color: "var(--text-secondary)" }}>
            Remove <span className="font-semibold" style={{ color: "var(--text-primary)" }}>{removeTarget?.name}</span> from ALLMOUNT?
          </p>
          <p className="text-xs" style={{ color: "var(--text-muted)" }}>
            This only removes the local drive configuration and metadata index. Your private Telegram storage channel and its uploaded messages will NOT be deleted — re-adding a drive with the same name later will automatically restore all folders and files.
          </p>
          <div className="flex justify-end gap-2">
            <button
              onClick={() => setRemoveTarget(null)}
              className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Cancel
            </button>
            <button
              onClick={async () => {
                if (!removeTarget) return;
                await runAction(removeTarget.id, () => api.removeDrive(removeTarget.id));
                setRemoveTarget(null);
              }}
              className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Remove Configuration
            </button>
          </div>
        </div>
      </Modal>
    </div>
  );
}
