# Dock Drive

Dock Drive is a desktop storage dashboard built with Tauri 2, React, TypeScript, and Tailwind CSS.

The current implementation is a frontend prototype based on the supplied dashboard mockup. It contains mock data only and does not connect to storage providers, local files, or backend services.

## Implemented Screens

- Overview
- Files
- Transfers
- Sync

## Technology

- Tauri 2
- React 19
- TypeScript
- Vite
- Tailwind CSS
- Lucide React

## Requirements

- Node.js 22 or later
- npm 10 or later
- Rust stable toolchain
- Visual Studio Build Tools with the MSVC toolchain on Windows
- Microsoft Edge WebView2 Runtime on Windows

## Install

```bash
npm install
```

## Run

Run the browser preview:

```bash
npm run dev
```

Open the Vite URL displayed in the terminal, normally `http://localhost:5173`.

Run the desktop app:

```bash
npm run tauri dev
```

## Verification

```bash
npm run typecheck
npm run lint
npm run build
```

Check the Tauri Rust shell:

```bash
cd src-tauri
cargo check
```

## Project Structure

```text
src/                 React user interface
src-tauri/           Tauri desktop shell and capabilities
docs/screenshots/    UI reference mockup
```

## Current Scope

- UI navigation and interactions use local React state.
- Storage cards, files, transfer records, and sync changes use static mock data.
- No privileged Tauri commands, filesystem access, provider integration, authentication, secrets, or encryption logic exists yet.

Backend features must follow the architecture and security requirements in `AGENTS.md`.

## License

Private project. All rights reserved.
