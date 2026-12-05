import { useEffect, useState } from "react";
import {
  AlertCircle,
  CheckCircle2,
  ChevronRight,
  Clock,
  Download,
  File as FileIcon,
  Folder,
  FolderPlus,
  Pencil,
  RefreshCw,
  Trash2,
  Upload,
} from "lucide-react";
import { api, formatBytes, formatTime } from "../api";
import { ChunkProgressBar } from "../components/ChunkProgressBar";
import { Modal } from "../components/Modal";
import type { DriveRecord, TransferRecord, VfsNode } from "../types";

interface FileManagerPageProps {
  drives: DriveRecord[];
  selectedDriveId: string | null;
  onSelectDrive: (id: string) => void;
  treeVersion: number;
  transfers: TransferRecord[];
  onRefreshTransfers: () => Promise<void>;
  onOpenTransfers: () => void;
}

export function FileManagerPage({
  drives,
  selectedDriveId,
  onSelectDrive,
  treeVersion,
  transfers,
  onRefreshTransfers,
  onOpenTransfers,
}: FileManagerPageProps) {
  const driveId = selectedDriveId ?? drives[0]?.id ?? null;
  const [breadcrumbs, setBreadcrumbs] = useState<Array<{ id: string | null; name: string }>>([
    { id: null, name: "Root" },
  ]);
  const [nodes, setNodes] = useState<VfsNode[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [showNewFolder, setShowNewFolder] = useState(false);
  const [folderName, setFolderName] = useState("");
  const [renameNode, setRenameNode] = useState<VfsNode | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [deleteTarget, setDeleteTarget] = useState<VfsNode | null>(null);
  const [deleteRemote, setDeleteRemote] = useState(true);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [bulkBusy, setBulkBusy] = useState(false);
  const [uploading, setUploading] = useState(false);

  const currentParentId = breadcrumbs[breadcrumbs.length - 1]?.id ?? null;

  const activeDriveTransfers = transfers.filter(
    (t) =>
      t.drive_id === driveId &&
      (t.status === "queued" ||
        t.status === "in_progress" ||
        t.status === "verifying" ||
        t.status === "paused"),
  );

  useEffect(() => {
    if (activeDriveTransfers.length === 0) return;
    const timer = window.setInterval(() => {
      void onRefreshTransfers();
    }, 600);
    return () => window.clearInterval(timer);
  }, [activeDriveTransfers.length, onRefreshTransfers]);

  const loadDir = async (dId: string, pId: string | null) => {
    setLoading(true);
    setError(null);
    try {
      const list = await api.listDirectory(dId, pId);
      setNodes(list);
      setSelectedIds((prev) => prev.filter((id) => list.some((n) => n.id === id)));
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    setBreadcrumbs([{ id: null, name: "Root" }]);
  }, [driveId]);

  useEffect(() => {
    if (driveId) {
      void loadDir(driveId, currentParentId);
    } else {
      setNodes([]);
    }
  }, [driveId, currentParentId, treeVersion]);

  const handleUpload = async () => {
    if (!driveId || uploading) return;
    setUploading(true);
    setError(null);
    try {
      const paths = await api.pickFiles();
      if (paths.length === 0) return;
      await api.uploadFiles(driveId, currentParentId, paths);
      await onRefreshTransfers();
      await loadDir(driveId, currentParentId);
    } catch (err) {
      setError(String(err));
    } finally {
      setUploading(false);
    }
  };

  const handleDownload = async (node: VfsNode) => {
    if (!driveId) return;
    setError(null);
    try {
      const dest = await api.pickSaveDestination(node.name);
      if (!dest) return;
      await api.downloadFile(driveId, node.id, dest);
    } catch (err) {
      setError(String(err));
    }
  };

  const handleDownloadSelected = async () => {
    if (!driveId || selectedIds.length === 0) return;
    setError(null);
    setBulkBusy(true);
    try {
      const destDir = await api.pickDirectory();
      if (!destDir) return;
      await api.downloadFiles(driveId, selectedIds, destDir);
      setSelectedIds([]);
    } catch (err) {
      setError(String(err));
    } finally {
      setBulkBusy(false);
    }
  };

  const handleDeleteSelected = async () => {
    if (!driveId || selectedIds.length === 0) return;
    setError(null);
    setBulkBusy(true);
    try {
      for (const nid of selectedIds) {
        await api.deleteNode(driveId, nid, true);
      }
      setSelectedIds([]);
      await loadDir(driveId, currentParentId);
    } catch (err) {
      setError(String(err));
    } finally {
      setBulkBusy(false);
    }
  };

  const allSelected = nodes.length > 0 && selectedIds.length === nodes.length;
  const toggleSelectAll = () => {
    if (allSelected) {
      setSelectedIds([]);
    } else {
      setSelectedIds(nodes.map((n) => n.id));
    }
  };
  const toggleSelectOne = (id: string) => {
    setSelectedIds((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  };

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">File Manager</h1>
          <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
            Synchronized view of the same virtual filesystem exposed in Windows File Explorer.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <select
            value={driveId ?? ""}
            onChange={(e) => onSelectDrive(e.target.value)}
            className="mono-input rounded-md px-3 py-1.5 text-xs font-medium"
          >
            {drives.length === 0 && <option value="">No drives</option>}
            {drives.map((d) => (
              <option key={d.id} value={d.id}>
                {d.mount_config.windows_drive_letter
                  ? `${d.mount_config.windows_drive_letter}: `
                  : ""}
                {d.name}
              </option>
            ))}
          </select>

          <button
            disabled={!driveId}
            onClick={() => setShowNewFolder(true)}
            className="mono-btn-secondary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
          >
            <FolderPlus className="h-3.5 w-3.5" />
            New Folder
          </button>

          <button
            disabled={!driveId || uploading}
            onClick={handleUpload}
            className="mono-btn-primary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium disabled:opacity-50"
          >
            <Upload className="h-3.5 w-3.5" />
            {uploading ? "Queuing…" : "Upload Files"}
          </button>

          <button
            disabled={!driveId || loading}
            onClick={async () => {
              if (!driveId) return;
              setLoading(true);
              setError(null);
              try {
                await api.syncDriveFromRemote(driveId);
                await loadDir(driveId, currentParentId);
              } catch (err) {
                setError(String(err));
                setLoading(false);
              }
            }}
            className="mono-btn-secondary rounded-md p-1.5"
            title="Sync & Refresh"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
          </button>
        </div>
      </div>

      {error && (
        <div className="mono-card rounded-md border px-3 py-2 text-xs" style={{ borderColor: "var(--text-primary)" }}>
          {error}
        </div>
      )}

      {activeDriveTransfers.length > 0 && (
        <div className="mono-card rounded-lg p-3 space-y-2">
          <div className="flex items-center justify-between text-xs">
            <span className="font-semibold uppercase tracking-wide" style={{ color: "var(--text-secondary)" }}>
              Live Chunk Transfers ({activeDriveTransfers.length})
            </span>
            <button
              onClick={onOpenTransfers}
              className="text-xs underline underline-offset-4"
              style={{ color: "var(--text-secondary)" }}
            >
              Open Transfers
            </button>
          </div>
          <div className="space-y-2">
            {activeDriveTransfers.slice(0, 4).map((t) => (
              <div
                key={t.id}
                className="flex flex-wrap items-center justify-between gap-3 rounded border px-3 py-2 text-xs"
                style={{ borderColor: "var(--border-subtle)" }}
              >
                <div className="min-w-0 flex-1">
                  <div className="truncate font-medium">
                    {t.direction.toUpperCase()} · {t.file_name}
                  </div>
                </div>
                <div className="w-64 shrink-0">
                  <ChunkProgressBar
                    transferredBytes={t.transferred_bytes}
                    totalBytes={t.total_bytes}
                    status={t.status}
                    speedBytesPerSec={t.speed_bytes_per_sec}
                    compact
                  />
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      <div className="mono-card flex flex-wrap items-center justify-between gap-2 rounded-md px-3 py-2 text-xs">
        <div className="flex items-center gap-1">
          {breadcrumbs.map((bc, idx) => (
            <div key={`${bc.id ?? "root"}-${idx}`} className="flex items-center gap-1">
              {idx > 0 && <ChevronRight className="h-3.5 w-3.5" style={{ color: "var(--text-muted)" }} />}
              <button
                onClick={() => setBreadcrumbs(breadcrumbs.slice(0, idx + 1))}
                className="rounded px-1.5 py-0.5 hover:underline"
                style={{
                  fontWeight: idx === breadcrumbs.length - 1 ? 600 : 400,
                }}
              >
                {bc.name}
              </button>
            </div>
          ))}
        </div>

        {selectedIds.length > 0 && (
          <div className="flex items-center gap-2">
            <span className="font-mono text-[11px]" style={{ color: "var(--text-secondary)" }}>
              {selectedIds.length} selected
            </span>
            <button
              disabled={bulkBusy}
              onClick={() => void handleDownloadSelected()}
              className="mono-btn-primary inline-flex items-center gap-1 rounded px-2.5 py-1 text-[11px] font-medium disabled:opacity-50"
            >
              <Download className="h-3 w-3" />
              Download Selected
            </button>
            <button
              disabled={bulkBusy}
              onClick={() => void handleDeleteSelected()}
              className="mono-btn-secondary inline-flex items-center gap-1 rounded px-2.5 py-1 text-[11px] font-medium disabled:opacity-50"
            >
              <Trash2 className="h-3 w-3" />
              Delete Selected
            </button>
            <button
              disabled={bulkBusy}
              onClick={() => setSelectedIds([])}
              className="mono-btn-secondary rounded px-2 py-1 text-[11px]"
            >
              Clear
            </button>
          </div>
        )}
      </div>

      <div className="mono-card overflow-hidden rounded-lg">
        <div className="overflow-x-auto">
        <table className="w-full text-left text-xs">
          <thead>
            <tr className="border-b" style={{ borderColor: "var(--border-subtle)", color: "var(--text-muted)" }}>
              <th className="w-9 px-3 py-2.5">
                <input
                  type="checkbox"
                  checked={allSelected}
                  onChange={toggleSelectAll}
                  aria-label="Select all entries"
                />
              </th>
              <th className="px-4 py-2.5 font-medium">Name</th>
              <th className="px-4 py-2.5 font-medium">Size</th>
              <th className="px-4 py-2.5 font-medium">Status</th>
              <th className="px-4 py-2.5 font-medium">Modified</th>
              <th className="px-4 py-2.5 font-medium">BLAKE3</th>
              <th className="px-4 py-2.5 text-right font-medium">Actions</th>
            </tr>
          </thead>
          <tbody className="divide-y" style={{ borderColor: "var(--border-subtle)" }}>
            {nodes.length === 0 ? (
              <tr>
                <td colSpan={7} className="px-4 py-12 text-center" style={{ color: "var(--text-muted)" }}>
                  {driveId ? "This folder is empty." : "Create a drive first to manage files."}
                </td>
              </tr>
            ) : (
              nodes.map((node) => {
                const nodeTransfer = transfers.find((t) => t.node_id === node.id);
                const isTransferActive =
                  nodeTransfer &&
                  (nodeTransfer.status === "queued" ||
                    nodeTransfer.status === "in_progress" ||
                    nodeTransfer.status === "verifying" ||
                    nodeTransfer.status === "paused");
                return (
                <tr key={node.id} className="transition-colors hover:bg-zinc-500/5">
                  <td className="px-3 py-2.5">
                    <input
                      type="checkbox"
                      checked={selectedIds.includes(node.id)}
                      onChange={() => toggleSelectOne(node.id)}
                      aria-label={`Select ${node.name}`}
                    />
                  </td>
                  <td className="px-4 py-2.5">
                    {node.kind === "folder" ? (
                      <button
                        onClick={() =>
                          setBreadcrumbs([...breadcrumbs, { id: node.id, name: node.name }])
                        }
                        className="flex items-center gap-2 font-medium hover:underline"
                      >
                        <Folder className="h-4 w-4 shrink-0" />
                        <span>{node.name}</span>
                      </button>
                    ) : (
                      <div className="flex items-center gap-2">
                        <FileIcon className="h-4 w-4 shrink-0" style={{ color: "var(--text-secondary)" }} />
                        <span>{node.name}</span>
                      </div>
                    )}
                  </td>
                  <td className="px-4 py-2.5 font-mono" style={{ color: "var(--text-secondary)" }}>
                    {node.kind === "folder" ? "—" : formatBytes(node.size_bytes)}
                  </td>
                  <td className="px-4 py-2.5">
                    {isTransferActive && nodeTransfer ? (
                      <ChunkProgressBar
                        transferredBytes={nodeTransfer.transferred_bytes}
                        totalBytes={nodeTransfer.total_bytes}
                        status={nodeTransfer.status}
                        speedBytesPerSec={nodeTransfer.speed_bytes_per_sec}
                        compact
                      />
                    ) : nodeTransfer?.status === "failed" ? (
                      <span
                        title={nodeTransfer.error_message ?? "Transfer failed"}
                        className="inline-flex items-center gap-1 font-mono text-[11px]"
                        style={{ color: "var(--text-primary)" }}
                      >
                        <AlertCircle className="h-3.5 w-3.5" />
                        Failed
                      </span>
                    ) : node.kind === "folder" ? (
                      <span className="inline-flex items-center gap-1 font-mono text-[11px]" style={{ color: "var(--text-secondary)" }}>
                        <CheckCircle2 className="h-3.5 w-3.5" />
                        {node.remote_container_id ? "Channel Ready" : node.is_synced ? "Synced" : "Pending"}
                      </span>
                    ) : node.is_synced && node.remote_message_id != null ? (
                      <span className="inline-flex items-center gap-1 font-mono text-[11px]" style={{ color: "var(--text-secondary)" }}>
                        <CheckCircle2 className="h-3.5 w-3.5" />
                        Uploaded #{node.remote_message_id}
                      </span>
                    ) : (
                      <span className="inline-flex items-center gap-1 font-mono text-[11px]" style={{ color: "var(--text-muted)" }}>
                        <Clock className="h-3.5 w-3.5 animate-pulse" />
                        Uploading…
                      </span>
                    )}
                  </td>
                  <td className="px-4 py-2.5" style={{ color: "var(--text-muted)" }}>
                    {formatTime(node.modified_at)}
                  </td>
                  <td className="px-4 py-2.5 font-mono" style={{ color: "var(--text-muted)" }}>
                    {node.blake3_hash ? `${node.blake3_hash.slice(0, 12)}…` : "—"}
                  </td>
                  <td className="px-4 py-2.5 text-right">
                    <div className="inline-flex items-center gap-1">
                      {node.kind === "file" && (
                        <button
                          onClick={() => handleDownload(node)}
                          title="Download"
                          className="mono-btn-secondary rounded p-1"
                        >
                          <Download className="h-3.5 w-3.5" />
                        </button>
                      )}
                      <button
                        onClick={() => {
                          setRenameNode(node);
                          setRenameValue(node.name);
                        }}
                        title="Rename"
                        className="mono-btn-secondary rounded p-1"
                      >
                        <Pencil className="h-3.5 w-3.5" />
                      </button>
                      <button
                        onClick={() => {
                          setDeleteTarget(node);
                          setDeleteRemote(true);
                        }}
                        title="Delete"
                        className="mono-btn-secondary rounded p-1"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </td>
                </tr>
                );
              })
            )}
          </tbody>
        </table>
        </div>
      </div>

      <Modal open={showNewFolder} title="New Folder" onClose={() => setShowNewFolder(false)}>
        <form
          onSubmit={async (e) => {
            e.preventDefault();
            if (!driveId) return;
            try {
              await api.createFolder(driveId, currentParentId, folderName);
              setFolderName("");
              setShowNewFolder(false);
              await loadDir(driveId, currentParentId);
            } catch (err) {
              setError(String(err));
            }
          }}
          className="space-y-4"
        >
          <input
            required
            value={folderName}
            onChange={(e) => setFolderName(e.target.value)}
            placeholder="Folder name"
            className="mono-input w-full rounded-md px-3 py-2 text-sm"
          />
          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={() => setShowNewFolder(false)}
              className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Cancel
            </button>
            <button type="submit" className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium">
              Create
            </button>
          </div>
        </form>
      </Modal>

      <Modal open={renameNode !== null} title="Rename Item" onClose={() => setRenameNode(null)}>
        <form
          onSubmit={async (e) => {
            e.preventDefault();
            if (!driveId || !renameNode) return;
            try {
              await api.renameNode(driveId, renameNode.id, renameValue);
              setRenameNode(null);
              await loadDir(driveId, currentParentId);
            } catch (err) {
              setError(String(err));
            }
          }}
          className="space-y-4"
        >
          <input
            required
            value={renameValue}
            onChange={(e) => setRenameValue(e.target.value)}
            className="mono-input w-full rounded-md px-3 py-2 text-sm"
          />
          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={() => setRenameNode(null)}
              className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Cancel
            </button>
            <button type="submit" className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium">
              Rename
            </button>
          </div>
        </form>
      </Modal>

      <Modal open={deleteTarget !== null} title="Delete Entry" onClose={() => setDeleteTarget(null)}>
        <div className="space-y-4">
          <p className="text-sm" style={{ color: "var(--text-secondary)" }}>
            Delete <span className="font-semibold" style={{ color: "var(--text-primary)" }}>{deleteTarget?.name}</span>?
          </p>
          <label className="flex items-center gap-2 text-xs">
            <input
              type="checkbox"
              checked={deleteRemote}
              onChange={(e) => setDeleteRemote(e.target.checked)}
            />
            Also delete remote Telegram channel message(s)
          </label>
          <div className="flex justify-end gap-2">
            <button
              onClick={() => setDeleteTarget(null)}
              className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Cancel
            </button>
            <button
              onClick={async () => {
                if (!driveId || !deleteTarget) return;
                await api.deleteNode(driveId, deleteTarget.id, deleteRemote);
                setDeleteTarget(null);
                await loadDir(driveId, currentParentId);
              }}
              className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Delete
            </button>
          </div>
        </div>
      </Modal>
    </div>
  );
}
