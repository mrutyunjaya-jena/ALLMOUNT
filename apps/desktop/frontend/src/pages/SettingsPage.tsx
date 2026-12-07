import { useEffect, useState } from "react";
import { KeyRound, Lock, Pencil, ShieldCheck, Sliders, Trash2 } from "lucide-react";
import { api, formatBytes } from "../api";
import type { AppSettings, TelegramApiCredentialStatus, ThemePreference } from "../types";

interface SettingsPageProps {
  settings: AppSettings;
  apiStatus: TelegramApiCredentialStatus | null;
  initialTab?: "general" | "api";
  onTabChange?: (tab: "general" | "api") => void;
  cacheBytesUsed: number;
  onSave: (next: AppSettings) => Promise<void>;
  onRefresh: () => Promise<void>;
}

const UPCOMING_PROVIDER_APIS = [
  {
    id: "google_drive",
    name: "Google Drive API",
    fields: "OAuth Client ID · Client Secret",
  },
  {
    id: "onedrive",
    name: "Microsoft OneDrive API",
    fields: "Application (Client) ID · Tenant ID",
  },
  {
    id: "dropbox",
    name: "Dropbox App API",
    fields: "App Key · App Secret",
  },
  {
    id: "s3",
    name: "Amazon S3 / S3-Compatible API",
    fields: "Access Key ID · Secret Access Key · Endpoint",
  },
];

