# ALLMOUNT Architecture

## Design Principles

1. **Rust-First Core**: Authentication orchestration, storage provider adapters, transfer pipelines, virtual filesystem state, SQLite metadata, and OS mount drivers live exclusively in Rust crates. The React/TypeScript frontend is a thin presentation and command client over Tauri IPC.
2. **Synchronized Dual Interfaces**: Both the ALLMOUNT Desktop UI and Windows File Explorer (via WinFsp) operate on the exact same `VirtualFileSystem` + `Database` + `TransferEngine` + `CacheEngine` instances, emitting domain events so changes in Explorer reflect in the UI and vice versa.
3. **Strict Account Isolation**: Each Telegram account runs its own TDLib `client_id` with dedicated `database_directory` and `files_directory` under the local app data directory. Removing an account from ALLMOUNT removes local state/session registration without deleting remote Telegram channels.
4. **Provider Abstraction**: `StorageProvider` traits in `allmount-core` decouple `virtual-filesystem` and `transfer-engine` from Telegram specifics so future providers can plug in cleanly.
5. **Security by Default**:
   - Telegram `api_id` / `api_hash` are never hardcoded in source code; they are supplied via runtime configuration or environment variables and sealed with Windows DPAPI (`CryptProtectData`).
   - OTPs and 2FA passwords are only passed transiently to TDLib in memory and never persisted or logged.
   - All VFS paths undergo canonicalization and traversal rejection (`..`, null bytes, reserved Windows names).

---

## Crate Responsibilities

| Crate | Responsibility |
|---|---|
| `allmount-core` | Core IDs (`AccountId`, `DriveId`, `NodeId`, `TransferId`), domain entities, `StorageProvider` trait, unified error types, and event bus types |
| `security` | Windows DPAPI sealing/unsealing, secret zeroization helpers, path normalization & traversal validation |
| `database` | SQLite schema, migrations, and typed repositories (accounts, drives, logical nodes, Telegram channel/message mappings, transfers, activity log, settings) |
| `account-manager` | Multi-account registry, connection state machine, isolated session directories |
| `telegram-provider` | `tdlib-rs` client pool, QR & Phone/OTP/2FA auth flows, private channel creation/discovery, file upload/download & message metadata |
| `cache-engine` | LRU/size-bounded local file content cache, directory listing TTL cache, safe temp staging |
| `transfer-engine` | Concurrent transfer queue, upload/download workers, progress/speed tracking, BLAKE3 verification, retry/pause/cancel |
| `virtual-filesystem` | Logical tree backed by SQLite + lazy remote sync + staged writes + cache reads |
| `drive-manager` | Coordinates drives, links accounts + VFS + platform mount handles |
| `platform-windows` | WinFsp `FileSystemContext` implementation exposing drives (`T:\`, `U:\`, ...) with configured volume labels |
| `apps/desktop/src-tauri` | Tauri 2 backend runtime, state wiring, IPC commands, event forwarding |
| `apps/desktop/frontend` | Monochrome React + TypeScript + Tailwind UI |

---

## Licensing & Dependency Audit

| Component | License | Notes |
|---|---|---|
| `winfsp` / `winfsp-sys` | GPL-3.0 | Requires GPL-3.0 compatible licensing for binaries linking it |
| WinFsp Runtime | GPL-3.0 + FLOSS Exception | Requires notice `"WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos"` + repo link in UI & docs |
| TDLib (`tdjson.dll`) | BSL-1.0 | Permissive; links OpenSSL 3.x (Apache-2.0) & zlib |
| `tdlib-rs` | MIT OR Apache-2.0 | Uses `download-tdlib` for prebuilt Windows x86_64 `tdjson` |
| Tauri 2 / Tokio / Serde / Rusqlite / BLAKE3 | MIT / Apache-2.0 | Permissive |
