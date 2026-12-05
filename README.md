<div align="center">
  <img src="apps/desktop/src-tauri/icons/icon.png" alt="ALLMOUNT App Logo" width="128" height="128" />
  <h1>ALLMOUNT</h1>
  <p><strong>Mount Everything. Access Anywhere.</strong></p>
  <p>Open-source universal virtual drive manager written in Rust — turning remote storage into native OS drives.</p>

  <p>
    <a href="https://github.com/mrutyunjaya-jena/ALLMOUNT/actions/workflows/ci.yml">
      <img src="https://github.com/mrutyunjaya-jena/ALLMOUNT/actions/workflows/ci.yml/badge.svg" alt="CI Status" />
    </a>
    <a href="./LICENSE">
      <img src="https://img.shields.io/badge/License-GPLv3%2B-000000.svg?style=flat" alt="License: GPL-3.0-or-later" />
    </a>
    <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11-000000.svg?style=flat" alt="Platform: Windows" />
    <img src="https://img.shields.io/badge/Rust-1.80%2B-000000.svg?style=flat" alt="Rust 1.80+" />
    <img src="https://img.shields.io/badge/Tauri-2.x-000000.svg?style=flat" alt="Tauri 2.x" />
  </p>
</div>

---

ALLMOUNT connects remote storage accounts and exposes them simultaneously inside the **ALLMOUNT Desktop** application and as native drives (`T:\`, `U:\`, etc.) in **Windows File Explorer**.

> **Current Phase:** Phase 1 — Windows MVP.  
> **Initial Provider:** Telegram (via TDLib private channels). Telegram storage is subject to Telegram API rate limits, file-size limits, and account policies; do not treat it as unlimited or permanent archival storage.

---

## Highlights

- **Native Windows Explorer Integration (WinFsp):** Browse, create folders, rename, delete, and Cut/Copy/Paste files directly inside mounted drive letters.
- **Multi-Account Telegram Backend (TDLib):** Isolated per-account sessions with QR code and phone/OTP/2FA sign-in, encrypted credential storage via Windows DPAPI, and automatic remote drive recovery across reconnects.
- **Per-Folder Private Channels:** Dedicated private Telegram channels per folder with metadata markers for clean remote synchronization.
- **Resilient Transfer Pipeline:** Concurrent multi-file uploads/downloads, live chunked progress (`queued` → `in_progress` → `verifying` → `completed`), pause/resume/cancel controls, and 6-stream IDM chunking for files over `1.95 GB`.
- **Integrity & Local Caching:** Streaming BLAKE3 checksum verification on transfers and a bounded LRU local cache for fast on-demand reads.
- **Monochrome Desktop UI:** Crisp black-and-white Tauri 2 + React + TypeScript + Tailwind interface across Overview, Drives, Accounts, File Manager, Transfers, Activity, Settings, and About views.

---

## Platform Roadmap

| Phase | Target OS | Mounting Adapter | Status |
| :--- | :--- | :--- | :--- |
| **Phase 1** | Windows 10/11 | WinFsp (`T:\`, `U:\`, …) | Active MVP |
| **Phase 2** | Linux | FUSE | Planned |
| **Phase 3** | macOS | Finder / File Provider | Planned |
| **Phase 4** | Android | DocumentsProvider | Planned |

---

## Architecture & Crates

Business logic, provider implementations, transfer pipelines, metadata indexing, and OS mounting adapters are strictly separated into workspace crates:

| Crate / App | Responsibility |
| :--- | :--- |
| `crates/allmount-core` | Shared domain models, errors, events, configuration, and upload diagnostics |
| `crates/security` | Windows DPAPI secret encryption, zeroized secrets, and path validation |
| `crates/database` | SQLite index and versioned migrations for accounts, drives, nodes, and transfers |
| `crates/account-manager` | Multi-account lifecycle and authentication state coordination |
| `crates/telegram-provider` | TDLib client runtime and private-channel `StorageProvider` |
| `crates/cache-engine` | Bounded LRU content cache and directory listing cache |
| `crates/transfer-engine` | Streaming/6-stream IDM chunked uploads & downloads with BLAKE3 checks |
| `crates/virtual-filesystem` | Provider-agnostic virtual tree, deduplication, and background sync |
| `crates/drive-manager` | Drive lifecycle, mount management, and adapter wiring |
| `crates/platform/windows` | WinFsp kernel filesystem host & Explorer integration |
| `apps/desktop/src-tauri` | Tauri 2 host, IPC commands, tray lifecycle, and event bridge |
| `apps/desktop/frontend` | Monochrome React + TypeScript + Tailwind desktop UI |

---

## Quick Start (Windows)

### Prerequisites

- **Rust** (`stable-x86_64-pc-windows-msvc`, 1.80+)
- **Visual Studio Build Tools** (MSVC C++ toolset & Windows SDK)
- **Node.js** (20+) and **npm**
- **Microsoft Edge WebView2 Runtime** (preinstalled on Windows 10/11)
- **WinFsp Runtime** (`C:\Program Files (x86)\WinFsp`) — install from [winfsp.dev](https://winfsp.dev/)
- **LLVM (`libclang.dll`)** — required at build time by `winfsp-sys` (`bindgen`). Set `LIBCLANG_PATH=C:\Program Files\LLVM\bin` if not on `PATH`.
- **Telegram API Credentials** (`api_id` and `api_hash` from [my.telegram.org](https://my.telegram.org)) configured via `ALLMOUNT_TELEGRAM_API_ID` / `ALLMOUNT_TELEGRAM_API_HASH` or in the ALLMOUNT Settings UI (stored encrypted via Windows DPAPI).

### Build & Run

```powershell
# 1. Clone the repository
git clone https://github.com/mrutyunjaya-jena/ALLMOUNT.git
cd ALLMOUNT

# 2. Fetch prebuilt TDLib binaries into .tdlib/windows-x86_64
.\scripts\setup-tdlib.ps1

# 3. Install frontend dependencies and run tests
npm --prefix apps\desktop\frontend ci
npm --prefix apps\desktop\frontend test

# 4. Run Rust unit and WinFsp mount tests
cargo test --workspace

# 5. Launch ALLMOUNT Desktop in development mode
.\scripts\dev.ps1

# 6. Build standalone Windows release binary (target\release\allmount-desktop.exe)
.\scripts\build-release.ps1
```

---

## Licensing & Attribution

ALLMOUNT is licensed under **GPL-3.0-or-later** — see [LICENSE](./LICENSE).

- Includes **WinFsp - Windows File System Proxy**, Copyright (C) Bill Zissimopoulos ([github.com/winfsp/winfsp](https://github.com/winfsp/winfsp)).
- Uses **TDLib** ([github.com/tdlib/tdlib](https://github.com/tdlib/tdlib)) via `tdlib-rs`.
