# Changelog

All notable changes to ALLMOUNT are documented in this file.

## [Unreleased]

### Added
- Environment, TDLib (`tdlib-rs`), WinFsp (`winfsp` crate + runtime), and license compatibility audit for Windows.
- Project documentation (`README.md`, `ARCHITECTURE.md`, `ROADMAP.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, `LICENSE`).
- Modular Rust workspace (`allmount-core`, `allmount-security`, `allmount-database`, `allmount-telegram-provider`, `allmount-account-manager`, `allmount-cache-engine`, `allmount-transfer-engine`, `allmount-virtual-filesystem`, `allmount-platform-windows`, `allmount-drive-manager`).
- Windows DPAPI secret storage for Telegram `api_id`/`api_hash`, `SecretString` zeroization, and strict path traversal validation.
- SQLite metadata persistence with versioned schema migrations.
- Multi-account TDLib client manager supporting isolated per-account sessions, QR code login (with monochrome SVG generation), and phone/OTP/2FA authentication.
- Telegram private-channel `StorageProvider` implementation, streaming BLAKE3 transfer engine, and bounded LRU content + directory cache.
- Windows WinFsp virtual drive adapter (`MountedWindowsDrive`) supporting Explorer browsing, folder creation, staged uploads on write, on-demand cached reads, rename, and delete.
- Tauri 2 desktop application (`apps/desktop/src-tauri` + React/TypeScript/Tailwind monochrome UI) with Overview, Drives, Accounts, File Manager, Transfers, Activity, Settings, and About ALLMOUNT pages.
- Monochrome ALLMOUNT SVG logo and multi-resolution Windows executable/tray icons.
- Dedicated per-folder Telegram private channels and automatic drive/tree restoration upon account reconnection.
- Full Windows Explorer Cut/Copy/Paste security descriptor handling, fast rename synchronization, and multi-file concurrent uploads without arbitrary 3-file UI stalls.
- Live chunked transfer progress bar (`ChunkProgressBar`) with speed/ETA, atomic backend verification (`verifying` → `completed`), stale/out-of-order progress guards, and 6-stream IDM chunking above `1.95 GB`.
- Concurrent same-folder/same-file deduplication that preserves intentional extra copies across different folders or filenames.
- TDLib `preliminary_upload_file` + path-matched `Update::File` progress tracking and structured upload diagnostic logging (`allmount::upload_diag` & `logs/upload_diagnostics.jsonl`).
- Automated unit and integration tests across frontend transfer state merging, security, database, cache, transfer engine, Telegram provider, virtual filesystem, and real WinFsp kernel drive mounting.
