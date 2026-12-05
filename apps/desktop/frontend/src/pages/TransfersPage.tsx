import {
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  Ban,
  CheckCircle2,
  Clock,
  Pause,
  PauseCircle,
  Play,
  RefreshCw,
  ShieldCheck,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import { useEffect, useState } from "react";
import { api, formatBytes } from "../api";
import { ChunkProgressBar } from "../components/ChunkProgressBar";
import type { DriveRecord, TransferRecord } from "../types";

const IDM_THRESHOLD_BYTES = 1_950_000_000;

interface TransfersPageProps {
  transfers: TransferRecord[];
  drives: DriveRecord[];
  onRefresh: () => Promise<void>;
}

export function TransfersPage({ transfers, drives, onRefresh }: TransfersPageProps) {
  const [busyIds, setBusyIds] = useState<Record<string, boolean>>({});
  const [actionError, setActionError] = useState<string | null>(null);
  const driveName = (id: string) => drives.find((d) => d.id === id)?.name ?? id;
  const activeCount = transfers.filter(
    (t) => t.status === "queued" || t.status === "in_progress" || t.status === "verifying",
  ).length;
  const pausedTransfers = transfers.filter((t) => t.status === "paused");
  const finishedCount = transfers.filter(
    (t) => t.status === "completed" || t.status === "failed" || t.status === "cancelled",
  ).length;
  const hasActive = activeCount > 0;

  useEffect(() => {
    void onRefresh();
  }, [onRefresh]);

  useEffect(() => {
    const intervalMs = hasActive ? 700 : 1500;
    const timer = window.setInterval(() => {
      void onRefresh();
    }, intervalMs);
    return () => window.clearInterval(timer);
  }, [hasActive, onRefresh]);

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">Transfers</h1>
          <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
            Live uploads and downloads with BLAKE3 verification (native files up to 1.95 GB,
            6-stream IDM chunking above 1.95 GB).
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <span className="mono-badge rounded px-2 py-1 font-mono text-[11px]">
            ACTIVE: {activeCount}
          </span>
          <span className="mono-badge rounded px-2 py-1 font-mono text-[11px]">
            PAUSED: {pausedTransfers.length}
          </span>
          {finishedCount > 0 && (
            <button
              onClick={async () => {
                setActionError(null);
                try {
                  await api.clearFinishedTransfers();
                  await onRefresh();
                } catch (err) {
                  setActionError(String(err));
                }
              }}
              className="mono-btn-secondary inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
            >
              <Trash2 className="h-3.5 w-3.5" />
              Clear Done ({finishedCount})
            </button>
          )}
          <button
            onClick={() => void onRefresh()}
            className="mono-btn-secondary inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${hasActive ? "animate-spin" : ""}`} />
            Refresh
          </button>
        </div>
      </div>

      {actionError && (
        <div
          className="mono-card rounded-md border px-3 py-2 text-xs"
          style={{ borderColor: "var(--text-primary)" }}
        >
          {actionError}
        </div>
      )}

      {pausedTransfers.length > 0 && (
        <div className="mono-card rounded-lg p-3 space-y-2">
          <div className="flex items-center justify-between text-xs">
            <span className="font-semibold uppercase tracking-wide" style={{ color: "var(--text-secondary)" }}>
              Paused Transfers ({pausedTransfers.length})
            </span>
          </div>
          <div className="space-y-1.5">
            {pausedTransfers.map((t) => {
              return (
                <div
                  key={t.id}
                  className="flex flex-wrap items-center justify-between gap-2 rounded border px-3 py-2 text-xs"
                  style={{ borderColor: "var(--border-subtle)" }}
                >
                  <div className="min-w-0 flex-1">
                    <div className="truncate font-medium">{t.file_name}</div>
                    <div className="font-mono text-[11px]" style={{ color: "var(--text-muted)" }}>
                      {t.direction.toUpperCase()} · {driveName(t.drive_id)} ·{" "}
                      {t.total_bytes > 0
                        ? `${Math.min(99, Math.round((t.transferred_bytes / t.total_bytes) * 100))}% (${formatBytes(t.transferred_bytes)} / ${formatBytes(t.total_bytes)})`
                        : `${formatBytes(t.transferred_bytes)} / Size unknown`}
                    </div>
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button
                      disabled={!!busyIds[t.id]}
                      onClick={async () => {
                        setActionError(null);
                        setBusyIds((p) => ({ ...p, [t.id]: true }));
                        try {
                          await api.resumeTransfer(t.id);
                          await onRefresh();
                        } catch (err) {
                          setActionError(String(err));
                        } finally {
                          setBusyIds((p) => ({ ...p, [t.id]: false }));
                        }
                      }}
                      title="Resume transfer"
                      className="mono-btn-primary inline-flex items-center gap-1 rounded px-2.5 py-1 text-[11px] font-medium disabled:opacity-50"
                    >
                      <Play className="h-3 w-3" />
                      Resume
                    </button>
                    <button
                      disabled={!!busyIds[t.id]}
                      onClick={async () => {
                        setActionError(null);
                        setBusyIds((p) => ({ ...p, [t.id]: true }));
                        try {
                          await api.cancelTransfer(t.id);
                          await onRefresh();
                        } catch (err) {
                          setActionError(String(err));
                        } finally {
                          setBusyIds((p) => ({ ...p, [t.id]: false }));
                        }
                      }}
                      title="Cancel & remove"
                      className="mono-btn-secondary rounded p-1 disabled:opacity-50"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      )}

      <div className="mono-card overflow-hidden rounded-lg">
        <div className="overflow-x-auto">
        <table className="w-full text-left text-xs">
          <thead>
            <tr className="border-b" style={{ borderColor: "var(--border-subtle)", color: "var(--text-muted)" }}>
              <th className="px-4 py-2.5 font-medium">File</th>
              <th className="px-4 py-2.5 font-medium">Direction</th>
              <th className="px-4 py-2.5 font-medium">Drive</th>
              <th className="px-4 py-2.5 font-medium">Progress</th>
              <th className="px-4 py-2.5 font-medium">Speed</th>
              <th className="px-4 py-2.5 font-medium">Status</th>
              <th className="px-4 py-2.5 text-right font-medium">Action</th>
            </tr>
          </thead>
          <tbody className="divide-y" style={{ borderColor: "var(--border-subtle)" }}>
            {transfers.length === 0 ? (
              <tr>
                <td colSpan={7} className="px-4 py-12 text-center" style={{ color: "var(--text-muted)" }}>
                  No transfers recorded yet.
                </td>
              </tr>
            ) : (
              transfers.map((t) => {
                const canPause = t.status === "queued" || t.status === "in_progress";
                const isPaused = t.status === "paused";
                return (
                  <tr key={t.id}>
                    <td className="px-4 py-2.5">
                      <div className="flex items-center gap-2">
                        <span className="font-medium">{t.file_name}</span>
                        {t.total_bytes > IDM_THRESHOLD_BYTES && (
                          <span className="mono-badge inline-flex items-center gap-1 rounded px-1.5 py-0.5 font-mono text-[10px] uppercase">
                            <Zap className="h-2.5 w-2.5" />
                            IDM 6-Stream
                          </span>
                        )}
                      </div>
                      <div className="mt-0.5 flex flex-wrap items-center gap-2 font-mono text-[10px]" style={{ color: "var(--text-muted)" }}>
                        {t.local_path && <span className="truncate max-w-[260px]">{t.local_path}</span>}
                        {t.blake3_hash && <span>BLAKE3: {t.blake3_hash.slice(0, 12)}</span>}
                      </div>
                      {t.error_message && (
                        <div className="mt-0.5 text-[11px]" style={{ color: "var(--text-muted)" }}>
                          {t.error_message}
                        </div>
                      )}
                    </td>
                    <td className="px-4 py-2.5">
                      <span className="inline-flex items-center gap-1 font-mono uppercase">
                        {t.direction === "upload" ? (
                          <ArrowUp className="h-3 w-3" />
                        ) : (
                          <ArrowDown className="h-3 w-3" />
                        )}
                        {t.direction}
                      </span>
                    </td>
                    <td className="px-4 py-2.5" style={{ color: "var(--text-secondary)" }}>
                      {driveName(t.drive_id)}
                    </td>
                    <td className="px-4 py-2.5">
                      <ChunkProgressBar
                        transferredBytes={t.transferred_bytes}
                        totalBytes={t.total_bytes}
                        status={t.status}
                        speedBytesPerSec={t.speed_bytes_per_sec}
                      />
                    </td>
                    <td className="px-4 py-2.5 font-mono" style={{ color: "var(--text-secondary)" }}>
                      {t.speed_bytes_per_sec > 0 ? `${formatBytes(t.speed_bytes_per_sec)}/s` : "—"}
                    </td>
                    <td className="px-4 py-2.5 font-mono uppercase">
                      <span
                        className="inline-flex items-center gap-1.5 rounded border px-2 py-0.5 text-[10px]"
                        style={{
                          borderColor:
                            t.status === "completed" || t.status === "in_progress" || t.status === "verifying"
                              ? "var(--text-primary)"
                              : "var(--border-subtle)",
                          backgroundColor:
                            t.status === "completed" ? "var(--text-primary)" : "transparent",
                          color:
                            t.status === "completed"
                              ? "var(--bg-main)"
                              : t.status === "failed" || t.status === "cancelled"
                                ? "var(--text-muted)"
                                : "var(--text-primary)",
                        }}
                      >
                        {t.status === "completed" && <CheckCircle2 className="h-3 w-3" />}
                        {t.status === "verifying" && <ShieldCheck className="h-3 w-3 animate-pulse" />}
                        {t.status === "in_progress" && (
                          <span
                            className="inline-block h-1.5 w-1.5 rounded-full animate-pulse"
                            style={{ backgroundColor: "var(--text-primary)" }}
                          />
                        )}
                        {t.status === "queued" && <Clock className="h-3 w-3" />}
                        {t.status === "paused" && <PauseCircle className="h-3 w-3" />}
                        {t.status === "failed" && <AlertTriangle className="h-3 w-3" />}
                        {t.status === "cancelled" && <Ban className="h-3 w-3" />}
                        {t.status.replace(/_/g, " ")}
                      </span>
                    </td>
                    <td className="px-4 py-2.5 text-right">
                      <div className="inline-flex items-center gap-1">
                        {canPause && (
                          <button
                            disabled={!!busyIds[t.id]}
                            onClick={async () => {
                              setActionError(null);
                              setBusyIds((prev) => ({ ...prev, [t.id]: true }));
                              try {
                                await api.pauseTransfer(t.id);
                                await onRefresh();
                              } catch (err) {
                                setActionError(String(err));
                              } finally {
                                setBusyIds((prev) => ({ ...prev, [t.id]: false }));
                              }
                            }}
                            title="Pause transfer"
                            className="mono-btn-secondary rounded p-1 disabled:opacity-50"
                          >
                            <Pause className="h-3.5 w-3.5" />
                          </button>
                        )}
                        {isPaused && (
                          <button
                            disabled={!!busyIds[t.id]}
                            onClick={async () => {
                              setActionError(null);
                              setBusyIds((prev) => ({ ...prev, [t.id]: true }));
                              try {
                                await api.resumeTransfer(t.id);
                                await onRefresh();
                              } catch (err) {
                                setActionError(String(err));
                              } finally {
                                setBusyIds((prev) => ({ ...prev, [t.id]: false }));
                              }
                            }}
                            title="Resume transfer"
                            className="mono-btn-secondary rounded p-1 disabled:opacity-50"
                          >
                            <Play className="h-3.5 w-3.5" />
                          </button>
                        )}
                        <button
                          disabled={!!busyIds[t.id]}
                          onClick={async () => {
                            setActionError(null);
                            setBusyIds((prev) => ({ ...prev, [t.id]: true }));
                            try {
                              await api.cancelTransfer(t.id);
                              await onRefresh();
                            } catch (err) {
                              setActionError(String(err));
                            } finally {
                              setBusyIds((prev) => ({ ...prev, [t.id]: false }));
                            }
                          }}
                          title={canPause || isPaused ? "Cancel & remove transfer" : "Remove from list"}
                          className="mono-btn-secondary rounded p-1 disabled:opacity-50"
                        >
                          <X className="h-3.5 w-3.5" />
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
    </div>
  );
}