export function SettingsPage({
  settings,
  apiStatus,
  initialTab = "general",
  onTabChange,
  cacheBytesUsed,
  onSave,
  onRefresh,
}: SettingsPageProps) {
  const [tab, setTab] = useState<"general" | "api">(initialTab);
  const [form, setForm] = useState<AppSettings>(settings);
  const [savedMsg, setSavedMsg] = useState<string | null>(null);
  const [saveErr, setSaveErr] = useState<string | null>(null);

  const [editingTelegramApi, setEditingTelegramApi] = useState(false);
  const [apiIdInput, setApiIdInput] = useState("");
  const [apiHashInput, setApiHashInput] = useState("");
  const [apiMsg, setApiMsg] = useState<string | null>(null);
  const [apiErr, setApiErr] = useState<string | null>(null);
  const [apiBusy, setApiBusy] = useState(false);

  useEffect(() => {
    setForm(settings);
  }, [settings]);

  useEffect(() => {
    setTab(initialTab);
  }, [initialTab]);

  const selectTab = (next: "general" | "api") => {
    setTab(next);
    onTabChange?.(next);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaveErr(null);
    try {
      await onSave(form);
      setSavedMsg("Settings saved");
      setTimeout(() => setSavedMsg(null), 2000);
    } catch (err) {
      setSaveErr(String(err));
    }
  };

  const handleToggleAutostart = async (checked: boolean) => {
    const previous = form;
    const next = { ...form, launch_on_startup: checked };
    setForm(next);
    setSaveErr(null);
    try {
      await onSave(next);
      setSavedMsg(checked ? "Windows startup enabled" : "Windows startup disabled");
      setTimeout(() => setSavedMsg(null), 2000);
    } catch (err) {
      setForm(previous);
      setSaveErr(String(err));
    }
  };

  const handleToggleAutoDownload = async (enabled: boolean) => {
    const previous = form;
    const next = { ...form, auto_download: enabled };
    setForm(next);
    setSaveErr(null);
    try {
      await onSave(next);
      setSavedMsg(
        enabled
          ? "Auto-download enabled"
          : "Auto-download disabled (files download on demand only)",
      );
      setTimeout(() => setSavedMsg(null), 2500);
    } catch (err) {
      setForm(previous);
      setSaveErr(String(err));
    }
  };

  const handleSaveTelegramApi = async (e: React.FormEvent) => {
    e.preventDefault();
    setApiErr(null);
    setApiMsg(null);
    const parsed = Number.parseInt(apiIdInput.trim(), 10);
    if (!Number.isFinite(parsed) || parsed <= 0) {
      setApiErr("Telegram API ID must be a positive integer.");
      return;
    }
    if (!apiHashInput.trim()) {
      setApiErr("Telegram API Hash is required.");
      return;
    }
    try {
      setApiBusy(true);
      await api.saveTelegramApiCredentials(parsed, apiHashInput.trim());
      setApiIdInput("");
      setApiHashInput("");
      setEditingTelegramApi(false);
      setApiMsg("Saved and sealed with Windows DPAPI.");
      await onRefresh();
    } catch (err) {
      setApiErr(String(err));
    } finally {
      setApiBusy(false);
    }
  };

  const isTelegramConfigured = apiStatus?.configured ?? false;

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">Settings</h1>
          <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
            Configure appearance, mount defaults, local cache, and sealed provider API keys.
          </p>
        </div>

        <div className="flex items-center gap-1.5 rounded-lg border p-1" style={{ borderColor: "var(--border-subtle)" }}>
          <button
            type="button"
            onClick={() => selectTab("general")}
            className={`flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium ${
              tab === "general" ? "mono-btn-primary" : "mono-btn-secondary border-transparent"
            }`}
          >
            <Sliders className="h-3.5 w-3.5" />
            General
          </button>
          <button
            type="button"
            onClick={() => selectTab("api")}
            className={`flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium ${
              tab === "api" ? "mono-btn-primary" : "mono-btn-secondary border-transparent"
            }`}
          >
            <KeyRound className="h-3.5 w-3.5" />
            API Keys
          </button>
        </div>
      </div>

      {tab === "general" ? (
        <form onSubmit={handleSubmit} className="space-y-4">
          <div className="mono-card space-y-4 rounded-lg p-4">
            <h2 className="text-sm font-semibold">Appearance</h2>
            <div className="flex flex-wrap gap-2">
              {(["system", "dark", "light"] as ThemePreference[]).map((t) => (
                <button
                  key={t}
                  type="button"
                  onClick={() => setForm({ ...form, theme: t })}
                  className={`rounded-md px-3 py-1.5 text-xs font-medium capitalize ${
                    form.theme === t ? "mono-btn-primary" : "mono-btn-secondary"
                  }`}
                >
                  {t}
                </button>
              ))}
            </div>
          </div>

          <div className="mono-card space-y-4 rounded-lg p-4">
            <h2 className="text-sm font-semibold">Mounts &amp; Transfers</h2>
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <div>
                <label className="mb-1 block text-xs font-medium">Default Windows Drive Letter</label>
                <input
                  maxLength={1}
                  value={form.default_mount_drive_letter ?? ""}
                  onChange={(e) =>
                    setForm({
                      ...form,
                      default_mount_drive_letter: e.target.value
                        ? e.target.value.toUpperCase()
                        : null,
                    })
                  }
                  className="mono-input w-24 rounded-md px-3 py-1.5 font-mono text-sm uppercase"
                />
              </div>

              <div>
                <label className="mb-1 block text-xs font-medium">Max Concurrent Transfers</label>
                <input
                  type="number"
                  min={1}
                  max={20}
                  value={form.max_concurrent_transfers}
                  onChange={(e) =>
                    setForm({
                      ...form,
                      max_concurrent_transfers: Math.max(1, Number(e.target.value) || 1),
                    })
                  }
                  className="mono-input w-28 rounded-md px-3 py-1.5 font-mono text-sm"
                />
              </div>
            </div>

            <div className="flex flex-col gap-2 text-xs">
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={form.launch_on_startup}
                  onChange={(e) => void handleToggleAutostart(e.target.checked)}
                />
                Launch ALLMOUNT on Windows startup (starts in the tray)
              </label>
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={form.enable_notifications}
                  onChange={(e) => setForm({ ...form, enable_notifications: e.target.checked })}
                />
                Enable desktop notifications
              </label>
            </div>

            <div className="flex items-center justify-between pt-1">
              <span className="text-xs font-medium">Auto-Download</span>
              <button
                type="button"
                role="switch"
                aria-label="Auto-Download"
                aria-checked={form.auto_download}
                onClick={() => void handleToggleAutoDownload(!form.auto_download)}
                className="relative inline-flex h-5 w-9 shrink-0 cursor-pointer items-center rounded-full border transition-colors duration-150 focus:outline-none"
                style={{
                  backgroundColor: form.auto_download ? "var(--btn-primary-bg)" : "var(--bg-muted)",
                  borderColor: form.auto_download ? "var(--btn-primary-bg)" : "var(--border-subtle)",
                }}
              >
                <span
                  className={`inline-block h-3.5 w-3.5 transform rounded-full transition-transform duration-150 ${
                    form.auto_download ? "translate-x-4" : "translate-x-0.5"
                  }`}
                  style={{
                    backgroundColor: form.auto_download
                      ? "var(--btn-primary-fg)"
                      : "var(--text-primary)",
                  }}
                />
              </button>
            </div>
          </div>

          <div className="mono-card space-y-4 rounded-lg p-4">
            <div className="flex items-center justify-between">
              <h2 className="text-sm font-semibold">Local Cache</h2>
              <span className="font-mono text-xs" style={{ color: "var(--text-secondary)" }}>
                Used: {formatBytes(cacheBytesUsed)}
              </span>
            </div>
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <div>
                <label className="mb-1 block text-xs font-medium">Max Cache Size (MB)</label>
                <input
                  type="number"
                  min={64}
                  value={form.max_cache_size_mb}
                  onChange={(e) =>
                    setForm({ ...form, max_cache_size_mb: Math.max(64, Number(e.target.value) || 64) })
                  }
                  className="mono-input w-36 rounded-md px-3 py-1.5 font-mono text-sm"
                />
              </div>
              <div>
                <label className="mb-1 block text-xs font-medium">Directory Cache TTL (seconds)</label>
                <input
                  type="number"
                  min={5}
                  value={form.cache_ttl_seconds}
                  onChange={(e) =>
                    setForm({ ...form, cache_ttl_seconds: Math.max(5, Number(e.target.value) || 5) })
                  }
                  className="mono-input w-36 rounded-md px-3 py-1.5 font-mono text-sm"
                />
              </div>
            </div>

            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <div>
                <label className="mb-1 block text-xs font-medium">Log Level</label>
                <select
                  value={form.log_level}
                  onChange={(e) => setForm({ ...form, log_level: e.target.value })}
                  className="mono-input w-36 rounded-md px-3 py-1.5 font-mono text-xs"
                >
                  <option value="error">error</option>
                  <option value="warn">warn</option>
                  <option value="info">info</option>
                  <option value="debug">debug</option>
                </select>
              </div>
              <div className="flex items-end">
                <button
                  type="button"
                  onClick={async () => {
                    await api.clearCache();
                    await onRefresh();
                  }}
                  className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
                >
                  Clear Local Content Cache
                </button>
              </div>
            </div>
          </div>

          <div className="flex items-center justify-end gap-3">
            {saveErr && (
              <span className="text-xs" style={{ color: "var(--text-primary)" }}>
                {saveErr}
              </span>
            )}
            {savedMsg && (
              <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
                {savedMsg}
              </span>
            )}
            <button type="submit" className="mono-btn-primary rounded-md px-4 py-2 text-xs font-medium">
              Save Settings
            </button>
          </div>
        </form>
      ) : (
        <div className="space-y-4">
          <div className="mono-card flex items-start gap-3 rounded-lg p-4 text-xs" style={{ color: "var(--text-secondary)" }}>
            <ShieldCheck className="mt-0.5 h-4 w-4 shrink-0" style={{ color: "var(--text-primary)" }} />
            <div>
              <span className="font-semibold" style={{ color: "var(--text-primary)" }}>
                Encrypted Storage &amp; Redacted Display:
              </span>{" "}
              Once saved, API keys are sealed locally with Windows DPAPI and never sent back to the user interface. Saved values are blurred and masked by default—use <span className="font-medium">Modify</span> to replace them.
            </div>
          </div>

          <div className="mono-card space-y-4 rounded-lg p-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <h2 className="text-sm font-semibold">Telegram API (TDLib)</h2>
                <p className="mt-0.5 text-xs" style={{ color: "var(--text-secondary)" }}>
                  Required by Telegram servers for QR code and phone number authentication (<span className="font-mono">my.telegram.org</span>).
                </p>
              </div>
              <span
                className="rounded border px-2 py-0.5 font-mono text-[11px] uppercase"
                style={{
                  borderColor: isTelegramConfigured ? "var(--text-primary)" : "var(--border-subtle)",
                  backgroundColor: isTelegramConfigured ? "var(--text-primary)" : "transparent",
                  color: isTelegramConfigured ? "var(--bg-main)" : "var(--text-secondary)",
                }}
              >
                {isTelegramConfigured ? `Sealed (${apiStatus?.source})` : "Not Set"}
              </span>
            </div>

            {isTelegramConfigured && !editingTelegramApi ? (
              <div className="space-y-3">
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div className="rounded-md border px-3 py-2.5" style={{ borderColor: "var(--border-subtle)" }}>
                    <div className="mb-1 flex items-center justify-between text-[11px]" style={{ color: "var(--text-muted)" }}>
                      <span>API ID</span>
                      <span className="flex items-center gap-1 font-mono">
                        <Lock className="h-3 w-3" />
                        Sealed
                      </span>
                    </div>
                    <div className="select-none font-mono text-sm tracking-widest blur-[4px]" aria-label="Hidden Telegram API ID">
                      ••••••••
                    </div>
                  </div>

                  <div className="rounded-md border px-3 py-2.5" style={{ borderColor: "var(--border-subtle)" }}>
                    <div className="mb-1 flex items-center justify-between text-[11px]" style={{ color: "var(--text-muted)" }}>
                      <span>API Hash</span>
                      <span className="flex items-center gap-1 font-mono">
                        <Lock className="h-3 w-3" />
                        Redacted
                      </span>
                    </div>
                    <div className="select-none font-mono text-sm tracking-widest blur-[4px]" aria-label="Hidden Telegram API Hash">
                      ••••••••••••••••••••••••••••••••
                    </div>
                  </div>
                </div>

                {apiErr && (
                  <div className="rounded-md border px-3 py-2 text-xs font-medium" style={{ borderColor: "var(--text-primary)" }}>
                    {apiErr}
                  </div>
                )}
                {apiMsg && (
                  <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                    {apiMsg}
                  </div>
                )}

                <div className="flex items-center justify-end gap-2">
                  <button
                    type="button"
                    disabled={apiBusy}
                    onClick={async () => {
                      setApiErr(null);
                      setApiMsg(null);
                      try {
                        setApiBusy(true);
                        await api.clearTelegramApiCredentials();
                        setEditingTelegramApi(false);
                        setApiMsg("Cleared stored Telegram API credentials.");
                        await onRefresh();
                      } catch (err) {
                        setApiErr(String(err));
                      } finally {
                        setApiBusy(false);
                      }
                    }}
                    className="mono-btn-secondary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                    Remove
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setApiErr(null);
                      setApiMsg(null);
                      setApiIdInput("");
                      setApiHashInput("");
                      setEditingTelegramApi(true);
                    }}
                    className="mono-btn-primary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
                  >
                    <Pencil className="h-3.5 w-3.5" />
                    Modify
                  </button>
                </div>
              </div>
            ) : (
              <form onSubmit={handleSaveTelegramApi} className="space-y-3">
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div>
                    <label className="mb-1 block text-xs font-medium">API ID</label>
                    <input
                      required
                      type="password"
                      autoComplete="off"
                      value={apiIdInput}
                      onChange={(e) => setApiIdInput(e.target.value)}
                      placeholder="12345678"
                      className="mono-input w-full rounded-md px-3 py-1.5 font-mono text-sm"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-xs font-medium">API Hash</label>
                    <input
                      required
                      type="password"
                      autoComplete="off"
                      value={apiHashInput}
                      onChange={(e) => setApiHashInput(e.target.value)}
                      placeholder="32-character hex hash"
                      className="mono-input w-full rounded-md px-3 py-1.5 font-mono text-sm"
                    />
                  </div>
                </div>

                {apiErr && (
                  <div className="rounded-md border px-3 py-2 text-xs font-medium" style={{ borderColor: "var(--text-primary)" }}>
                    {apiErr}
                  </div>
                )}
                {apiMsg && (
                  <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                    {apiMsg}
                  </div>
                )}

                <div className="flex items-center justify-end gap-2">
                  {isTelegramConfigured && (
                    <button
                      type="button"
                      disabled={apiBusy}
                      onClick={() => {
                        setApiErr(null);
                        setApiIdInput("");
                        setApiHashInput("");
                        setEditingTelegramApi(false);
                      }}
                      className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
                    >
                      Cancel
                    </button>
                  )}
                  <button
                    type="submit"
                    disabled={apiBusy}
                    className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
                  >
                    {apiBusy ? "Saving..." : isTelegramConfigured ? "Save Changes" : "Save"}
                  </button>
                </div>
              </form>
            )}
          </div>

          <div className="space-y-2.5">
            <div className="text-xs font-semibold uppercase tracking-wider" style={{ color: "var(--text-muted)" }}>
              Upcoming Provider APIs
            </div>
            <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              {UPCOMING_PROVIDER_APIS.map((item) => (
                <div key={item.id} className="mono-card flex items-center justify-between gap-3 rounded-lg p-3.5 opacity-70">
                  <div>
                    <div className="text-sm font-medium">{item.name}</div>
                    <div className="text-[11px]" style={{ color: "var(--text-secondary)" }}>
                      {item.fields}
                    </div>
                  </div>
                  <span
                    className="shrink-0 rounded border px-2 py-0.5 font-mono text-[10px] uppercase"
                    style={{ borderColor: "var(--border-subtle)", color: "var(--text-muted)" }}
                  >
                    Soon
                  </span>
                </div>
              ))}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
