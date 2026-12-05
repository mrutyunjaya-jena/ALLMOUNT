# ALLMOUNT Roadmap

## Phase 1 — Windows MVP (Current)
- [x] Inspect Windows toolchain, WinFsp runtime, WebView2, and TDLib compatibility
- [x] License & dependency audit (`GPL-3.0-or-later`, WinFsp FLOSS notice, TDLib BSL-1.0)
- [x] Rust workspace scaffolding & dependency verification (`tdlib-rs`, `winfsp`, `tauri`)
- [x] Security layer (Windows DPAPI secret storage, `SecretString` zeroization, VFS path validation)
- [x] SQLite metadata database schema & typed repositories
- [x] Multi-account Telegram authentication backend (TDLib `tdlib-rs`: QR Code + Phone/OTP/2FA, per-account isolated sessions)
- [x] Tauri 2 desktop shell with black-and-white monochrome UI (Overview, Drives, Accounts, File Manager, Transfers, Activity, Settings, About ALLMOUNT; Dark/Light/System themes)
- [x] Drive management & Telegram private-channel storage mapping
- [x] Transfer engine (concurrent queue, streaming BLAKE3 verification, progress/speed/cancel)
- [x] Cache engine (directory listing TTL cache + bounded LRU file content cache)
- [x] Virtual filesystem & WinFsp Windows drive-letter mounting (`allmount-platform-windows`, verified with real WinFsp kernel drive mount test)
- [ ] Interactive live Telegram login & Explorer test with a user-supplied real Telegram account (`api_id`/`api_hash`)

## Phase 2 — Linux
- [ ] `platform/linux` FUSE adapter preserving configured drive display names

## Phase 3 — macOS
- [ ] `platform/macos` Finder / File Provider integration preserving drive names

## Phase 4 — Android
- [ ] `platform/android` native `DocumentsProvider` integration in Files & pickers
