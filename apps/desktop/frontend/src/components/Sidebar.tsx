import {
  Activity,
  ArrowLeftRight,
  FolderOpen,
  HardDrive,
  Info,
  LayoutGrid,
  Settings,
  Users,
} from "lucide-react";
import type { NavSection } from "../types";

interface SidebarProps {
  active: NavSection;
  onSelect: (section: NavSection) => void;
  mountedCount: number;
  connectedAccounts: number;
  activeTransfers: number;
}

const ITEMS: Array<{
  id: NavSection;
  label: string;
  icon: React.ComponentType<{ className?: string }>;
}> = [
  { id: "overview", label: "Overview", icon: LayoutGrid },
  { id: "drives", label: "Drives", icon: HardDrive },
  { id: "accounts", label: "Accounts", icon: Users },
  { id: "files", label: "File Manager", icon: FolderOpen },
  { id: "transfers", label: "Transfers", icon: ArrowLeftRight },
  { id: "activity", label: "Activity", icon: Activity },
  { id: "settings", label: "Settings", icon: Settings },
  { id: "about", label: "About ALLMOUNT", icon: Info },
];

export function Sidebar({
  active,
  onSelect,
  mountedCount,
  connectedAccounts,
  activeTransfers,
}: SidebarProps) {
  const badgeFor = (id: NavSection): number | null => {
    if (id === "drives" && mountedCount > 0) return mountedCount;
    if (id === "accounts" && connectedAccounts > 0) return connectedAccounts;
    if (id === "transfers" && activeTransfers > 0) return activeTransfers;
    return null;
  };

  return (
    <aside
      className="flex h-full w-60 shrink-0 flex-col border-r px-3 py-5"
      style={{
        backgroundColor: "var(--bg-sidebar)",
        borderColor: "var(--border-subtle)",
      }}
    >
      <div className="mb-6 flex items-center gap-2.5 px-2.5">
        <div
          className="flex h-7 w-7 items-center justify-center border text-xs font-semibold tracking-tight"
          style={{
            borderColor: "var(--text-primary)",
            backgroundColor: "var(--text-primary)",
            color: "var(--bg-main)",
          }}
        >
          AM
        </div>
        <div>
          <div className="text-sm font-semibold tracking-tight">ALLMOUNT</div>
          <div className="text-[11px]" style={{ color: "var(--text-muted)" }}>
            Virtual Drive Manager
          </div>
        </div>
      </div>

      <nav className="flex flex-1 flex-col gap-1">
        {ITEMS.map((item) => {
          const Icon = item.icon;
          const isActive = active === item.id;
          const badge = badgeFor(item.id);
          return (
            <button
              key={item.id}
              onClick={() => onSelect(item.id)}
              className="flex items-center justify-between rounded-md px-2.5 py-2 text-left text-sm transition-colors"
              style={{
                backgroundColor: isActive ? "var(--bg-hover)" : "transparent",
                color: isActive ? "var(--text-primary)" : "var(--text-secondary)",
                fontWeight: isActive ? 500 : 400,
              }}
            >
              <span className="flex items-center gap-2.5">
                <Icon className="h-4 w-4 shrink-0" />
                <span>{item.label}</span>
              </span>
              {badge !== null && (
                <span
                  className="rounded px-1.5 py-0.5 font-mono text-[11px]"
                  style={{
                    backgroundColor: "var(--bg-muted)",
                    color: "var(--text-primary)",
                    border: "1px solid var(--border-subtle)",
                  }}
                >
                  {badge}
                </span>
              )}
            </button>
          );
        })}
      </nav>

      <div
        className="mt-4 border-t pt-3 text-[11px]"
        style={{ borderColor: "var(--border-subtle)", color: "var(--text-muted)" }}
      >
        <div>Windows · WinFsp + TDLib</div>
      </div>
    </aside>
  );
}
