import { useState } from "react";
import { KeyRound, Plus, QrCode, RefreshCw, Smartphone, Trash2, Users } from "lucide-react";
import { api, formatTime } from "../api";
import { Modal } from "../components/Modal";
import type { AccountAuthMethod, AccountRecord, TelegramApiCredentialStatus } from "../types";

interface AccountsPageProps {
  accounts: AccountRecord[];
  apiStatus: TelegramApiCredentialStatus | null;
  onRefresh: () => Promise<void>;
}

export function AccountsPage({ accounts, apiStatus, onRefresh }: AccountsPageProps) {
  const [showApiModal, setShowApiModal] = useState(false);
  const [apiIdInput, setApiIdInput] = useState("");
  const [apiHashInput, setApiHashInput] = useState("");

  const [showAddModal, setShowAddModal] = useState(false);
  const [authMethod, setAuthMethod] = useState<AccountAuthMethod>("qr_code");
  const [displayName, setDisplayName] = useState("");
  const [phoneInput, setPhoneInput] = useState("");
  const [activeAuthAccountId, setActiveAuthAccountId] = useState<string | null>(null);
  const [otpInput, setOtpInput] = useState("");
  const [passwordInput, setPasswordInput] = useState("");

  const [removeTarget, setRemoveTarget] = useState<AccountRecord | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const activeAuthAccount = accounts.find((a) => a.id === activeAuthAccountId) ?? null;

  const handleSaveApi = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    const parsed = Number.parseInt(apiIdInput.trim(), 10);
    if (!Number.isFinite(parsed) || parsed <= 0) {
      setError("Telegram API ID must be a positive integer.");
      return;
    }
    try {
      setBusy(true);
      await api.saveTelegramApiCredentials(parsed, apiHashInput.trim());
      setApiIdInput("");
      setApiHashInput("");
      setShowApiModal(false);
      await onRefresh();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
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

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">Accounts</h1>
          <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
            Connect multiple independent Telegram accounts via QR code or phone verification.
          </p>
        </div>
        <div className="flex items-center gap-2">
          <button
            onClick={() => setShowApiModal(true)}
            className="mono-btn-secondary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
          >
            <KeyRound className="h-3.5 w-3.5" />
            {apiStatus?.configured ? "API Keys Configured" : "Configure Telegram API"}
          </button>
          <button
            onClick={() => {
              setActiveAuthAccountId(null);
              setDisplayName("");
              setPhoneInput("");
              setError(null);
              setShowAddModal(true);
            }}
            className="mono-btn-primary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
          >
            <Plus className="h-3.5 w-3.5" />
            Add Telegram Account
          </button>
        </div>
      </div>

      {!apiStatus?.configured && (
        <div className="mono-card flex items-center justify-between gap-4 rounded-lg p-4">
          <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
            <span className="font-semibold" style={{ color: "var(--text-primary)" }}>
              Telegram API credentials required:
            </span>{" "}
            Provide your <span className="font-mono">api_id</span> and{" "}
            <span className="font-mono">api_hash</span> from my.telegram.org. Stored locally encrypted with Windows DPAPI.
          </div>
          <button
            onClick={() => setShowApiModal(true)}
            className="mono-btn-primary shrink-0 rounded-md px-3 py-1.5 text-xs font-medium"
          >
            Set Credentials
          </button>
        </div>
      )}

      {error && (
        <div className="mono-card rounded-md border px-3 py-2 text-xs" style={{ borderColor: "var(--text-primary)" }}>
          {error}
        </div>
      )}

      {accounts.length === 0 ? (
        <div className="mono-card flex flex-col items-center justify-center rounded-lg py-14 text-center">
          <Users className="mb-3 h-8 w-8" style={{ color: "var(--text-muted)" }} />
          <div className="text-sm font-medium">No Telegram accounts connected</div>
          <p className="mt-1 max-w-md text-xs" style={{ color: "var(--text-secondary)" }}>
            Each account maintains its own isolated TDLib session and local database directory.
          </p>
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-3">
          {accounts.map((acc) => (
            <div key={acc.id} className="mono-card rounded-lg p-4">
              <div className="flex flex-wrap items-start justify-between gap-4">
                <div className="space-y-1">
                  <div className="flex items-center gap-2.5">
                    <span className="text-base font-semibold tracking-tight">{acc.display_name}</span>
                    {statusBadge(acc)}
                  </div>
                  <div className="font-mono text-xs" style={{ color: "var(--text-secondary)" }}>
                    {acc.username ? `@${acc.username}` : "no username"} ·{" "}
                    {acc.phone_masked ?? "QR/hidden phone"} · TG ID:{" "}
                    {acc.telegram_user_id ?? "pending"}
                  </div>
                  <div className="text-xs" style={{ color: "var(--text-muted)" }}>
                    Session: <span className="font-mono">{acc.session_dir}</span> · Last connected{" "}
                    {formatTime(acc.last_connected_at)}
                  </div>
                </div>

                <div className="flex items-center gap-2">
                  {(acc.status.state === "waiting_qr_scan" ||
                    acc.status.state === "waiting_code" ||
                    acc.status.state === "waiting_password") && (
                    <button
                      onClick={() => {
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
                      onClick={async () => {
                        await api.disconnectAccount(acc.id);
                        await onRefresh();
                      }}
                      className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
                    >
                      Disconnect
                    </button>
                  ) : (
                    <button
                      onClick={async () => {
                        await api.reconnectAccount(acc.id);
                        await onRefresh();
                      }}
                      className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
                    >
                      Reconnect
                    </button>
                  )}

                  <button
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

      <Modal
        open={showApiModal}
        title="Telegram API Credentials (DPAPI Sealed)"
        onClose={() => setShowApiModal(false)}
      >
        <form onSubmit={handleSaveApi} className="space-y-4">
          <p className="text-xs" style={{ color: "var(--text-secondary)" }}>
            Enter your Telegram app credentials from{" "}
            <span className="font-mono">my.telegram.org</span>. Credentials are sealed with Windows DPAPI and never sent to the UI after saving.
          </p>
          <div>
            <label className="mb-1 block text-xs font-medium">API ID</label>
            <input
              required
              value={apiIdInput}
              onChange={(e) => setApiIdInput(e.target.value)}
              placeholder="12345678"
              className="mono-input w-full rounded-md px-3 py-2 font-mono text-sm"
            />
          </div>
          <div>
            <label className="mb-1 block text-xs font-medium">API Hash</label>
            <input
              required
              type="password"
              value={apiHashInput}
              onChange={(e) => setApiHashInput(e.target.value)}
              placeholder="32-character hex hash"
              className="mono-input w-full rounded-md px-3 py-2 font-mono text-sm"
            />
          </div>
          <div className="flex justify-between pt-2">
            {apiStatus?.configured ? (
              <button
                type="button"
                onClick={async () => {
                  await api.clearTelegramApiCredentials();
                  await onRefresh();
                  setShowApiModal(false);
                }}
                className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
              >
                Clear Stored Keys
              </button>
            ) : (
              <div />
            )}
            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => setShowApiModal(false)}
                className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
              >
                Cancel
              </button>
              <button
                type="submit"
                disabled={busy}
                className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
              >
                Save Credentials
              </button>
            </div>
          </div>
        </form>
      </Modal>

      <Modal
        open={showAddModal}
        title="Connect Telegram Account"
        onClose={() => setShowAddModal(false)}
      >
        {!activeAuthAccount ? (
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

            {error && <p className="text-xs font-medium">{error}</p>}

            <div className="flex justify-end gap-2 pt-2">
              <button
                type="button"
                onClick={() => setShowAddModal(false)}
                className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
              >
                Cancel
              </button>
              <button
                type="submit"
                disabled={busy}
                className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
              >
                {busy ? "Starting..." : "Start Authentication"}
              </button>
            </div>
          </form>
        ) : (
          <div className="space-y-4">
            {activeAuthAccount.status.state === "connecting" && (
              <div className="py-6 text-center text-sm" style={{ color: "var(--text-secondary)" }}>
                Initializing isolated TDLib session...
              </div>
            )}

            {activeAuthAccount.status.state === "waiting_qr_scan" && (
              <div className="flex flex-col items-center space-y-3 text-center">
                <div
                  className="rounded-lg border bg-white p-3"
                  style={{ borderColor: "var(--border-subtle)" }}
                  dangerouslySetInnerHTML={{ __html: activeAuthAccount.status.qr_svg }}
                />
                <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                  Open Telegram on your phone → <span className="font-medium">Settings → Devices → Link Desktop Device</span> and scan this code.
                </div>
                <button
                  onClick={() => api.refreshQrCode(activeAuthAccount.id)}
                  className="mono-btn-secondary flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium"
                >
                  <RefreshCw className="h-3.5 w-3.5" />
                  Refresh QR Code
                </button>
              </div>
            )}

            {activeAuthAccount.status.state === "waiting_phone_approval" && (
              <div className="py-6 text-center text-sm" style={{ color: "var(--text-secondary)" }}>
                Requesting Telegram verification code...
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
                  onClick={() => setActiveAuthAccountId(null)}
                  className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
                >
                  Try Again
                </button>
              </div>
            )}
          </div>
        )}
      </Modal>

      <Modal
        open={removeTarget !== null}
        title="Remove Telegram Account"
        onClose={() => setRemoveTarget(null)}
      >
        <div className="space-y-4">
          <p className="text-sm" style={{ color: "var(--text-secondary)" }}>
            Remove <span className="font-semibold" style={{ color: "var(--text-primary)" }}>{removeTarget?.display_name}</span> from ALLMOUNT?
          </p>
          <p className="text-xs" style={{ color: "var(--text-muted)" }}>
            Removing an account removes its local ALLMOUNT registration and session directory. Remote Telegram channels and files are never automatically deleted.
          </p>
          <div className="flex justify-end gap-2">
            <button
              onClick={() => setRemoveTarget(null)}
              className="mono-btn-secondary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Cancel
            </button>
            <button
              onClick={async () => {
                if (!removeTarget) return;
                setError(null);
                try {
                  await api.removeAccount(removeTarget.id, true);
                  setRemoveTarget(null);
                  await onRefresh();
                } catch (err) {
                  setError(String(err));
                  setRemoveTarget(null);
                }
              }}
              className="mono-btn-primary rounded-md px-3 py-1.5 text-xs font-medium"
            >
              Remove Account
            </button>
          </div>
        </div>
      </Modal>
    </div>
  );
}
