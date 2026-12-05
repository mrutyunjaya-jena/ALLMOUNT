import assert from "node:assert/strict";
import test from "node:test";
import {
  computeTransferPercentage,
  mergeTransferList,
  mergeTransferRecord,
  normalizeCompletedTransfer,
} from "../src/transferState.ts";
import type { TransferRecord } from "../src/types.ts";

function makeRecord(overrides: Partial<TransferRecord> = {}): TransferRecord {
  return {
    id: "t-1",
    drive_id: "d-1",
    node_id: "n-1",
    file_name: "video.mp4",
    direction: "upload",
    total_bytes: 1000,
    transferred_bytes: 0,
    speed_bytes_per_sec: 0,
    status: "queued",
    error_message: null,
    local_path: "/video.mp4",
    blake3_hash: "abc123",
    created_at: "2026-12-05T17:00:00.000Z",
    updated_at: "2026-12-05T17:00:00.000Z",
    ...overrides,
  };
}

test("stale progress cannot overwrite completed transfer even with later or malformed timestamp", () => {
  const completed = makeRecord({
    status: "completed",
    transferred_bytes: 1000,
    speed_bytes_per_sec: 0,
    updated_at: "2026-12-05T17:00:05Z",
  });
  const staleProgress = makeRecord({
    status: "in_progress",
    transferred_bytes: 600,
    speed_bytes_per_sec: 5000,
    updated_at: "2026-12-05T17:00:06.500Z",
  });

  const merged = mergeTransferRecord(completed, staleProgress);
  assert.equal(merged.status, "completed");
  assert.equal(merged.transferred_bytes, 1000);
  assert.equal(merged.speed_bytes_per_sec, 0);
});

test("out-of-order progress events never regress transferred_bytes", () => {
  const ahead = makeRecord({
    status: "in_progress",
    transferred_bytes: 700,
    updated_at: "2026-12-05T17:00:02.500Z",
  });
  const olderTimestamp = makeRecord({
    status: "in_progress",
    transferred_bytes: 300,
    updated_at: "2026-12-05T17:00:02Z",
  });
  const smallerSameTime = makeRecord({
    status: "in_progress",
    transferred_bytes: 500,
    updated_at: "2026-12-05T17:00:02.500Z",
  });

  assert.equal(mergeTransferRecord(ahead, olderTimestamp).transferred_bytes, 700);
  assert.equal(mergeTransferRecord(ahead, smallerSameTime).transferred_bytes, 700);
});

test("duplicate completion events preserve referential identity and atomic fields", () => {
  const firstCompleted = normalizeCompletedTransfer(
    makeRecord({
      status: "completed",
      transferred_bytes: 950,
      total_bytes: 1000,
      speed_bytes_per_sec: 1200,
    }),
  );
  assert.equal(firstCompleted.transferred_bytes, 1000);
  assert.equal(firstCompleted.speed_bytes_per_sec, 0);

  const duplicateCompleted = makeRecord({
    status: "completed",
    transferred_bytes: 1000,
    total_bytes: 1000,
    speed_bytes_per_sec: 0,
  });
  assert.equal(mergeTransferRecord(firstCompleted, duplicateCompleted), firstCompleted);
});

test("failed and cancelled terminal states are preserved against stale active polls", () => {
  const failed = makeRecord({
    status: "failed",
    transferred_bytes: 400,
    error_message: "network error",
  });
  const cancelled = makeRecord({
    id: "t-2",
    status: "cancelled",
    transferred_bytes: 200,
  });
  const staleActive = makeRecord({
    status: "in_progress",
    transferred_bytes: 800,
  });
  const staleCancelledActive = makeRecord({
    id: "t-2",
    status: "verifying",
    transferred_bytes: 999,
  });

  const merged = mergeTransferList(
    [failed, cancelled],
    [staleActive, staleCancelledActive],
  );
  assert.equal(merged[0].status, "failed");
  assert.equal(merged[1].status, "cancelled");
});

test("mergeTransferList retains brand-new live transfers created during an in-flight poll", () => {
  const pollStartedAtMs = Date.parse("2026-12-05T17:00:10.000Z");
  const liveCreated = makeRecord({
    id: "t-live",
    status: "in_progress",
    created_at: "2026-12-05T17:00:10.050Z",
    updated_at: "2026-12-05T17:00:10.050Z",
  });
  const olderCompleted = makeRecord({
    id: "t-old",
    status: "completed",
    transferred_bytes: 1000,
    created_at: "2026-12-05T17:00:01.000Z",
    updated_at: "2026-12-05T17:00:02.000Z",
  });

  const merged = mergeTransferList([liveCreated, olderCompleted], [olderCompleted], pollStartedAtMs);
  assert.equal(merged.length, 2);
  assert.equal(merged[0].id, "t-live");
  assert.equal(merged[1].id, "t-old");
  assert.equal(merged[1].status, "completed");
});

test("same-millisecond delayed lower-rank events cannot regress fast small-file uploads", () => {
  const sameTs = "2026-12-05T17:00:12.345Z";
  const inProgress = makeRecord({
    status: "in_progress",
    transferred_bytes: 128,
    total_bytes: 256,
    updated_at: sameTs,
  });
  const delayedQueued = makeRecord({
    status: "queued",
    transferred_bytes: 0,
    total_bytes: 256,
    updated_at: sameTs,
  });
  assert.equal(mergeTransferRecord(inProgress, delayedQueued), inProgress);

  const verifying = makeRecord({
    status: "verifying",
    transferred_bytes: 256,
    total_bytes: 256,
    updated_at: sameTs,
  });
  const delayedProgress = makeRecord({
    status: "in_progress",
    transferred_bytes: 200,
    total_bytes: 256,
    updated_at: sameTs,
  });
  assert.equal(mergeTransferRecord(verifying, delayedProgress), verifying);
});

test("computeTransferPercentage handles unknown total size cleanly without faking 100%", () => {
  assert.equal(computeTransferPercentage(5120, 0, "in_progress"), null);
  assert.equal(computeTransferPercentage(0, 0, "completed"), 100);
  assert.equal(computeTransferPercentage(999999, 1000000, "verifying"), 99.99);
});
