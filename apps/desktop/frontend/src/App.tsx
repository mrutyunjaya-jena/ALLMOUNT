import { useCallback, useEffect, useRef, useState } from "react";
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
import {
  computeTransferPercentage,
  mergeTransferList,
  mergeTransferRecord,
  normalizeCompletedTransfer,
} from "./transferState";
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
  auto_download: false,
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
  const [settingsTab, setSettingsTab] = useState<"general" | "api">("general");
  const [selectedDriveId, setSelectedDriveId] = useState<string | null>(null);
  const [stats, setStats] = useState<OverviewStats | null>(null);
  const [drives, setDrives] = useState<DriveRecord[]>([]);
  const [accounts, setAccounts] = useState<AccountRecord[]>([]);
  const [apiStatus, setApiStatus] = useState<TelegramApiCredentialStatus | null>(null);
  const [transfers, setTransfers] = useState<TransferRecord[]>([]);
  const [activity, setActivity] = useState<ActivityEntry[]>([]);
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const [treeVersion, setTreeVersion] = useState(0);
  const rxSeqRef = useRef<Map<string, number>>(new Map());

  const logFrontendUploadDiag = useCallback(
    (
      transferId: string,
      eventType: string,
      transferredBytes: number,
      totalBytes: number,
      status: TransferRecord["status"],
      detail?: string,
    ) => {
      const nextSeq = (rxSeqRef.current.get(transferId) ?? 0) + 1;
      rxSeqRef.current.set(transferId, nextSeq);
      const entry = {
        transfer_id: transferId,
        seq: nextSeq,
        event_type: eventType,
        transferred_bytes: transferredBytes,
        total_bytes: totalBytes,
        percentage: computeTransferPercentage(transferredBytes, totalBytes, status),
        status,
        timestamp: new Date().toISOString(),
        layer: "react_frontend",
        detail,
      };
      console.info("[upload-diag]", entry);
      void api.recordUploadDiag(entry).catch(() => {});
    },
    [],
  );

  const refreshAll = useCallback(async () => {
    const pollStartedAtMs = Date.now();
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
    setTransfers((prev) => mergeTransferList(prev, tr, pollStartedAtMs));
    setActivity(act);
    setSettings(cfg);
    applyThemeClass(cfg.theme);
  }, []);

  const refreshTransfers = useCallback(async () => {
    const pollStartedAtMs = Date.now();
    const [tr, ov] = await Promise.all([api.listTransfers(), api.getOverviewStats()]);
    for (const item of tr) {
      if (item.direction === "upload" && item.status !== "completed" && item.status !== "failed" && item.status !== "cancelled") {
        logFrontendUploadDiag(
          item.id,
          "react_poll_upload",
          item.transferred_bytes,
          item.total_bytes,
          item.status,
        );
      }
    }
    setTransfers((prev) => mergeTransferList(prev, tr, pollStartedAtMs));
    setStats(ov);
  }, [logFrontendUploadDiag]);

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
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    let lastStatsAt = 0;
    const maybeRefreshStats = (force: boolean) => {
      const now = Date.now();
      if (!force && now - lastStatsAt < 1500) {
        return;
      }
      lastStatsAt = now;
      void api.getOverviewStats().then((s) => {
        if (!cancelled) setStats(s);
      });
    };
    void api
      .subscribeEvents((ev) => {
        if (cancelled) return;
        if (ev.type === "account_updated") {
          setAccounts((prev) => {
            const exists = prev.some((a) => a.id === ev.payload.id);
            return exists
              ? prev.map((a) => (a.id === ev.payload.id ? ev.payload : a))
              : [...prev, ev.payload];
          });
          maybeRefreshStats(true);
        } else if (ev.type === "account_removed") {
          setAccounts((prev) => prev.filter((a) => a.id !== ev.payload.account_id));
          maybeRefreshStats(true);
        } else if (ev.type === "drive_updated") {
          setDrives((prev) => {
            const exists = prev.some((d) => d.id === ev.payload.id);
            return exists
              ? prev.map((d) => (d.id === ev.payload.id ? ev.payload : d))
              : [...prev, ev.payload];
          });
          maybeRefreshStats(true);
        } else if (ev.type === "drive_removed") {
          setDrives((prev) => prev.filter((d) => d.id !== ev.payload.drive_id));
          setSelectedDriveId((prev) => (prev === ev.payload.drive_id ? null : prev));
          maybeRefreshStats(true);
        } else if (ev.type === "drive_tree_changed") {
          setTreeVersion((v) => v + 1);
        } else if (ev.type === "transfer_updated") {
          const payload = normalizeCompletedTransfer(ev.payload);
          if (payload.direction === "upload") {
            logFrontendUploadDiag(
              payload.id,
              "react_rx_transfer_updated",
              payload.transferred_bytes,
              payload.total_bytes,
              payload.status,
            );
          }
          setTransfers((prev) => {
            const exists = prev.some((t) => t.id === payload.id);
            if (!exists) {
              return [payload, ...prev];
            }
            let changed = false;
            const next = prev.map((t) => {
              if (t.id !== payload.id) return t;
              const merged = mergeTransferRecord(t, payload);
              if (merged !== t) changed = true;
              return merged;
            });
            return changed ? next : prev;
          });
          maybeRefreshStats(ev.payload.status !== "in_progress");
        } else if (ev.type === "transfer_removed") {
          logFrontendUploadDiag(
            ev.payload.transfer_id,
            "react_rx_transfer_removed",
            0,
            0,
            "cancelled",
          );
          setTransfers((prev) => prev.filter((t) => t.id !== ev.payload.transfer_id));
          maybeRefreshStats(true);
        } else if (ev.type === "activity_logged") {
          setActivity((prev) => [ev.payload, ...prev].slice(0, 200));
        }
      })
      .then((fn) => {
        if (cancelled) {
          fn();
        } else {
          unlisten = fn;
          void refreshTransfers();
        }
      });
    return () => {
      cancelled = true;
      if (unlisten) unlisten();
    };
  }, [logFrontendUploadDiag, refreshTransfers]);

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
              onRefresh={refreshAll}
              onOpenSettings={() => {
                setSettingsTab("api");
                setSection("settings");
              }}
            />
          )}
          {section === "files" && (
            <FileManagerPage
              drives={drives}
              selectedDriveId={selectedDriveId}
              onSelectDrive={setSelectedDriveId}
              treeVersion={treeVersion}
              transfers={transfers}
              onRefreshTransfers={refreshTransfers}
              onOpenTransfers={() => setSection("transfers")}
            />
          )}
          {section === "transfers" && (
            <TransfersPage
              transfers={transfers}
              drives={drives}
              onRefresh={refreshTransfers}
            />
          )}
          {section === "activity" && <ActivityPage activity={activity} />}
          {section === "settings" && (
            <SettingsPage
              settings={settings}
              apiStatus={apiStatus}
              initialTab={settingsTab}
              onTabChange={setSettingsTab}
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
