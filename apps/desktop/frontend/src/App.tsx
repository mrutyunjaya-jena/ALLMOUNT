import { useCallback, useEffect, useState } from "react";
import { api } from "./api";
import { Sidebar } from "./components/Sidebar";
import { AboutPage } from "./pages/AboutPage";
import { AccountsPage } from "./pages/AccountsPage";
import { ActivityPage } from "./pages/ActivityPage";
import { DrivesPage } from "./pages/DrivesPage";
import { FileManagerPage } from "./pages/FileManagerPage";
import { OverviewPage } from "./pages/OverviewPage";
import { SettingsPage } from "./pages/SettingsPage";
import { TransfersPage } from "./pages/TransfersPage";
import type {
  AccountRecord,
  ActivityEntry,
  AppSettings,
  DriveRecord,
  NavSection,
  OverviewStats,
  TelegramApiCredentialStatus,
  ThemePreference,
  TransferRecord,
} from "./types";

const DEFAULT_SETTINGS: AppSettings = {
  theme: "system",
  launch_on_startup: false,
  default_mount_drive_letter: "T",
  max_cache_size_mb: 2048,
  cache_ttl_seconds: 300,
  max_concurrent_transfers: 3,
  enable_notifications: true,
  log_level: "info",
};

function applyThemeClass(pref: ThemePreference) {
  const root = document.documentElement;
  const prefersDark = window.matchMedia("(prefers-color-scheme: dark)").matches;
  const useDark = pref === "dark" || (pref === "system" && prefersDark);
  root.classList.toggle("dark", useDark);
}

export function App() {
  const [section, setSection] = useState<NavSection>("overview");
  const [selectedDriveId, setSelectedDriveId] = useState<string | null>(null);
  const [stats, setStats] = useState<OverviewStats | null>(null);
  const [drives, setDrives] = useState<DriveRecord[]>([]);
  const [accounts, setAccounts] = useState<AccountRecord[]>([]);
  const [apiStatus, setApiStatus] = useState<TelegramApiCredentialStatus | null>(null);
  const [transfers, setTransfers] = useState<TransferRecord[]>([]);
  const [activity, setActivity] = useState<ActivityEntry[]>([]);
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const [treeVersion, setTreeVersion] = useState(0);

  const refreshAll = useCallback(async () => {
    const [ov, dr, ac, st, tr, act, cfg] = await Promise.all([
      api.getOverviewStats(),
      api.listDrives(),
      api.listAccounts(),
      api.getTelegramApiStatus(),
      api.listTransfers(),
      api.listActivity(),
      api.getSettings(),
    ]);
    setStats(ov);
    setDrives(dr);
    setAccounts(ac);
    setApiStatus(st);
    setTransfers(tr);
    setActivity(act);
    setSettings(cfg);
    applyThemeClass(cfg.theme);
  }, []);

  useEffect(() => {
    void refreshAll();
  }, [refreshAll]);

  useEffect(() => {
    applyThemeClass(settings.theme);
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const listener = () => applyThemeClass(settings.theme);
    mq.addEventListener("change", listener);
    return () => mq.removeEventListener("change", listener);
  }, [settings.theme]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void api
      .subscribeEvents((ev) => {
        if (ev.type === "account_updated") {
          setAccounts((prev) => {
            const exists = prev.some((a) => a.id === ev.payload.id);
            return exists
              ? prev.map((a) => (a.id === ev.payload.id ? ev.payload : a))
              : [...prev, ev.payload];
          });
          void api.getOverviewStats().then(setStats);
        } else if (ev.type === "account_removed") {
          setAccounts((prev) => prev.filter((a) => a.id !== ev.payload.account_id));
          void api.getOverviewStats().then(setStats);
        } else if (ev.type === "drive_updated") {
          setDrives((prev) => {
            const exists = prev.some((d) => d.id === ev.payload.id);
            return exists
              ? prev.map((d) => (d.id === ev.payload.id ? ev.payload : d))
              : [...prev, ev.payload];
          });
          void api.getOverviewStats().then(setStats);
        } else if (ev.type === "drive_removed") {
          setDrives((prev) => prev.filter((d) => d.id !== ev.payload.drive_id));
          void api.getOverviewStats().then(setStats);
        } else if (ev.type === "drive_tree_changed") {
          setTreeVersion((v) => v + 1);
        } else if (ev.type === "transfer_updated") {
          setTransfers((prev) => {
            const exists = prev.some((t) => t.id === ev.payload.id);
            return exists
              ? prev.map((t) => (t.id === ev.payload.id ? ev.payload : t))
              : [ev.payload, ...prev];
          });
          void api.getOverviewStats().then(setStats);
        } else if (ev.type === "activity_logged") {
          setActivity((prev) => [ev.payload, ...prev].slice(0, 200));
        }
      })
      .then((fn) => {
        unlisten = fn;
      });
    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  const activeTransfers = (stats?.active_uploads ?? 0) + (stats?.active_downloads ?? 0);

  return (
    <div className="flex h-screen w-screen overflow-hidden" style={{ backgroundColor: "var(--bg-main)" }}>
      <Sidebar
        active={section}
        onSelect={setSection}
        mountedCount={stats?.mounted_drives ?? 0}
        connectedAccounts={stats?.connected_accounts ?? 0}
        activeTransfers={activeTransfers}
      />
      <main className="flex-1 overflow-y-auto px-8 py-6">
        <div className="mx-auto max-w-5xl">
          {section === "overview" && (
            <OverviewPage
              stats={stats}
              drives={drives}
              activity={activity}
              onNavigate={setSection}
            />
          )}
          {section === "drives" && (
            <DrivesPage
              drives={drives}
              accounts={accounts}
              onRefresh={refreshAll}
              onOpenFiles={(id) => {
                setSelectedDriveId(id);
                setSection("files");
              }}
            />
          )}
          {section === "accounts" && (
            <AccountsPage
              accounts={accounts}
              apiStatus={apiStatus}
              onRefresh={refreshAll}
            />
          )}
          {section === "files" && (
            <FileManagerPage
              drives={drives}
              selectedDriveId={selectedDriveId}
              onSelectDrive={setSelectedDriveId}
              treeVersion={treeVersion}
            />
          )}
          {section === "transfers" && (
            <TransfersPage
              transfers={transfers}
              drives={drives}
              onRefresh={refreshAll}
            />
          )}
          {section === "activity" && <ActivityPage activity={activity} />}
          {section === "settings" && (
            <SettingsPage
              settings={settings}
              cacheBytesUsed={stats?.cache_bytes_used ?? 0}
              onSave={async (next) => {
                const saved = await api.saveSettings(next);
                setSettings(saved);
                applyThemeClass(saved.theme);
              }}
              onRefresh={refreshAll}
            />
          )}
          {section === "about" && <AboutPage />}
        </div>
      </main>
    </div>
  );
}
export default App;
