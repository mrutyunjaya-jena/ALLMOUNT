import { formatBytes } from "../api";
import type { TransferStatus } from "../types";

interface ChunkProgressBarProps {
  transferredBytes: number;
  totalBytes: number;
  status: TransferStatus;
  speedBytesPerSec?: number;
  segments?: number;
  compact?: boolean;
}

function formatEta(remainingBytes: number, speedBytesPerSec: number): string | null {
  if (remainingBytes <= 0 || speedBytesPerSec <= 0) return null;
  const secs = Math.ceil(remainingBytes / speedBytesPerSec);
  if (secs < 60) return `${secs}s left`;
  const mins = Math.floor(secs / 60);
  const remSecs = secs % 60;
  if (mins < 60) return `${mins}m ${remSecs}s left`;
  const hrs = Math.floor(mins / 60);
  return `${hrs}h ${mins % 60}m left`;
}

export function ChunkProgressBar({
  transferredBytes,
  totalBytes,
  status,
  speedBytesPerSec,
  segments = 12,
  compact = false,
}: ChunkProgressBarProps) {
  const isActive =
    status === "queued" || status === "in_progress" || status === "verifying";
  const isPaused = status === "paused";
  const isFailed = status === "failed" || status === "cancelled";
  const isCompleted = status === "completed";
  const hasKnownSize = totalBytes > 0;

  // Never display 100% until the backend confirms `completed`, and never show a fake %
  // when total file size is unknown (`totalBytes === 0`).
  const rawPct = isCompleted
    ? 100
    : hasKnownSize
      ? Math.min(99, (transferredBytes / totalBytes) * 100)
      : null;

  const displayPct =
    rawPct === null
      ? null
      : isCompleted
        ? "100"
        : rawPct > 0 && rawPct < 1
          ? rawPct.toFixed(1)
          : String(Math.round(rawPct));

  const chunkBytes = hasKnownSize ? totalBytes / segments : 0;
  const fills = Array.from({ length: segments }, (_, idx) => {
    if (isCompleted) return 100;
    if (!hasKnownSize || chunkBytes <= 0) {
      return 0;
    }
    const start = idx * chunkBytes;
    const frac = Math.max(0, Math.min(1, (transferredBytes - start) / chunkBytes));
    // Hold the final chunk just shy of full until backend confirms completion.
    const cap = idx === segments - 1 ? 99 : 100;
    return Math.min(cap, frac * 100);
  });

  const activeIdx = isActive && hasKnownSize ? fills.findIndex((f) => f < 99.9) : -1;
  const completedChunks = isCompleted
    ? segments
    : fills.filter((f) => f >= 99.9).length;
  const currentChunkDisplay = isCompleted
    ? segments
    : activeIdx >= 0
      ? activeIdx + 1
      : completedChunks;

  const shownTransferred = isCompleted && hasKnownSize ? totalBytes : transferredBytes;
  const eta =
    status === "in_progress" && hasKnownSize && speedBytesPerSec
      ? formatEta(totalBytes - shownTransferred, speedBytesPerSec)
      : null;

  return (
    <div className={compact ? "min-w-[175px] space-y-1" : "min-w-[230px] space-y-1"}>
      <div
        className="flex shrink-0 items-center gap-[2px]"
        role="progressbar"
        aria-valuenow={rawPct === null ? undefined : Number(displayPct)}
        aria-valuemin={0}
        aria-valuemax={100}
      >
        {fills.map((fill, idx) => {
          const isCurrent = isActive && idx === activeIdx;
          const isIndeterminateActive = isActive && (!hasKnownSize || transferredBytes === 0);
          return (
            <div
              key={idx}
              className={`relative h-3 flex-1 overflow-hidden rounded-[2px] border ${
                isIndeterminateActive && idx === 0 ? "animate-pulse" : ""
              }`}
              style={{
                borderColor: isCurrent
                  ? "var(--text-primary)"
                  : "var(--border-subtle)",
                backgroundColor: "var(--bg-hover)",
              }}
            >
              {fill > 0 && (
                <div
                  className={`h-full transition-all duration-100 ease-linear ${
                    isCurrent ? "animate-pulse" : ""
                  }`}
                  style={{
                    width: `${fill}%`,
                    backgroundColor: isFailed
                      ? "var(--text-muted)"
                      : isPaused
                        ? "var(--text-secondary)"
                        : "var(--text-primary)",
                    opacity: isFailed ? 0.55 : isPaused ? 0.75 : 1,
                  }}
                />
              )}
            </div>
          );
        })}
      </div>
      <div
        className="flex items-center justify-between gap-2 font-mono text-[10px]"
        style={{ color: "var(--text-secondary)" }}
      >
        <span>
          {displayPct !== null
            ? status === "verifying"
              ? `Verifying · ${displayPct}%`
              : `${displayPct}% · Chunk ${currentChunkDisplay}/${segments}`
            : status === "verifying"
              ? "Verifying…"
              : isActive
                ? "Streaming · Size unknown"
                : status === "paused"
                  ? "Paused · Size unknown"
                  : status === "failed"
                    ? "Failed"
                    : "Cancelled"}
        </span>
        <span>
          {hasKnownSize
            ? `${formatBytes(shownTransferred)} / ${formatBytes(totalBytes)}`
            : isCompleted
              ? `${formatBytes(shownTransferred)} / ${formatBytes(shownTransferred)}`
              : `${formatBytes(shownTransferred)} / ?`}
          {!compact && eta ? ` · ${eta}` : ""}
        </span>
      </div>
    </div>
  );
}
