import { ArrowDown, ArrowUp, X } from "lucide-react";
import { api, formatBytes } from "../api";
import type { DriveRecord, TransferRecord } from "../types";

interface TransfersPageProps {
  transfers: TransferRecord[];
  drives: DriveRecord[];
  onRefresh: () => Promise<void>;
}

export function TransfersPage({ transfers, drives, onRefresh }: TransfersPageProps) {
  const driveName = (id: string) => drives.find((d) => d.id === id)?.name ?? id;

  return (
    <div className="space-y-4">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">Transfers</h1>
        <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
          Queued, active, and completed uploads and downloads with BLAKE3 integrity verification.
        </p>
      </div>

      <div className="mono-card overflow-hidden rounded-lg">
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
                const pct =
                  t.total_bytes > 0
                    ? Math.min(100, Math.round((t.transferred_bytes / t.total_bytes) * 100))
                    : 0;
                const active =
                  t.status === "queued" || t.status === "in_progress" || t.status === "verifying";
                return (
                  <tr key={t.id}>
                    <td className="px-4 py-2.5">
                      <div className="font-medium">{t.file_name}</div>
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
                      <div className="flex items-center gap-2">
                        <div
                          className="h-1.5 w-24 overflow-hidden rounded-full"
                          style={{ backgroundColor: "var(--bg-muted)" }}
                        >
                          <div
                            className="h-full transition-all"
                            style={{
                              width: `${pct}%`,
                              backgroundColor: "var(--text-primary)",
                            }}
                          />
                        </div>
                        <span className="font-mono text-[11px]" style={{ color: "var(--text-secondary)" }}>
                          {pct}% ({formatBytes(t.transferred_bytes)} / {formatBytes(t.total_bytes)})
                        </span>
                      </div>
                    </td>
                    <td className="px-4 py-2.5 font-mono" style={{ color: "var(--text-secondary)" }}>
                      {t.speed_bytes_per_sec > 0 ? `${formatBytes(t.speed_bytes_per_sec)}/s` : "—"}
                    </td>
                    <td className="px-4 py-2.5 font-mono uppercase">{t.status.replace(/_/g, " ")}</td>
                    <td className="px-4 py-2.5 text-right">
                      {active && (
                        <button
                          onClick={async () => {
                            await api.cancelTransfer(t.id);
                            await onRefresh();
                          }}
                          title="Cancel transfer"
                          className="mono-btn-secondary rounded p-1"
                        >
                          <X className="h-3.5 w-3.5" />
                        </button>
                      )}
                    </td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}
