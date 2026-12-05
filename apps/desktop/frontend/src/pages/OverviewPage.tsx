import { formatBytes, formatTime } from "../api";
import type { ActivityEntry, DriveRecord, NavSection, OverviewStats } from "../types";

interface OverviewPageProps {
  stats: OverviewStats | null;
  drives: DriveRecord[];
  activity: ActivityEntry[];
  onNavigate: (section: NavSection) => void;
}

export function OverviewPage({ stats, drives, activity, onNavigate }: OverviewPageProps) {
  const cards = [
    { label: "Total Drives", value: stats?.total_drives ?? 0 },
    { label: "Mounted Drives", value: stats?.mounted_drives ?? 0 },
    {
      label: "Connected Accounts",
      value: `${stats?.connected_accounts ?? 0} / ${stats?.total_accounts ?? 0}`,
    },
    { label: "Active Uploads", value: stats?.active_uploads ?? 0 },
    { label: "Active Downloads", value: stats?.active_downloads ?? 0 },
    { label: "Local Cache", value: formatBytes(stats?.cache_bytes_used ?? 0) },
  ];

  return (
    <div className="space-y-6">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">Overview</h1>
          <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
            Mount Everything. Access Anywhere.
          </p>
        </div>
        <div className="flex gap-2">
          <button
            onClick={() => onNavigate("accounts")}
            className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
          >
            Manage Accounts
          </button>
          <button
            onClick={() => onNavigate("drives")}
            className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
          >
            Manage Drives
          </button>
        </div>
      </div>

      <div className="grid grid-cols-2 gap-3 lg:grid-cols-3">
        {cards.map((card) => (
          <div key={card.label} className="mono-card rounded-lg p-4">
            <div className="text-xs font-medium uppercase tracking-wider" style={{ color: "var(--text-muted)" }}>
              {card.label}
            </div>
            <div className="mt-2 font-mono text-2xl font-semibold tracking-tight">{card.value}</div>
          </div>
        ))}
      </div>

      <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
        <div className="mono-card rounded-lg p-4">
          <div className="mb-3 flex items-center justify-between">
            <h2 className="text-sm font-semibold">Drive Status</h2>
            <button
              onClick={() => onNavigate("drives")}
              className="text-xs underline underline-offset-4"
              style={{ color: "var(--text-secondary)" }}
            >
              View all
            </button>
          </div>
          {drives.length === 0 ? (
            <p className="py-6 text-center text-xs" style={{ color: "var(--text-muted)" }}>
              No virtual drives configured yet. Connect a Telegram account and create your first drive.
            </p>
          ) : (
            <div className="divide-y" style={{ borderColor: "var(--border-subtle)" }}>
              {drives.map((d) => (
                <div key={d.id} className="flex items-center justify-between py-2.5 text-sm">
                  <div>
                    <div className="font-medium">{d.name}</div>
                    <div className="font-mono text-xs" style={{ color: "var(--text-muted)" }}>
                      {d.mount_config.windows_drive_letter
                        ? `${d.mount_config.windows_drive_letter}:\\`
                        : "Unassigned"}{" "}
                      · Telegram
                    </div>
                  </div>
                  <span
                    className="rounded border px-2 py-0.5 font-mono text-[11px] uppercase"
                    style={{
                      borderColor:
                        d.status === "mounted" ? "var(--text-primary)" : "var(--border-subtle)",
                      backgroundColor: d.status === "mounted" ? "var(--text-primary)" : "transparent",
                      color: d.status === "mounted" ? "var(--bg-main)" : "var(--text-secondary)",
                    }}
                  >
                    {d.status}
                  </span>
                </div>
              ))}
            </div>
          )}
        </div>

        <div className="mono-card rounded-lg p-4">
          <div className="mb-3 flex items-center justify-between">
            <h2 className="text-sm font-semibold">Recent Activity</h2>
            <button
              onClick={() => onNavigate("activity")}
              className="text-xs underline underline-offset-4"
              style={{ color: "var(--text-secondary)" }}
            >
              Full log
            </button>
          </div>
          {activity.length === 0 ? (
            <p className="py-6 text-center text-xs" style={{ color: "var(--text-muted)" }}>
              No activity recorded yet.
            </p>
          ) : (
            <div className="divide-y" style={{ borderColor: "var(--border-subtle)" }}>
              {activity.slice(0, 6).map((item) => (
                <div key={item.id} className="py-2 text-xs">
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-mono uppercase" style={{ color: "var(--text-muted)" }}>
                      [{item.category}]
                    </span>
                    <span style={{ color: "var(--text-muted)" }}>
                      {formatTime(item.created_at)}
                    </span>
                  </div>
                  <div className="mt-0.5">{item.message}</div>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
