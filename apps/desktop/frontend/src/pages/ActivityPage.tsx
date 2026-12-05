import { formatTime } from "../api";
import type { ActivityEntry } from "../types";

interface ActivityPageProps {
  activity: ActivityEntry[];
}

export function ActivityPage({ activity }: ActivityPageProps) {
  return (
    <div className="space-y-4">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">Activity</h1>
        <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
          Audit log for Telegram authentication, drive mounts, transfers, and filesystem operations.
        </p>
      </div>

      <div className="mono-card overflow-hidden rounded-lg">
        {activity.length === 0 ? (
          <div className="py-12 text-center text-xs" style={{ color: "var(--text-muted)" }}>
            No activity logged yet.
          </div>
        ) : (
          <div className="divide-y" style={{ borderColor: "var(--border-subtle)" }}>
            {activity.map((item) => (
              <div key={item.id} className="flex items-start justify-between gap-4 px-4 py-3 text-xs">
                <div className="space-y-0.5">
                  <div className="flex items-center gap-2">
                    <span
                      className="rounded border px-1.5 py-0.5 font-mono text-[10px] uppercase"
                      style={{ borderColor: "var(--border-subtle)" }}
                    >
                      {item.category}
                    </span>
                    <span
                      className="font-mono text-[10px] uppercase"
                      style={{ color: "var(--text-muted)" }}
                    >
                      {item.level}
                    </span>
                  </div>
                  <div className="pt-0.5">{item.message}</div>
                </div>
                <div className="shrink-0 font-mono text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {formatTime(item.created_at)}
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
