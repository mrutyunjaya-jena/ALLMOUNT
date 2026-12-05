# ALLMOUNT

**Mount Everything. Access Anywhere.**

ALLMOUNT is an open-source universal virtual drive manager written in Rust. It connects remote storage accounts and exposes them both inside the ALLMOUNT desktop application and as native drives in your operating system's file explorer.

> **Current Development Phase:** Phase 1 — Windows MVP (in active development).  
> **Initial Provider:** Telegram (via TDLib private channels). Telegram storage is subject to Telegram API rate limits, file-size limits, and account policies; do not treat it as unlimited or permanent archival storage.

---

## Core Architecture

ALLMOUNT separates business logic, provider integrations, virtual filesystem semantics, and OS-specific mounting behind Rust crate boundaries:

- **Shared Rust Core**: Account management, drive management, transfer queue, local SQLite metadata index, BLAKE3 integrity verification, cache engine, DPAPI secret protection, and virtual filesystem engine.
- **Desktop Application**: Tauri 2 + React + TypeScript + Tailwind CSS (black-and-white monochrome design system).
- **Platform Mounting Adapters**:
  - **Windows (Phase 1)**: WinFsp (`T:\`, `U:\`, etc. in Windows File Explorer)
  - **Linux (Phase 2)**: FUSE (planned)
  - **macOS (Phase 3)**: Finder / File Provider (planned)
  - **Android (Phase 4)**: DocumentsProvider (planned)

---

## Prerequisites (Windows Development)

- **Rust** (`stable-x86_64-pc-windows-msvc`, 1.80+)
- **Visual Studio Build Tools** (MSVC C++ toolset & Windows SDK)
- **Node.js** (20+) and **npm**
- **Microsoft Edge WebView2 Runtime** (preinstalled on Windows 10/11)
- **WinFsp Runtime** (`C:\Program Files (x86)\WinFsp`) — install from [winfsp.dev](https://winfsp.dev/)
- **LLVM (`libclang.dll`)** — required at build time by `winfsp-sys` (`bindgen`). Set `LIBCLANG_PATH=C:\Program Files\LLVM\bin` if not on `PATH`.
- **Telegram API Credentials** (`api_id` and `api_hash` from [my.telegram.org](https://my.telegram.org)) configured at runtime via environment variables (`ALLMOUNT_TELEGRAM_API_ID`, `ALLMOUNT_TELEGRAM_API_HASH`) or in the ALLMOUNT UI (stored encrypted with Windows DPAPI). Credentials are never hardcoded.

### Quick Start (Windows)

```powershell
# 1. Fetch prebuilt TDLib binaries into .tdlib/windows-x86_64
.\scripts\setup-tdlib.ps1

# 2. Run Rust unit and WinFsp mount tests
cargo test --workspace

# 3. Launch ALLMOUNT Desktop in development mode
.\scripts\dev.ps1

# 4. Build standalone Windows release binary (target\release\allmount-desktop.exe)
.\scripts\build-release.ps1
```

---

## Workspace Layout

```text
ALLMOUNT/
├── apps/desktop/
│   ├── src-tauri/           # Tauri 2 Rust host & IPC commands
│   └── frontend/            # React + TypeScript + Tailwind monochrome UI
├── crates/
│   ├── allmount-core/       # Shared domain models, errors, events, config
│   ├── security/            # Windows DPAPI secret storage & path validation
│   ├── database/            # SQLite metadata, accounts, drives, folders, files
│   ├── account-manager/     # Multi-account lifecycle & state coordination
│   ├── telegram-provider/   # TDLib client integration & private-channel storage
│   ├── cache-engine/        # Metadata, directory listing, and content cache
│   ├── transfer-engine/     # Chunked/streaming uploads, downloads, BLAKE3 checks
│   ├── virtual-filesystem/  # Provider-agnostic VFS tree & operations
│   ├── drive-manager/       # Drive lifecycle, mount state, and OS adapter wiring
│   └── platform/
│       └── windows/         # WinFsp filesystem host & Explorer integration
├── docs/
├── Cargo.toml
├── ARCHITECTURE.md
├── ROADMAP.md
├── CONTRIBUTING.md
└── CHANGELOG.md
```

---

## Licensing & Attribution

ALLMOUNT is licensed under **GPL-3.0-or-later** (see [LICENSE](./LICENSE)).

- Includes **WinFsp - Windows File System Proxy**, Copyright (C) Bill Zissimopoulos ([github.com/winfsp/winfsp](https://github.com/winfsp/winfsp)).
- Uses **TDLib** ([github.com/tdlib/tdlib](https://github.com/tdlib/tdlib)) via `tdlib-rs`.
