# AION CLI, Multi-Platform Builds, Plugins (`#EXT`) & Deployment Reference

Read this reference when scaffolding projects, managing external `#EXT` plugins, running live mobile/web previews, or building release artifacts for Web, Android, iOS, Windows, or Linux ARM/Docker.

## Project Creation & Versioning (`aion.toml`)
- `aion create <name> [dir]` — Scaffolds a minimal canonical project (`aion.toml` with `version = "0.1.0+1"` + `aion_version`, `app.aion`, `AGENTS.md`).
- `aion --version` — Prints the installed AION SDK version.
- **Flutter-style versioning:** `version = "1.2.3+14"` in `aion.toml` automatically sets Android `versionName`/`versionCode`, iOS `MARKETING_VERSION`/`CURRENT_PROJECT_VERSION`, and Web cache-busting (`?v=1.2.3-14` + `version.json` auto-reload).

## Core CLI Commands
- `aion check <file.aion> [--fix]` — Validates syntax, types, cycles, `#EXT` calls, `@err`, and layout (`mobile` + `desktop`) as JSON; with `--fix`, iteratively applies deterministic non-destructive `suggested_patch`es (up to 5 passes) and writes canonical AION back to disk.
- `aion test <file.aion>` — Executes native `#TEST_*:UI` and `#TEST_*:API` blocks headlessly in milliseconds and prints a structured JSON test report.
- `aion preview <file.aion> [--platform web|android|ios] [--mode render|capture|devices|command] [--viewport mobile|tablet|desktop|ipad] [--theme light|dark] [--screen #N_scr] [--seed '{...}'] [--steps '[...]'] [--out <path>]` — Preloads state/screen, runs steps, renders deterministic SVG previews (all 16 primitives + Taffy layout + overflow overlay), captures live screenshots (Chrome / `adb` / `simctl`), or sends live commands to running preview servers.
- `aion lsp [--manifests-dir <dir>] [--ext-dir <dir>]` — Runs the stdio Language Server Protocol server (diagnostics, go-to-definition, hover) used by `editors/vscode-aion`.
- `aion parse <file.aion>` — Outputs flat AST JSON.
- `aion fmt <file.aion> [--write]` — Formats `.aion` source canonically from the AST (converting any legacy positional UI arguments to explicit `key:value` syntax).
- `aion patch <file.aion> <patch.json> [--write]` — Applies transactional `UPSERT`/`SET_PROP`/`APPEND_EVENT`/`DEL` or AST `ADD`/`PATCH`/`DEL` patches, validates, and (with `--write`) writes canonical `.aion` back to disk.
- `aion conformance [--filter <name>]` — Runs the 13-scenario cross-platform conformance suite identically against `aion_sim` (Rust), Web (JS), Android (Java `MainActivity`), and iOS (Swift `AionStore`) plus Interpreter/AOT backend parity, and outputs a JSON report.

## Live Preview & Backend Execution
- `aion web <file.aion>` — Runs live HTTP/Protobuf backend + interactive Web Preview (with Hot Reload & Hot Restart) at `http://127.0.0.1:8080`.
- `aion run <file.aion> [--prod|--debug] [--web-dir <dir>|--no-web] [--<task-flag>]` — Runs production `axum` + Protobuf backend server alongside `#JOB` schedulers (Gin-style HTTP request logging in `debug` mode; silent in `prod` via `mode:prod`, `AION_MODE=prod`, or `--prod`), or executes a `#TASK:CLI[flag:"--..."]` one-shot task when a matching CLI flag is passed. When `build/web/index.html` exists next to `<file.aion>` or in the current directory (or `AION_WEB_DIR` / `--web-dir <dir>` is set), `aion run` automatically serves the compiled static Web UI (`index.html`, `aion_bundle.json`, `version.json`, `pkg/*.wasm`, etc.) at `/` as a fallback behind explicit `#API` routes (disable with `--no-web` or `AION_WEB_DIR=none`).
- **Linux ARM / Raspberry Pi Docker deployment:** Use the repo's multi-stage `Dockerfile` (`docker buildx build --platform linux/arm64 -t aion-runtime:arm64 --load .`) to run `aion run /app/app.aion` in a slim ARM container.

