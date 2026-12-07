import { useEffect, useState } from "react";
import {
  Cloud,
  Database,
  Globe,
  HardDrive,
  Lock,
  LogOut,
  Plus,
  QrCode,
  RefreshCw,
  Send,
  Smartphone,
  Trash2,
  Users,
} from "lucide-react";
import { api, formatTime } from "../api";
import { Modal } from "../components/Modal";
import type { AccountAuthMethod, AccountRecord } from "../types";

interface AccountsPageProps {
  accounts: AccountRecord[];
  onRefresh: () => Promise<void>;
  onOpenSettings: () => void;
}

interface ProviderCatalogItem {
  id: string;
  name: string;
  subtitle: string;
  available: boolean;
  icon: React.ComponentType<{ className?: string }>;
}

const PROVIDER_CATALOG: ProviderCatalogItem[] = [
  {
    id: "telegram",
    name: "Telegram",
    subtitle: "QR Code & Phone OTP · Private channel storage",
    available: true,
    icon: Send,
  },
  {
    id: "google_drive",
    name: "Google Drive",
    subtitle: "OAuth 2.0 · Upcoming provider",
    available: false,
    icon: Cloud,
  },
  {
    id: "onedrive",
    name: "OneDrive",
    subtitle: "Microsoft Graph · Upcoming provider",
    available: false,
    icon: HardDrive,
  },
  {
    id: "dropbox",
    name: "Dropbox",
    subtitle: "OAuth 2.0 · Upcoming provider",
    available: false,
    icon: Database,
  },
  {
    id: "s3",
    name: "Amazon S3 / S3-Compatible",
    subtitle: "Access Key & Bucket · Upcoming provider",
    available: false,
    icon: Database,
  },
  {
    id: "webdav",
    name: "WebDAV / Nextcloud",
    subtitle: "HTTPS Endpoint · Upcoming provider",
    available: false,
    icon: Globe,
  },
  {
    id: "mega",
    name: "MEGA",
    subtitle: "End-to-End Encrypted · Upcoming provider",
    available: false,
    icon: Lock,
  },
];

