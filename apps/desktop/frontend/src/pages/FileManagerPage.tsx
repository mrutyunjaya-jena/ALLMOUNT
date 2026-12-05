import { useEffect, useState } from "react";
import {
  ChevronRight,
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
import { Modal } from "../components/Modal";
import type { DriveRecord, VfsNode } from "../types";

interface FileManagerPageProps {
  drives: DriveRecord[];
  selectedDriveId: string | null;
  onSelectDrive: (id: string) => void;
  treeVersion: number;
}

export function FileManagerPage({
  drives,
  selectedDriveId,
  onSelectDrive,
  treeVersion,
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

  const currentParentId = breadcrumbs[breadcrumbs.length - 1]?.id ?? null;

  const loadDir = async (dId: string, pId: string | null) => {
    setLoading(true);
    setError(null);
    try {
      const list = await api.listDirectory(dId, pId);
      setNodes(list);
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
    if (!driveId) return;
    setError(null);
    try {
      const paths = await api.pickFiles();
      if (paths.length === 0) return;
      await api.uploadFiles(driveId, currentParentId, paths);
      await loadDir(driveId, currentParentId);
    } catch (err) {
      setError(String(err));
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
            disabled={!driveId}
            onClick={handleUpload}
            className="mono-btn-primary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
          >
            <Upload className="h-3.5 w-3.5" />
            Upload Files
          </button>

          <button
            disabled={!driveId}
            onClick={() => driveId && void loadDir(driveId, currentParentId)}
            className="mono-btn-secondary rounded-md p-1.5"
            title="Refresh"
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

      <div className="mono-card flex items-center gap-1 rounded-md px-3 py-2 text-xs">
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

      <div className="mono-card overflow-hidden rounded-lg">
        <table className="w-full text-left text-xs">
          <thead>
            <tr className="border-b" style={{ borderColor: "var(--border-subtle)", color: "var(--text-muted)" }}>
              <th className="px-4 py-2.5 font-medium">Name</th>
              <th className="px-4 py-2.5 font-medium">Size</th>
              <th className="px-4 py-2.5 font-medium">Modified</th>
              <th className="px-4 py-2.5 font-medium">BLAKE3</th>
              <th className="px-4 py-2.5 text-right font-medium">Actions</th>
            </tr>
          </thead>
          <tbody className="divide-y" style={{ borderColor: "var(--border-subtle)" }}>
            {nodes.length === 0 ? (
              <tr>
                <td colSpan={5} className="px-4 py-12 text-center" style={{ color: "var(--text-muted)" }}>
                  {driveId ? "This folder is empty." : "Create a drive first to manage files."}
                </td>
              </tr>
            ) : (
              nodes.map((node) => (
                <tr key={node.id} className="transition-colors hover:bg-zinc-500/5">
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
              ))
            )}
          </tbody>
        </table>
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
