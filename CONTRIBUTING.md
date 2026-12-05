# Contributing to ALLMOUNT

Thank you for your interest in contributing to ALLMOUNT.

## Development Setup (Windows)

1. Install Rust (`stable-x86_64-pc-windows-msvc`), Visual Studio Build Tools (MSVC + Windows SDK), Node.js 20+, and [WinFsp](https://winfsp.dev/).
2. Clone the repository and build the workspace:
   ```powershell
   cargo test --workspace
   ```
3. Run the desktop app in development mode:
   ```powershell
   cd apps/desktop/frontend
   npm install
   npx tauri dev
   ```

## Engineering Standards

- Keep all storage, auth, transfer, and filesystem logic in Rust crates; keep the frontend strictly for UI.
- Never hardcode API keys, hashes, tokens, OTPs, or passwords.
- Write unit and integration tests for new logic.
- Preserve existing platform-agnostic abstractions when implementing OS-specific adapters.
- Only mark platform integrations as working after testing on the target OS.