export function AccountsPage({ accounts, onRefresh, onOpenSettings }: AccountsPageProps) {
  const [showAddModal, setShowAddModal] = useState(false);
  const [selectedProvider, setSelectedProvider] = useState<string | null>("telegram");
  const [authMethod, setAuthMethod] = useState<AccountAuthMethod>("qr_code");
  const [displayName, setDisplayName] = useState("");
  const [phoneInput, setPhoneInput] = useState("");
  const [activeAuthAccountId, setActiveAuthAccountId] = useState<string | null>(null);
  const [otpInput, setOtpInput] = useState("");
  const [passwordInput, setPasswordInput] = useState("");

  const [removeTarget, setRemoveTarget] = useState<AccountRecord | null>(null);
  const [logoutTarget, setLogoutTarget] = useState<AccountRecord | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const activeAuthAccount = accounts.find((a) => a.id === activeAuthAccountId) ?? null;
  const activeAuthState = activeAuthAccount?.status.state;

  // Poll account snapshots while an auth flow modal is open as a safety net alongside push events.
  useEffect(() => {
    if (!showAddModal || !activeAuthAccountId) return;
    if (
      activeAuthState !== "connecting" &&
      activeAuthState !== "waiting_phone_approval" &&
      activeAuthState !== "waiting_qr_scan" &&
      activeAuthState !== "waiting_code" &&
      activeAuthState !== "waiting_password"
    ) {
      return;
    }
    const timer = window.setInterval(() => {
      void onRefresh();
    }, 1200);
    return () => window.clearInterval(timer);
  }, [showAddModal, activeAuthAccountId, activeAuthState, onRefresh]);

  const openProviderConnect = (providerId: string | null) => {
    setSelectedProvider(providerId);
    setActiveAuthAccountId(null);
    setDisplayName("");
    setPhoneInput("");
    setOtpInput("");
    setPasswordInput("");
    setError(null);
    setShowAddModal(true);
  };

  const handleStartAdd = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    try {
      setBusy(true);
      const acc = await api.addTelegramAccount(
        displayName.trim() || null,
        authMethod,
        authMethod === "phone_number" ? phoneInput.trim() : null,
      );
      setActiveAuthAccountId(acc.id);
      setOtpInput("");
      setPasswordInput("");
      await onRefresh();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleSubmitOtp = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!activeAuthAccount) return;
    setError(null);
    try {
      setBusy(true);
      await api.submitAuthCode(activeAuthAccount.id, otpInput);
      setOtpInput("");
      await onRefresh();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleSubmitPassword = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!activeAuthAccount) return;
    setError(null);
    try {
      setBusy(true);
      await api.submitAuthPassword(activeAuthAccount.id, passwordInput);
      setPasswordInput("");
      await onRefresh();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const statusBadge = (acc: AccountRecord) => {
    const s = acc.status.state;
    const isConnected = s === "connected";
    return (
      <span
        className="rounded border px-2 py-0.5 font-mono text-[11px] uppercase"
        style={{
          borderColor: isConnected ? "var(--text-primary)" : "var(--border-subtle)",
          backgroundColor: isConnected ? "var(--text-primary)" : "transparent",
          color: isConnected ? "var(--bg-main)" : "var(--text-secondary)",
        }}
      >
        {s.replace(/_/g, " ")}
      </span>
    );
  };

  const isMissingAppCredsError =
    error !== null && error.toLowerCase().includes("missing telegram api credentials");

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">Accounts &amp; Providers</h1>
          <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
            Connect accounts across storage providers to mount independent virtual drives.
          </p>
        </div>
        <button
          onClick={() => openProviderConnect(null)}
          className="mono-btn-primary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
        >
          <Plus className="h-3.5 w-3.5" />
          Add Account
        </button>
      </div>

      {error && !showAddModal && (
        <div className="mono-card rounded-md border px-3 py-2 text-xs" style={{ borderColor: "var(--text-primary)" }}>
          {error}
        </div>
      )}

      <div className="space-y-2.5">
        <div className="text-xs font-semibold uppercase tracking-wider" style={{ color: "var(--text-muted)" }}>
          Storage Providers
        </div>
        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2 lg:grid-cols-3">
          {PROVIDER_CATALOG.map((p) => {
            const Icon = p.icon;
            const connectedCount =
              p.id === "telegram"
                ? accounts.filter((a) => a.provider === "telegram" && a.status.state === "connected").length
                : 0;
            return (
              <div
                key={p.id}
                className="mono-card flex items-center justify-between gap-3 rounded-lg p-3.5"
                style={{ opacity: p.available ? 1 : 0.7 }}
              >
                <div className="flex items-center gap-3">
                  <div
                    className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md border"
                    style={{ borderColor: "var(--border-subtle)" }}
                  >
                    <Icon className="h-4 w-4" />
                  </div>
                  <div>
                    <div className="flex items-center gap-2 text-sm font-semibold">
                      {p.name}
                      {p.available && connectedCount > 0 && (
                        <span className="font-mono text-[11px]" style={{ color: "var(--text-secondary)" }}>
                          ({connectedCount})
                        </span>
                      )}
                    </div>
                    <div className="text-[11px]" style={{ color: "var(--text-secondary)" }}>
                      {p.subtitle}
                    </div>
                  </div>
                </div>
                {p.available ? (
                  <button
                    onClick={() => openProviderConnect(p.id)}
                    className="mono-btn-primary shrink-0 rounded-md px-2.5 py-1 text-xs font-medium"
                  >
                    Connect
                  </button>
                ) : (
                  <span
                    className="shrink-0 rounded border px-2 py-0.5 font-mono text-[10px] uppercase"
                    style={{ borderColor: "var(--border-subtle)", color: "var(--text-muted)" }}
                  >
                    Soon
                  </span>
                )}
              </div>
            );
          })}
        </div>
      </div>

      <div className="space-y-2.5">
        <div className="text-xs font-semibold uppercase tracking-wider" style={{ color: "var(--text-muted)" }}>
          Connected Accounts ({accounts.length})
        </div>
        {accounts.length === 0 ? (
          <div className="mono-card flex flex-col items-center justify-center rounded-lg py-12 text-center">
            <Users className="mb-3 h-8 w-8" style={{ color: "var(--text-muted)" }} />
            <div className="text-sm font-medium">No cloud accounts connected yet</div>
            <p className="mt-1 max-w-md text-xs" style={{ color: "var(--text-secondary)" }}>
              Connect a Telegram account via QR code or phone number to start creating mounted drives. More storage providers will be added in upcoming releases.
            </p>
            <button
              onClick={() => openProviderConnect("telegram")}
              className="mono-btn-primary mt-4 flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
            >
              <Send className="h-3.5 w-3.5" />
              Login with Telegram
            </button>
          </div>
        ) : (
          <div className="grid grid-cols-1 gap-3">
            {accounts.map((acc) => (
              <div key={acc.id} className="mono-card rounded-lg p-4">
                <div className="flex flex-wrap items-start justify-between gap-4">
                  <div className="space-y-1">
                    <div className="flex items-center gap-2.5">
                      <span
                        className="rounded border px-1.5 py-0.5 font-mono text-[10px] uppercase"
                        style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
                      >
                        {acc.provider}
                      </span>
                      <span className="text-base font-semibold tracking-tight">{acc.display_name}</span>
                      {statusBadge(acc)}
                    </div>
                    <div className="font-mono text-xs" style={{ color: "var(--text-secondary)" }}>
                      {acc.username ? `@${acc.username}` : "no username"} ·{" "}
                      {acc.phone_masked ?? "QR/hidden phone"} · ID:{" "}
                      {acc.telegram_user_id ?? "pending"}
                    </div>
                    <div className="text-xs" style={{ color: "var(--text-muted)" }}>
                      Session: <span className="font-mono">{acc.session_dir}</span> · Last connected{" "}
                      {formatTime(acc.last_connected_at)}
                    </div>
                    {acc.status.state === "failed" && (
                      <div className="text-xs font-medium" style={{ color: "var(--text-primary)" }}>
                        Error: {acc.status.reason}
                      </div>
                    )}
                  </div>

                  <div className="flex items-center gap-2">
                    {(acc.status.state === "connecting" ||
                      acc.status.state === "waiting_qr_scan" ||
                      acc.status.state === "waiting_phone_approval" ||
                      acc.status.state === "waiting_code" ||
                      acc.status.state === "waiting_password") && (
                      <button
                        onClick={() => {
                          setError(null);
                          setSelectedProvider(acc.provider);
                          setActiveAuthAccountId(acc.id);
                          setShowAddModal(true);
                        }}
                        className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
                      >
                        Continue Login
                      </button>
                    )}

                    {acc.status.state === "connected" ? (
                      <button
                        disabled={busy}
                        onClick={async () => {
                          setError(null);
                          try {
                            setBusy(true);
                            await api.disconnectAccount(acc.id);
                            await onRefresh();
                          } catch (err) {
                            setError(String(err));
                          } finally {
                            setBusy(false);
                          }
                        }}
                        className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
                      >
                        Disconnect
                      </button>
                    ) : (
                      <button
                        disabled={busy}
                        onClick={async () => {
                          setError(null);
                          try {
                            setBusy(true);
                            const updated = await api.reconnectAccount(acc.id);
                            if (!acc.telegram_user_id) {
                              setSelectedProvider(updated.provider);
                              setActiveAuthAccountId(updated.id);
                              setShowAddModal(true);
                            }
                            await onRefresh();
                          } catch (err) {
                            setError(String(err));
                          } finally {
                            setBusy(false);
                          }
                        }}
                        className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
                      >
                        {acc.telegram_user_id ? "Reconnect" : "Retry Login"}
                      </button>
                    )}

                    {(acc.telegram_user_id !== null || acc.status.state === "connected") && (
                      <button
                        disabled={busy}
                        onClick={() => setLogoutTarget(acc)}
                        className="mono-btn-secondary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
                      >
                        <LogOut className="h-3.5 w-3.5" />
                        Logout
                      </button>
                    )}

                    <button
                      disabled={busy}
                      onClick={() => setRemoveTarget(acc)}
                      title="Remove account"
                      className="mono-btn-secondary rounded-md p-1.5"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              </div>
            ))}
          </div>
        )}
      </div>

      <Modal
        open={showAddModal}
        title={selectedProvider === "telegram" ? "Login to Telegram" : "Select Storage Provider"}
        onClose={() => {
          if (
            activeAuthAccount &&
            !activeAuthAccount.telegram_user_id &&
            activeAuthAccount.status.state !== "connected"
          ) {
            void api.removeAccount(activeAuthAccount.id, true).then(onRefresh).catch(() => {});
          }
          setActiveAuthAccountId(null);
          setError(null);
          setShowAddModal(false);
        }}
      >
        {!selectedProvider ? (
          <div className="space-y-2.5">
            {PROVIDER_CATALOG.map((p) => {
              const Icon = p.icon;
              return (
                <button
                  key={p.id}
                  type="button"
                  disabled={!p.available}
                  onClick={() => setSelectedProvider(p.id)}
                  className="mono-card flex w-full items-center justify-between rounded-md p-3 text-left transition-colors"
                  style={{ opacity: p.available ? 1 : 0.55 }}
                >
                  <span className="flex items-center gap-3">
                    <Icon className="h-4 w-4" />
                    <span>
                      <span className="block text-sm font-medium">{p.name}</span>
                      <span className="block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {p.subtitle}
                      </span>
                    </span>
                  </span>
                  <span className="font-mono text-xs">
                    {p.available ? "Select →" : "Soon"}
                  </span>
                </button>
              );
            })}
          </div>
        ) : !activeAuthAccount ? (
          <form onSubmit={handleStartAdd} className="space-y-4">
            <div className="grid grid-cols-2 gap-2">
              <button
                type="button"
                onClick={() => setAuthMethod("qr_code")}
                className={`flex items-center justify-center gap-2 rounded-md border px-3 py-2.5 text-xs font-medium ${
                  authMethod === "qr_code" ? "mono-btn-primary" : "mono-btn-secondary"
                }`}
              >
                <QrCode className="h-4 w-4" />
                QR Code Login
              </button>
              <button
                type="button"
                onClick={() => setAuthMethod("phone_number")}
                className={`flex items-center justify-center gap-2 rounded-md border px-3 py-2.5 text-xs font-medium ${
                  authMethod === "phone_number" ? "mono-btn-primary" : "mono-btn-secondary"
                }`}
              >
                <Smartphone className="h-4 w-4" />
                Phone Number
              </button>
            </div>

            <div>
              <label className="mb-1 block text-xs font-medium">Account Label (optional)</label>
              <input
                value={displayName}
                onChange={(e) => setDisplayName(e.target.value)}
                placeholder="Personal Cloud / Work Backup"
                className="mono-input w-full rounded-md px-3 py-2 text-sm"
              />
            </div>

            {authMethod === "phone_number" && (
              <div>
                <label className="mb-1 block text-xs font-medium">Phone Number (international format)</label>
                <input
                  required
                  value={phoneInput}
                  onChange={(e) => setPhoneInput(e.target.value)}
                  placeholder="+15551234567"
                  className="mono-input w-full rounded-md px-3 py-2 font-mono text-sm"
                />
              </div>
            )}

            {error && (
              <div className="space-y-2 rounded-md border px-3 py-2 text-xs font-medium" style={{ borderColor: "var(--text-primary)" }}>
                <div>{error}</div>
                {isMissingAppCredsError && (
                  <button
                    type="button"
                    onClick={() => {
                      setShowAddModal(false);
                      onOpenSettings();
                    }}
                    className="mono-btn-secondary rounded px-2.5 py-1 text-[11px]"
                  >
                    Open Settings → API Keys
                  </button>
                )}
              </div>
            )}

            <div className="flex items-center justify-between pt-2">
              <button
                type="button"
                onClick={() => {
                  setError(null);
                  setSelectedProvider(null);
                }}
                className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
              >
                ← Providers
              </button>
              <div className="flex gap-2">
                <button
                  type="button"
                  onClick={() => {
                    setError(null);
                    setShowAddModal(false);
                  }}
                  className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
                >
                  Cancel
                </button>
                <button
                  type="submit"
                  disabled={busy}
                  className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
                >
                  {busy
                    ? "Starting..."
                    : authMethod === "qr_code"
                      ? "Generate QR Code"
                      : "Send Verification Code"}
                </button>
              </div>
            </div>
          </form>
        ) : (
          <div className="space-y-4">
            {activeAuthAccount.status.state === "connecting" && (
              <div className="space-y-3 py-6 text-center">
                <div className="text-sm" style={{ color: "var(--text-secondary)" }}>
                  Connecting to Telegram servers...
                </div>
                <div className="text-xs" style={{ color: "var(--text-muted)" }}>
                  Initializing isolated TDLib session.
                </div>
                <button
                  type="button"
                  onClick={async () => {
                    try {
                      await api.disconnectAccount(activeAuthAccount.id);
                    } catch {
                      // ignore
                    }
                    setActiveAuthAccountId(null);
                    setError(null);
                    await onRefresh();
                  }}
                  className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
                >
                  Cancel &amp; Switch Method
                </button>
              </div>
            )}

            {activeAuthAccount.status.state === "waiting_qr_scan" && (
              <div className="flex flex-col items-center space-y-3 text-center">
                <div
                  className="rounded-lg border bg-white p-3 [&>svg]:h-56 [&>svg]:w-56"
                  style={{ borderColor: "var(--border-subtle)" }}
                  dangerouslySetInnerHTML={{ __html: activeAuthAccount.status.qr_svg }}
                />
                <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                  Open Telegram on your phone → <span className="font-medium">Settings → Devices → Link Desktop Device</span> and scan this code.
                </div>
                <button
                  type="button"
                  disabled={busy}
                  onClick={async () => {
                    setError(null);
                    try {
                      setBusy(true);
                      await api.refreshQrCode(activeAuthAccount.id);
                      await onRefresh();
                    } catch (err) {
                      setError(String(err));
                    } finally {
                      setBusy(false);
                    }
                  }}
                  className="mono-btn-secondary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
                >
                  <RefreshCw className="h-3.5 w-3.5" />
                  {busy ? "Refreshing..." : "Refresh QR Code"}
                </button>
              </div>
            )}

            {activeAuthAccount.status.state === "waiting_phone_approval" && (
              <div className="space-y-3 py-6 text-center">
                <div className="text-sm" style={{ color: "var(--text-secondary)" }}>
                  Requesting Telegram verification code...
                </div>
                <button
                  type="button"
                  onClick={() => {
                    setActiveAuthAccountId(null);
                    setError(null);
                  }}
                  className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
                >
                  Back
                </button>
              </div>
            )}

            {activeAuthAccount.status.state === "waiting_code" && (
              <form onSubmit={handleSubmitOtp} className="space-y-3">
                <p className="text-xs" style={{ color: "var(--text-secondary)" }}>
                  Verification code sent via{" "}
                  <span className="font-medium">{activeAuthAccount.status.code_type}</span> to{" "}
                  <span className="font-mono">{activeAuthAccount.status.phone_hint}</span>.
                </p>
                <input
                  required
                  value={otpInput}
                  onChange={(e) => setOtpInput(e.target.value)}
                  placeholder="Enter OTP code"
                  className="mono-input w-full rounded-md px-3 py-2 font-mono text-sm"
                />
                <div className="flex justify-end">
                  <button type="submit" disabled={busy} className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium">
                    Verify Code
                  </button>
                </div>
              </form>
            )}

            {activeAuthAccount.status.state === "waiting_password" && (
              <form onSubmit={handleSubmitPassword} className="space-y-3">
                <p className="text-xs" style={{ color: "var(--text-secondary)" }}>
                  Two-step verification enabled.
                  {activeAuthAccount.status.hint
                    ? ` Hint: ${activeAuthAccount.status.hint}`
                    : ""}
                </p>
                <input
                  required
                  type="password"
                  value={passwordInput}
                  onChange={(e) => setPasswordInput(e.target.value)}
                  placeholder="Two-step verification password"
                  className="mono-input w-full rounded-md px-3 py-2 text-sm"
                />
                <div className="flex justify-end">
                  <button type="submit" disabled={busy} className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium">
                    Submit Password
                  </button>
                </div>
              </form>
            )}

            {activeAuthAccount.status.state === "connected" && (
              <div className="space-y-3 py-4 text-center">
                <div className="text-sm font-semibold">
                  Connected as {activeAuthAccount.display_name}
                </div>
                <button
                  onClick={() => setShowAddModal(false)}
                  className="mono-btn-primary rounded-md px-4 py-1.5 text-xs font-medium"
                >
                  Done
                </button>
              </div>
            )}

            {activeAuthAccount.status.state === "failed" && (
              <div className="space-y-3 py-3 text-center">
                <div className="text-xs">{activeAuthAccount.status.reason}</div>
                <button
                  onClick={() => {
                    if (!activeAuthAccount.telegram_user_id) {
                      void api
                        .removeAccount(activeAuthAccount.id, true)
                        .then(onRefresh)
                        .catch(() => {});
                    }
                    setError(null);
                    setActiveAuthAccountId(null);
                  }}
                  className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
                >
                  Try Again
                </button>
              </div>
            )}

            {error && (
              <div className="rounded-md border px-3 py-2 text-xs font-medium" style={{ borderColor: "var(--text-primary)" }}>
                {error}
              </div>
            )}
          </div>
        )}
      </Modal>

      <Modal
        open={logoutTarget !== null}
        title="Logout Account"
        onClose={() => setLogoutTarget(null)}
      >
        <div className="space-y-4">
          <p className="text-sm" style={{ color: "var(--text-secondary)" }}>
            Log out of{" "}
            <span className="font-semibold" style={{ color: "var(--text-primary)" }}>
              {logoutTarget?.display_name}
            </span>
            ?
          </p>
          <p className="text-xs" style={{ color: "var(--text-muted)" }}>
            Logging out unmounts all active drives for this account, ends this Telegram login session, and clears its local session data. Your remote Telegram channels and files remain untouched.
          </p>
          <div className="flex justify-end gap-2">
            <button
              onClick={() => setLogoutTarget(null)}
              className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Cancel
            </button>
            <button
              disabled={busy}
              onClick={async () => {
                if (!logoutTarget) return;
                setError(null);
                try {
                  setBusy(true);
                  await api.logoutAccount(logoutTarget.id);
                  setLogoutTarget(null);
                  await onRefresh();
                } catch (err) {
                  setError(String(err));
                  setLogoutTarget(null);
                } finally {
                  setBusy(false);
                }
              }}
              className="mono-btn-primary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
            >
              <LogOut className="h-3.5 w-3.5" />
              {busy ? "Logging out..." : "Logout"}
            </button>
          </div>
        </div>
      </Modal>

      <Modal
        open={removeTarget !== null}
        title="Remove Account"
        onClose={() => setRemoveTarget(null)}
      >
        <div className="space-y-4">
          <p className="text-sm" style={{ color: "var(--text-secondary)" }}>
            Remove <span className="font-semibold" style={{ color: "var(--text-primary)" }}>{removeTarget?.display_name}</span> from ALLMOUNT?
          </p>
          <p className="text-xs" style={{ color: "var(--text-muted)" }}>
            Removing an account removes its local ALLMOUNT registration and session directory. Remote storage containers and files are never automatically deleted.
          </p>
          <div className="flex justify-end gap-2">
            <button
              onClick={() => setRemoveTarget(null)}
              className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Cancel
            </button>
            <button
              disabled={busy}
              onClick={async () => {
                if (!removeTarget) return;
                setError(null);
                try {
                  setBusy(true);
                  await api.removeAccount(removeTarget.id, true);
                  setRemoveTarget(null);
                  await onRefresh();
                } catch (err) {
                  setError(String(err));
                  setRemoveTarget(null);
                } finally {
                  setBusy(false);
                }
              }}
              className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              {busy ? "Removing..." : "Remove Account"}
            </button>
          </div>
        </div>
      </Modal>
    </div>
  );
}
