import { useEffect, useState } from "react";
import { api, formatBytes } from "../api";
import type { AppSettings, ThemePreference } from "../types";

interface SettingsPageProps {
  settings: AppSettings;
  cacheBytesUsed: number;
  onSave: (next: AppSettings) => Promise<void>;
  onRefresh: () => Promise<void>;
}

export function SettingsPage({
  settings,
  cacheBytesUsed,
  onSave,
  onRefresh,
}: SettingsPageProps) {
  const [form, setForm] = useState<AppSettings>(settings);
  const [savedMsg, setSavedMsg] = useState<string | null>(null);

  useEffect(() => {
    setForm(settings);
  }, [settings]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    await onSave(form);
    setSavedMsg("Settings saved");
    setTimeout(() => setSavedMsg(null), 2000);
  };

  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">Settings</h1>
        <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
          Configure appearance, cache limits, transfer concurrency, and mount defaults.
        </p>
      </div>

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
          <h2 className="text-sm font-semibold">Mounts & Transfers</h2>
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
                max={10}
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
                onChange={(e) => setForm({ ...form, launch_on_startup: e.target.checked })}
              />
              Launch ALLMOUNT on Windows startup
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
    </div>
  );
}
