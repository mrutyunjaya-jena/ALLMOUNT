import type { TransferRecord } from "./types";

export function isTerminalTransferStatus(status: TransferRecord["status"]): boolean {
  return status === "completed" || status === "failed" || status === "cancelled";
}

function activeStatusRank(status: TransferRecord["status"]): number {
  switch (status) {
    case "queued":
      return 0;
    case "in_progress":
    case "paused":
      return 1;
    case "verifying":
      return 2;
    default:
      return 3;
  }
}

export function computeTransferPercentage(
  transferredBytes: number,
  totalBytes: number,
  status: TransferRecord["status"],
): number | null {
  if (status === "completed") {
    return 100;
  }
  if (totalBytes <= 0) {
    return null;
  }
  const pct = (transferredBytes / totalBytes) * 100;
  return Math.round(Math.min(99.99, Math.max(0, pct)) * 100) / 100;
}

function toEpochMs(iso: string): number {
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? ms : 0;
}

export function normalizeCompletedTransfer(record: TransferRecord): TransferRecord {
  if (record.status !== "completed") {
    return record;
  }
  const finalTransferred =
    record.total_bytes > 0 ? record.total_bytes : record.transferred_bytes;
  if (
    record.transferred_bytes === finalTransferred &&
    record.speed_bytes_per_sec === 0
  ) {
    return record;
  }
  return {
    ...record,
    transferred_bytes: finalTransferred,
    speed_bytes_per_sec: 0,
  };
}

export function mergeTransferRecord(
  existing: TransferRecord,
  rawIncoming: TransferRecord,
): TransferRecord {
  const incoming = normalizeCompletedTransfer(rawIncoming);

  // Never let any queued/in_progress/paused/verifying event overwrite a terminal record.
  if (isTerminalTransferStatus(existing.status) && !isTerminalTransferStatus(incoming.status)) {
    return existing;
  }

  // Transitioning from active/paused to a backend-confirmed terminal state is always authoritative.
  if (!isTerminalTransferStatus(existing.status) && isTerminalTransferStatus(incoming.status)) {
    return incoming;
  }

  // Deduplicate repeated terminal events so duplicate completion events never churn UI state.
  if (existing.status === "completed" && incoming.status === "completed") {
    if (
      existing.total_bytes === incoming.total_bytes &&
      existing.transferred_bytes === incoming.transferred_bytes &&
      existing.blake3_hash === incoming.blake3_hash
    ) {
      return existing;
    }
    return {
      ...existing,
      total_bytes: Math.max(existing.total_bytes, incoming.total_bytes),
      transferred_bytes: Math.max(
        existing.transferred_bytes,
        incoming.transferred_bytes,
      ),
      blake3_hash: incoming.blake3_hash ?? existing.blake3_hash,
      speed_bytes_per_sec: 0,
    };
  }

  if (isTerminalTransferStatus(existing.status) && isTerminalTransferStatus(incoming.status)) {
    return existing.status === incoming.status ? existing : incoming;
  }

  // Handle transitions between active/paused states using real UTC timestamps.
  const existingMs = toEpochMs(existing.updated_at);
  const incomingMs = toEpochMs(incoming.updated_at);
  if (incomingMs > 0 && existingMs > 0 && incomingMs < existingMs) {
    return existing;
  }

  // Within the same millisecond (e.g. fast small-file uploads), block backward phase transitions.
  if (
    incomingMs === existingMs &&
    activeStatusRank(incoming.status) < activeStatusRank(existing.status)
  ) {
    return existing;
  }

  // Prevent out-of-order byte regression within the same active transfer phase.
  if (
    existing.status === incoming.status &&
    (incoming.status === "in_progress" || incoming.status === "verifying") &&
    incoming.transferred_bytes < existing.transferred_bytes
  ) {
    return existing;
  }

  return incoming;
}

export function mergeTransferList(
  prev: TransferRecord[],
  polled: TransferRecord[],
  pollStartedAtMs?: number,
): TransferRecord[] {
  const prevById = new Map(prev.map((t) => [t.id, t]));
  const seen = new Set<string>();
  const merged = polled.map((item) => {
    seen.add(item.id);
    const existing = prevById.get(item.id);
    return existing ? mergeTransferRecord(existing, item) : normalizeCompletedTransfer(item);
  });

  // Preserve live event items created right after the poll snapshot started.
  if (pollStartedAtMs !== undefined) {
    const newerInFlight = prev.filter(
      (t) => !seen.has(t.id) && toEpochMs(t.created_at) >= pollStartedAtMs - 1000,
    );
    if (newerInFlight.length > 0) {
      return [...newerInFlight, ...merged];
    }
  }

  return merged;
}
