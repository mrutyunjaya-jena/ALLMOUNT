import { Logo } from "../components/Logo";

export function AboutPage() {
  return (
    <div className="space-y-5">
      <div className="flex items-center gap-3.5">
        <Logo size={44} className="shrink-0" />
        <div>
          <h1 className="text-xl font-semibold tracking-tight">About ALLMOUNT</h1>
          <p className="mt-0.5 text-sm" style={{ color: "var(--text-secondary)" }}>
            Open-Source Universal Virtual Drive Manager · Version 0.1.0 (Phase 1 — Windows MVP)
          </p>
        </div>
      </div>

      <div className="mono-card space-y-3 rounded-lg p-5 text-xs leading-relaxed" style={{ color: "var(--text-secondary)" }}>
        <div className="text-sm font-semibold" style={{ color: "var(--text-primary)" }}>
          Mount Everything. Access Anywhere.
        </div>
        <p>
          ALLMOUNT connects remote storage accounts and exposes them simultaneously through the ALLMOUNT desktop application and your operating system&apos;s native file explorer. All authentication, metadata indexing, transfer pipelines, BLAKE3 integrity verification, and virtual filesystem logic run in Rust.
        </p>
        <p>
          <strong style={{ color: "var(--text-primary)" }}>Storage Notice:</strong> Telegram is the initial storage provider via private channels. Telegram storage is subject to Telegram API limits, single-document size constraints, rate limits, and Telegram Terms of Service; do not treat it as unlimited or permanent archival storage.
        </p>
      </div>

      <div className="mono-card space-y-2 rounded-lg p-5 text-xs leading-relaxed" style={{ color: "var(--text-secondary)" }}>
        <div className="text-sm font-semibold" style={{ color: "var(--text-primary)" }}>
          Third-Party Notices & Licensing
        </div>
        <p>Licensed under the GNU General Public License v3.0 or later (GPL-3.0-or-later).</p>
        <ul className="list-disc space-y-1 pl-4">
          <li>
            <strong>WinFsp - Windows File System Proxy</strong>, Copyright (C) Bill Zissimopoulos —{" "}
            <span className="font-mono">https://github.com/winfsp/winfsp</span>
          </li>
          <li>
            <strong>winfsp-rs</strong> (Rust bindings for WinFsp, GPL-3.0) —{" "}
            <span className="font-mono">https://github.com/SnowflakePowered/winfsp-rs</span>
          </li>
          <li>
            <strong>TDLib (Telegram Database Library)</strong>, Boost Software License 1.0 —{" "}
            <span className="font-mono">https://github.com/tdlib/tdlib</span>
          </li>
        </ul>
      </div>
    </div>
  );
}