## Mobile & Desktop Builds
- `aion devices` — Lists connected Android devices (`adb devices`) and available Android Studio emulators (`emulator -list-avds`) as structured JSON.
- `aion dev android [file.aion] [-d|--device <serial|avd>] [--dev-port <port>]` (alias: `aion run [file.aion] -d <serial|avd>`) — Flutter-style Android runner: selects or auto-boots the Android emulator, builds & installs a debug `.apk`, sets up `adb reverse`, launches the app, and watches `.aion` files for live Hot Reload (`r`) and Hot Restart (`R`) without recompiling Gradle.
- `aion build appbundle|apk --release [file.aion]` (or `aion build android`) — Validates and compiles a native Android App Bundle (`.aab`) or APK (`.apk`) via Gradle (auto-reads `aion.toml` when `[file.aion]` is omitted).
- `aion build ios [--release|--debug] [--simulator] [--no-codesign] [file.aion]` — Validates, generates a native SwiftUI Xcode project (`AionApp.xcodeproj`), and compiles an iOS `.app` (Simulator or Device) via `xcodebuild`.
- `aion build ipa [--release|--debug] [--no-codesign] [--team-id <TEAM>] [file.aion]` — Archives (`AionApp.xcarchive`) and packages a native iOS `.ipa` (`build/ios/build/ipa/AionApp.ipa`).
- `aion build web --release [--wasm] [file.aion]` — Validates and compiles a static production Web bundle (`build/web/index.html`, `aion_bundle.json`, `schema.proto`; with `--wasm`, compiles Rust `taffy` + `Signals` into `pkg/aion_web_wasm_bg.wasm`).
- `aion build desktop|macos|linux|windows [--release|--debug] [--generate-only] [--codegen-rust] [file.aion]` — Validates and packages a native desktop app (Windows/macOS/Linux) via `AIONBIN1` standalone bundling (or `--codegen-rust` for a Rust + WebView project).
- `aion build server [--release|--debug] [--embed-web] [--stub <path>] [--target <triple>] [--ext-dir <dir>] [--codegen-rust] [--generate-only] [--offline] [file.aion] [--name <name>] [--out <dir>]` (alias: `aion build backend`) — Validates and packages an AION backend (`#SRV:HTTP`, `#M`, `#MW`, `#API`, `#FN`, `#JOB`, `#TASK`, `aion/std`, built-in `aion/crypto`, `aion/fs`, `aion/http`, `aion/sqlite`, and external `#EXT` `.wasm` plugins) directly into a standalone native executable via `AIONBIN1` in <100ms **without requiring `rustc` or `cargo`** (uses `aion-server-stub`, `~/.aion/stubs/<ver>/aion-server-stub-<target>`, or `aion` self-stub fallback; `--embed-web` is opt-in; `--codegen-rust` preserves the legacy Rust/Axum Cargo codegen).
- `aion build esp32 [--chip esp32|esp32c3|esp32c6|esp32s3] [file.aion] [--out <dir>]` — Generates an ESP-IDF C firmware project for ESP32 microcontrollers (supporting `aion/esp32-*` and `#JOB:RT` pinned FreeRTOS tasks).
- `aion build rt [--target linux-rt|zephyr] [file.aion] [--out <dir>]` — Generates a hardware-agnostic zero-heap C99 Hard Real-Time controller project (`linux-rt` PREEMPT_RT/POSIX or `zephyr` RTOS) linking C `#EXT` robotics drivers (`aion/can`, `aion/mavlink`, `aion/ros2`).
- `aion build embedded [--width <px>] [--height <px>] [--fullscreen] [--target <triple>] [--stub <path>] [--offline] [file.aion]` — Packages a bare-GPU (`wgpu` + `taffy` + `Signals`, zero WebView) standalone executable via `AIONBIN1`.

## External `#EXT` Plugin Management (Independent GitHub Repos + Editable Mode)
- `aion ext catalog [--query <q>]` — Lists curated official `#EXT` modules from `ext-registry.json` with installation status and active editable overrides.
- `aion ext install <org/pkg[@ver] | github.com/owner/repo[@tag] | local-dir> [--global]` & `aion ext sync` — Installs external `#EXT` plugins (WASM `plugin.wasm`, Web, Android, iOS, Rust, and C99 RT drivers) by short catalog ID (e.g. `aion ext install aion/sat`) or GitHub URL, pinning SHA-256 hashes in `aion.lock` and recording in `aion.toml`.
- `aion ext checkout <org/pkg | github.com/owner/repo | local-dir> [--dir <path>]` — Opens an external `#EXT` repo in `go.work`-style editable mode (`.aion/ext-overrides.json`), reusing a local clone if present or cloning into `~/.aion/src/`, and returns `source_dir` so the agent can edit `manifest.json` and plugin sources directly.
- `aion ext build <org/pkg | local-dir> [--no-install]` — Validates ABI v1 `manifest.json`, compiles `wasm32-unknown-unknown` if `Cargo.toml` is present, checks all platform sources, and hot-syncs into `./.aion/ext/`.
- `aion ext new <org/pkg> [--template wasm|hybrid|c-rt] [--dir <path>]` — Scaffolds a standalone GitHub-ready `#EXT` repo with `manifest.json`, source template, and `.github/workflows/release.yml`.
- `aion ext unlink <org/pkg>` — Removes the local editable override in `.aion/ext-overrides.json` and returns to locked releases.
- `aion ext export-repo <org/pkg> [--out <dir>]` — Exports an in-repo plugin (`dist/` + `plugins/*-wasm`) into a standalone GitHub repository ready for `git init && git push`.
- `aion ext <list|remove|inspect>` — Lists installed modules, removes a plugin, or prints its ABI manifest + WIT interface.
- Built-in SDK `#EXT` modules (4 core local primitives): `aion/http@1.0`, `aion/fs@1.0`, `aion/crypto@1.0`, `aion/sqlite@1.0` (optionally overridable per-project with Turso/libSQL WASM via `aion ext install aion/sqlite`).
