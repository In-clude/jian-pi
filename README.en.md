# JianPi (简 Pi)

[简体中文](README.md) | English

**A lightweight personal computer assistant.**

JianPi is a Windows desktop AI agent with two selectable cores, **gaiacpp** (default) and **Pi**, inside a single Tauri 2 + Preact window. The interface is one conversation view; features are exposed through slash commands.

The repository's code is licensed under the [MIT License](LICENSE). Bundled third-party components such as `gaiacpp.exe` retain their own licenses; see [`src-tauri/resources/gaiacpp-LICENSE.md`](src-tauri/resources/gaiacpp-LICENSE.md) and the other license files in that directory.

**Current status:** Phase 0 / Phase 1, the Phase 1.5 gaiacpp integration (including real-network acceptance on DeepSeek and OpenCode Go), and Phase 2 voice are complete. **gaiacpp is the default core** (bundled v0.28.2), and Pi remains available as an optional core. See [Roadmap](#roadmap).

![JianPi overview: single chat window, slash-command menu, masked API key prompt, and tray warning](docs/screenshots/overview.png)

## Highlights

- **Single conversation window.** A frameless Tauri 2 window with a Preact UI, an orb indicator, collapsible reasoning, tool cards, Markdown rendering (GFM tables, code blocks, and lists; links open in the system browser), and a keyboard-driven slash-command menu.
- **gaiacpp by default.** A bundled Windows x64 build with streaming text and reasoning, tool cards, manual tool approvals with an explicit auto mode, `/steer` and `/follow`, model switching, and recovery of the displayed conversation after an app restart.
- **Verified against real providers.** Opt-in acceptance tests on DeepSeek and OpenCode Go cover multi-turn chat with gaiacpp's whole-chat summary compaction, injected-429 retries through the real provider chain, and the full `file_write` approval chain (allow, deny, host timeout, explicit auto, and always-for-this-session). See [`docs/gaiacpp-adapter-plan.md`](docs/gaiacpp-adapter-plan.md).
- **Pi remains optional.** A Pi RPC subprocess with persistent sessions, model and thinking controls, context compaction, abort/steer/follow, and Pi extension and CLI commands.
- **DeepSeek voice on both cores.** Microphone capture with silence detection, online ASR into the composer, online TTS with two voices, automatic reply read-aloud, and a TTS-to-ASR probe. There is no local or system TTS fallback.
- **A working `web_search` for gaiacpp.** A host-side loopback bridge adds proxy support, relevance filtering, and fallback engines around gaiacpp's DuckDuckGo-only search path.
- **Windows integration.** Native tray icon, single-instance behavior, optional autostart, masked key entry backed by Windows Credential Manager, and a portable data fallback.

## Quick start

1. Run `release\jian-pi.exe` or install `release\JianPi_0.2.0_x64-setup.exe`. The provided builds target Windows x64 and require the WebView2 Runtime. The prebuilt files in `release/` are signed with a local development certificate; see [Code signing](#code-signing).
2. In the chat composer, enter `/key deepseek` and paste a DeepSeek API key into the masked prompt. The default gaiacpp core uses DeepSeek and the `deepseek-flash` model. After setting an OpenCode Go key, `/provider opencode-go` selects that provider.
3. Send a message. Type `/` to open the command menu; use `↑` / `↓` to select, `Enter` to complete or run, and `Esc` to close it.
4. Optionally enter `/voice on` to enable microphone input and automatic reply read-aloud.

## Slash commands

"Both" means the command is available with either core.

| Command | Available in | Purpose |
| --- | --- | --- |
| `/help [command]` | Both | List commands. |
| `/clear` | Both | Clear the current conversation view. |
| `/doctor` | Both | Show the data directory, core binary paths, runtime status, and configuration. |
| `/key <provider>` | Both | Enter an API key through a masked prompt, save it in Windows Credential Manager, and restart the active core. |
| `/new` | Both | Start a new session and clear the display; saved model and thinking settings are reused. |
| `/model`, `/models` | Both | Switch or list models. |
| `/thinking` | Both | Set the thinking level or reasoning effort. |
| `/abort`, `/steer`, `/follow` | Both | Abort the current run, inject a steering message, or append a follow-up instruction. |
| `/reload` | Both | Restart the active core. |
| `/core [pi\|gaiacpp\|status]` | Both | Show the active core or switch cores in either direction. |
| `/voice` | Both | Voice settings, speech controls, and online probes. See [Voice](#voice). |
| `/quit` | Both | Quit JianPi. |
| `/provider [name] [model]` | gaiacpp only | Show or switch the gaiacpp provider and model preset. |
| `/approval [manual\|auto]` | gaiacpp only | Show or change the gaiacpp tool approval mode. |
| `/proxy [status\|auto\|direct\|<url>]` | gaiacpp only | Show or set the proxy used by the gaiacpp `web_search` bridge. |
| `/config`, `/set <path> <value>` | Pi only | Show or modify application configuration, for example `/set ui.alwaysOnTop true`. |
| `/resume`, `/compact`, `/bash`, `/tools`, `/commands` | Pi only | Pi session, context, shell, tool, and dynamic-command operations. |
| `/pkg`, `/mcp`, `/login`, `/autostart` | Pi only | Pi CLI passthroughs and the Windows autostart toggle (off by default). |

Application commands are executed by JianPi and are never forwarded to the model as prompts. The slash menu only lists commands supported by the active core, so unsupported commands are hidden in gaiacpp mode; manually entering a command outside gaiacpp's supported set still returns a message that the gaiacpp core does not support it. `/browser`, `/self`, and `/agent` are placeholders for later phases, not working features. The application UI copy is currently in Chinese.

### Switching cores

The `core` setting accepts only `"gaiacpp"` or `"pi"`. The two cores are never mixed in one session.

- `/core` or `/core status` shows the active core.
- `/core pi` switches to Pi and `/core gaiacpp` switches back to gaiacpp. The host saves `core`, stops the old core, starts the target core, and isolates the previous core's session. An in-flight run is stopped with the old core.
- `/core` does not restart a core that is already active; use `/reload` to restart it. In Pi mode, `/set core ...` followed by `/reload` continues to work as the two-step alternative.

gaiacpp settings live under `gaiacpp.*`; Pi session, model, and workspace settings live under `agent.*` and are kept separate.

### API keys

Use `/key <provider>`. Supported names are `deepseek`, `openai`, `anthropic`, `openrouter`, `gemini`, `opencode`, and `opencode-go`. Keys are stored in Windows Credential Manager under the service `JianPi` as `provider/<name>` (both OpenCode names share `provider/opencode`; see below). They never go into `config.json`, logs, the transcript, or command-line arguments; the host injects them into the child process environment when starting a core.

OpenCode Zen (`opencode`) and OpenCode Go (`opencode-go`) share the credential `provider/opencode` and the environment variable `OPENCODE_API_KEY`; the most recent entry wins. In gaiacpp mode, use `/key opencode-go` and then `/provider opencode-go` (or `/model opencode-go/deepseek-v4.1-flash`). A subscription key must use an `opencode-go/...` model; `opencode/...` is billed against a Zen balance and can return HTTP 402 when that balance is empty.

## Voice

Voice is a host-side capability available with both cores. It uses only the DeepSeek online endpoints (`POST /v1/tools/asr` and `POST /v1/tools/tts`) and reuses the `deepseek` API key.

| Command | Effect |
| --- | --- |
| `/voice` | Show voice status and usage. |
| `/voice on` / `/voice off` | Toggle voice input and automatic reply read-aloud. Voice is off by default. |
| `/voice auto on` / `/voice auto off` | Toggle only automatic reply read-aloud. |
| `/voice voice stella` / `/voice voice tide` | Select the TTS voice: `stella` (default) or `tide`. |
| `/voice test` | Run an online TTS-to-ASR round-trip probe. It incurs a very small charge. |
| `/voice say <text>` | Read the given text aloud with DeepSeek TTS. |

Microphone capture records 16 kHz mono 16-bit PCM WAV, up to 120 seconds. After speech is detected, about 1.5 seconds of silence stops the recording automatically; 8 seconds without speech also stops it, and clicking the microphone button ends it early. Recognized text is placed in the composer only and is not sent automatically. ASR accepts 16-bit PCM WAV or Ogg Opus up to 8 MiB and 120 seconds; TTS accepts up to 10,000 characters per request.

When auto-speak is enabled, JianPi reads only the assistant's body text before a standalone `---` line. It skips reasoning, slash-command output, empty replies, and request-failure text. Submitting a new user message stops the current playback. The orb uses the priority `listening > speaking > thinking > idle`, so core events never overwrite recording or speaking state.

## gaiacpp (default core)

gaiacpp is [amd/gaia](https://github.com/amd/gaia)'s C++17 agent core. JianPi embeds the official amd/gaia v0.28.2 Windows x64 release binary (`src-tauri/resources/gaiacpp.exe`, MIT). It is a statically linked single executable with no bundled DLLs. On first use it is extracted to `<data dir>/runtime/gaiacpp/<managedVersion>/` and marked Medium integrity; legacy runtime DLLs left by older locally patched builds are removed from that directory. Hashes, source provenance, and licenses are documented in [`src-tauri/resources/README.md`](src-tauri/resources/README.md).

Binary lookup order is `gaiacpp.binary` → `JIANPI_GAIACPP_BIN` → the managed path above → `PATH`. Before launch, the host checks `--version` against `gaiacpp.managedVersion`. If you override the binary, make sure it is compatible with the version and sidecar contract expected by the host.

The host starts the sidecar on loopback with:

```text
gaiacpp --host 127.0.0.1 --port <free port> --cwd <workspace> --base-url <.../v1> -m <model>
        --native-tools always --ctx-size <N> --max-tokens <N> --allow-dir <data dir>/gaiacpp/tmp
```

`--effort <word>` is added when `gaiacpp.effort` is non-empty (default `high`); set it to an empty string to omit the flag. The provider key is injected only through the child environment as `GAIA_API_KEY`, and a fresh random bearer token is supplied through `GAIA_GAIA_SIDECAR_TOKEN` and kept in memory. The host also sets `GAIA_HOME=<data dir>/gaiacpp/home`, `GAIA_RESEND_REASONING=1`, and `GAIA_REASONING_BUDGET=32768`, and points `TEMP`, `TMP`, and `TMPDIR` at `<data dir>/gaiacpp/tmp`. The host never passes `--full-access`, `--yolo`, or `--dangerously-skip-permissions`; tools remain limited to the workspace and the dedicated temporary directory. The sidecar API client uses fixed loopback endpoints and refuses redirects.

The official v0.28.2 sidecar already honors `--native-tools always` and `GAIA_RESEND_REASONING=1`: tool definitions are sent as native tools, and `reasoning_content` is included on subsequent native-tool turns. JianPi uses the official binary without local patches. The workspace is `gaiacpp.workspace` when set, otherwise `<data dir>/workspace`. `baseUrl` must end in `/v1`.

### Approvals

`gaiacpp.approvalMode` defaults to `manual`. Each `needs_confirmation` event shows a real approval card with **Allow once**, **Deny**, and **Always allow for this session**. Pending approvals are cleared when a run finishes, errors, or the process stops. If nobody answers within 5 minutes, the host sends a timeout decision and the tool request is denied.

`/approval auto` (or clicking the approval-mode label in the title bar) immediately allows pending and future approval requests and records those decisions as automatic. `/approval manual` restores per-request approval. Switching does not restart the core. Auto mode still uses the configured workspace and dedicated temporary directory.

### Providers and models

The built-in provider presets are:

| Provider | Base URL | Default model |
| --- | --- | --- |
| `deepseek` | `https://api.deepseek.com/v1` | `deepseek-flash` |
| `opencode-go` | `https://opencode.ai/inference/go/openai/v1` | `deepseek-v4.1-flash` |
| `opencode` | `https://opencode.ai/inference/openai/v1` | `deepseek-v4.1-flash` |

- `/provider` shows or switches the provider; `/provider opencode-go deepseek-v4-pro` selects a model at the same time. Switching restarts gaiacpp and resets the context.
- `/model <id>` switches models within the current provider and writes the new model back to `gaiacpp.model` after a successful switch. `/model` or `/models` lists models. A provider-qualified `/model <provider>/<id>` switches both provider and model, restarting gaiacpp and resetting the context.
- `/thinking <level>` sets the reasoning effort and persists it. The configured value is sent on the next turn; an empty `gaiacpp.effort` omits `reasoning_effort`.
- OpenCode endpoints require an `x-opencode-session` header. gaiacpp cannot set custom headers, so the host runs a temporary `127.0.0.1` proxy for `opencode` and `opencode-go` that injects the header and forwards streamed responses. The proxy does not log `Authorization` or API keys.

### Sessions and context

Each `/new` creates a new gaiacpp session ID. Sidecar session state is valid only for the lifetime of that process. For every turn, the host sends only the user and assistant text from the persisted display history, grouped into complete turns (`turns` + `turns_complete: true` with an empty `context` array) so gaiacpp can summarize older turns; reasoning, tool details, and approval records are not included, and tool calls and results are not replayed. After an application restart, the persisted display history lets a new gaiacpp session continue the conversation, but the sidecar's internal state does not survive the restart. Only this one display history is stored; there is no multi-session index.

### Search bridge and proxy

gaiacpp's `web_search` expects DuckDuckGo HTML and does not reliably fall back when that upstream fails. While gaiacpp is running, the host starts an HTTP search bridge bound only to `127.66.66.66:<ephemeral port>`, then supplies `GAIA_WEB_SEARCH_URL` and merges the bridge host into `GAIA_WEB_ALLOWED_HOSTS` (preserving existing entries). The bridge stops with gaiacpp. If the host environment already defines a non-empty `GAIA_WEB_SEARCH_URL`, that value is respected and no bridge is started.

- If a DeepSeek key is configured (`/key deepseek` or `DEEPSEEK_API_KEY`, shared with the chat model and voice), the bridge first calls DeepSeek's search API (`POST https://api.deepseek.com/v1/tools/search`, structured results, billed per successful request). It is not affected by DuckDuckGo rate limits; without a key, or when the call fails or returns nothing, the chain below takes over.
- With a proxy, searches first reach DuckDuckGo HTML through it. If DuckDuckGo is unavailable, rate-limited, or has no relevant results, the bridge falls back through the same proxy to 360 Search for Chinese queries or Bing for English queries. With no proxy, Chinese queries go to 360 Search and English queries to Bing, with fallback to the other engine.
- Results are converted to the DuckDuckGo HTML that gaiacpp parses. Before returning, the bridge checks result titles, snippets, and URLs for relevance to the query. Unrelated results are dropped; if no relevant result remains, the search fails instead of reporting a successful result full of unrelated hits. DuckDuckGo requests are paced and enter a backoff cooldown after human-verification responses.
- Proxy precedence is: `webSearch.proxy` (set by `/proxy`; empty means auto, `direct` forces direct, an HTTP(S) URL pins a proxy) → when auto-detecting, `JIANPI_WEBSEARCH_PROXY` (URL, or `direct`/`off`/`none`) → `HTTPS_PROXY` / `HTTP_PROXY` / `ALL_PROXY` (either case) → the Windows Internet Settings system proxy.
- `/proxy` or `/proxy status` shows the configured and effective proxy plus bridge state. `/proxy 127.0.0.1:7897` or `/proxy http://127.0.0.1:7897` sets a proxy; `/proxy direct` forces a direct connection; `/proxy auto` restores auto-detection. Changes apply immediately to a running bridge. When gaiacpp is not running or Pi is active, `/proxy` only saves the setting. It affects only the gaiacpp `web_search` bridge.

Only HTTP(S) proxies are supported. SOCKS is not supported, and a proxy URL must not embed credentials or contain a path.

### Configuration example

Relevant defaults in `<data dir>/config.json` (the config also contains other Pi, agent, UI, and system fields):

```json
{
  "core": "gaiacpp",
  "gaiacpp": {
    "binary": "",
    "managedVersion": "0.28.2",
    "provider": "deepseek",
    "model": "deepseek-flash",
    "baseUrl": "https://api.deepseek.com/v1",
    "workspace": "",
    "ctxSize": 131072,
    "maxTokens": 8192,
    "effort": "high",
    "approvalMode": "manual"
  },
  "voice": {
    "enabled": false,
    "autoSpeak": true,
    "voice": "stella",
    "baseUrl": "https://api.deepseek.com"
  },
  "webSearch": {
    "proxy": ""
  }
}
```

## Pi (optional core)

The Pi core uses an installed Pi CLI (`pi.cmd` or `pi.exe`) and starts it in RPC mode (`pi --mode rpc`) as a JSONL subprocess. Put Pi on `PATH` or set `pi.binary`. Pi automatic runtime download is not implemented, so JianPi does not install Pi for you.

Pi keeps its own persisted sessions and supports session resume, model and thinking selection, context compaction, abort, steer/follow, tools, extensions, skills, templates, and Pi CLI commands. Its settings under `agent.*` are independent from gaiacpp's provider, model, and workspace settings. The same `provider/<name>` credentials are injected as environment variables (`DEEPSEEK_API_KEY`, `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `OPENROUTER_API_KEY`, `GEMINI_API_KEY`, or `OPENCODE_API_KEY`). If no model key is configured, Pi replies `No API key found`; set one with `/key deepseek`.

## Data, portable use, and desktop behavior

The data root is selected in this order: a non-empty `JIANPI_HOME`; an existing, writable `JianPiData` directory next to the executable that already contains `config.json`; `%LOCALAPPDATA%\JianPi`; and then writable fallbacks next to the executable, in `%TEMP%\JianPi`, or in the current directory. Writability is checked by actually writing and removing a probe file. Data includes `config.json`, sessions, logs, runtime files, and caches. This is why a portable `JianPiData` directory beside the executable, once initialized, continues to be used even when LocalAppData is writable.

To use the portable build, run `release/jian-pi.exe` from a writable directory. If the app still does not start, inspect `%TEMP%\jianpi-startup.log`.

The WebView2 data directory is `<data root>/webview` when the data path is ASCII. For non-ASCII paths (for example, some Chinese user names), JianPi first tries the path's 8.3 short form, then `C:\Users\Public\JianPi\WebView`, and finally `<data root>\webview` if the chosen directory is not writable. `JIANPI_WEBVIEW_DIR` overrides the directory.

Desktop behavior:

- `–` minimizes to the taskbar.
- `×` hides to the tray when the tray icon registered successfully. If registration failed, `×` and `–` both minimize to the taskbar so the window cannot disappear.
- The title-bar power button fully exits JianPi and stops the active core subprocess; nothing stays in the tray.
- Left-clicking the tray icon shows the window; its right-click menu offers Show JianPi and Exit.
- On Windows 11, new tray icons appear in the `^` overflow area by default. Drag the JianPi icon to the taskbar to pin it.
- A second launch focuses the existing window instead of starting another instance.
- Autostart is off by default and is controlled in Pi mode with `/autostart on` or `/autostart off`.

The tray uses Win32 `Shell_NotifyIcon`, which is subject to Windows UIPI integrity rules. If Explorer runs elevated (High integrity) while JianPi runs at Medium integrity, tray registration can fail with access denied. JianPi reports this and falls back to taskbar minimization. Run JianPi as administrator, or restart Explorer as a standard user, to restore the tray. If another process has started at Low integrity, gaiacpp's Git Bash may also fail to start; use the Medium-integrity build or restore the executable with `icacls <path> /setintegritylevel M`.

## Development

### Prerequisites

- Windows x64 with the WebView2 Runtime
- Node.js and npm (use npm; do not add pnpm, yarn, or bun lockfiles)
- Rust with the MSVC toolchain and the Tauri Windows prerequisites, including Visual Studio Build Tools
- For the optional Pi core: an installed Pi CLI, on `PATH` or configured through `pi.binary`

### Run from source

```powershell
npm install
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"  # only if cargo is not already on PATH
npm run tauri dev
```

The Vite dev server uses port 5173.

### Checks and release builds

```powershell
npm run typecheck
npm test
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
```

After code changes, the required compile verification also includes a release-mode Tauri build:

```powershell
$env:RUSTFLAGS = "--remap-path-prefix=${env:USERPROFILE}\.cargo=C:\cargo"
npm run tauri build -- --no-bundle
```

`cargo check` or `cargo test` alone is not a substitute for that build. The path remapping is required because Rust dependency metadata can embed the build account's Windows user name in the executable. `RUSTFLAGS` applies only to the current PowerShell session; if other flags are already set, append this one with a space instead of overwriting them. `C:\cargo` is only a placeholder prefix written into the binary and does not need to exist.

For a full release (NSIS bundle, signing, and copying artifacts to `release/`), rebuild dependencies with the remapping and use the release script:

```powershell
$env:RUSTFLAGS = "--remap-path-prefix=${env:USERPROFILE}\.cargo=C:\cargo"
cargo clean --manifest-path src-tauri/Cargo.toml --release
npm run release
```

Do not use a plain `npm run tauri build` as the shipping step: Tauri restores the standalone executable to its unsigned form after bundling, while `npm run release` signs that restored executable and synchronizes both artifacts.

### Running under a DSH-controlled subprocess

DSH may restrict writes to `%LOCALAPPDATA%` and HKCU Run. For development, keep the data and WebView2 directories inside the workspace:

```powershell
$env:JIANPI_HOME = "$PWD\.data"
$env:JIANPI_WEBVIEW_DIR = "$PWD\.data\webview"
npm run tauri dev
```

Normal launches from the desktop or Start menu do not need these variables. Before `dev`, `scripts/tauri.mjs` marks `src-tauri\target\debug` as Medium integrity so newly linked debug binaries inherit that label and gaiacpp's Git Bash can start. Release scripts do the same for release artifacts. If an executable built with `--no-bundle` is still Low integrity, restore it with:

```powershell
icacls src-tauri\target\release\jian-pi.exe /setintegritylevel M
```

### Opt-in real gaiacpp smoke test

The real gaiacpp smoke test is not part of the default test suite. With a usable gaiacpp binary and a DeepSeek key configured:

```powershell
$env:JIANPI_GAIACPP_BIN = "D:\path\to\gaiacpp.exe"
$env:JIANPI_GAIACPP_REAL_SMOKE = "1"
cargo test --manifest-path src-tauri/Cargo.toml real_gaiacpp_smoke -- --nocapture
```

`JIANPI_GAIACPP_SMOKE_BASE_URL` and `JIANPI_GAIACPP_SMOKE_MODEL` can point the smoke test at a local OpenAI-compatible mock. Do not send real keys to an untrusted mock service.

### Opt-in real-network acceptance tests

The multi-turn acceptance suite is not part of the default test run. It needs a saved `provider/deepseek` or `provider/opencode` credential and real network access:

```powershell
$env:JIANPI_GAIACPP_REAL_ACCEPTANCE = "1"
$env:JIANPI_HOME = "src-tauri\target\gaiacpp-accept"
cargo test --manifest-path src-tauri/Cargo.toml real_gaiacpp_acceptance -- --nocapture --test-threads=1
```

Set `JIANPI_GAIACPP_SMOKE_PROVIDER=opencode-go` to run against OpenCode Go, `JIANPI_GAIACPP_SMOKE_MODEL` to override the model, and `JIANPI_GAIACPP_ACCEPTANCE_EFFORT` to override the reasoning effort. Keep the data directory on a non-hidden path (as above): gaiacpp does not offer "always allow" for workspaces inside dot-prefixed hidden directories, which makes the always-approval case fail.

### Code signing

`npm run release` builds with Tauri, then signs the standalone executable that Tauri restored after bundling and copies the signed executable and installer to `release/`. During bundling, `bundle.windows.signCommand` calls `scripts/sign-windows.ps1` to add SHA-256 Authenticode signatures to the bundled executable, the NSIS installer, the uninstaller, and bundling plugins. Signing uses Windows SDK `signtool.exe`, located automatically or overridden with `JIANPI_SIGNTOOL_PATH`.

On a new machine, create the local development certificate once in `Cert:\CurrentUser\My` before the first release build:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\new-jianpi-dev-cert.ps1
npm run release
```

The local certificate (`CN=JianPi Local Signing`) is self-signed; its private key is not exportable and is never stored in the repository. Other machines will still show "Unknown publisher" and SmartScreen warnings. For public distribution, use a CA-issued code-signing certificate whose private key is installed in the CurrentUser or LocalMachine personal certificate store, and set `JIANPI_SIGN_THUMBPRINT` to its SHA-1 thumbprint. Non-self-signed certificates use `http://timestamp.digicert.com` by default; override that with `JIANPI_SIGN_TIMESTAMP_URL`. The build fails if no usable certificate is available.

### Build artifacts

- Standalone executable: `src-tauri/target/release/jian-pi.exe` and `release/jian-pi.exe` — 32.29 MiB (33,859,864 bytes), including the official gaiacpp v0.28.2 single-file binary. Microsoft Edge WebView2 Runtime is still required.
- Installer: `src-tauri/target/release/bundle/nsis/JianPi_0.2.0_x64-setup.exe` and `release/JianPi_0.2.0_x64-setup.exe` — 8.74 MiB (9,160,984 bytes).
- The copies in `release/` are signed with the local development certificate `JianPi Local Signing` and set to Medium integrity.

## Repository layout

- `src/` — Preact frontend: single chat UI, slash-command registry and parsing, voice recording/playback, markdown rendering.
- `src-tauri/src/` — Rust host: Tauri commands, configuration, Pi RPC subprocess, gaiacpp HTTP+SSE sidecar integration, search bridge and proxy, voice client, secrets, tray, autostart, and release support.
- `src-tauri/resources/` — bundled single-file `gaiacpp.exe` (no runtime DLLs), licenses, hashes, and provenance notes.
- `docs/` — design and acceptance notes (including [`gaiacpp-adapter-plan.md`](docs/gaiacpp-adapter-plan.md)) and screenshots.
- `scripts/` — Tauri wrapper, release script, signing scripts, and local certificate helper.

## Roadmap

- **Phase 0 / Phase 1 (complete):** Tauri shell, Pi RPC, single window, slash commands, tray, single instance, autostart, keys, config, and release pipeline.
- **Phase 1.5 (complete):** gaiacpp is the default core. Real-network acceptance on DeepSeek and OpenCode Go passed on 2026-12-29 for multi-turn chat with whole-chat summary compaction, 429 retry through the real provider chain, and the full approval chain (opt-in tests). Detailed plans and acceptance notes are in [`docs/gaiacpp-adapter-plan.md`](docs/gaiacpp-adapter-plan.md).
- **Phase 2 (complete):** DeepSeek online ASR/TTS, four orb states (`idle`, `listening`, `thinking`, `speaking`), `/voice`, voices, auto-speak, and probe. No local or system TTS fallback.
- **Phase 3 (not implemented):** independent Edge automation (CDP, dedicated profile, page snapshots, screenshots, human takeover) and computer control (screen capture, mouse and keyboard input, window and app control). `/browser` is a placeholder.
- **Phase 4 (not implemented):** self-improvement (guardian, memory, proposals, diffs, apply, rollback). `/self` is a placeholder.
- **Phase 5 (not implemented):** multi-agent hub, external CLI adaptation, and JianPi-managed MCP. `/agent` is a placeholder. The `/mcp` command listed above is the existing Pi CLI passthrough, not the planned JianPi MCP manager.
- **Phase 6:** hardening, documentation, and installer optimization.

## Known limitations

- The Pi core requires a separately installed Pi CLI and a configured model key. Pi's automatic runtime download is not implemented. If Pi reports `No API key found`, set a key with `/key deepseek` (or another provider).
- gaiacpp integration targets the official v0.28.2 release (API contract 2.27). The host starts its own sidecar on a random loopback port and does not depend on an external GAIA daemon. Only persisted user/assistant text is sent, grouped as complete turns (`turns` + `turns_complete`) so gaiacpp can summarize older turns; tool calls and results are not replayed. Sidecar session state (including summaries and always-allow grants) does not survive an application restart. Real long-run, summary compaction, 429 retry (injected by a local loopback proxy in front of the real provider), and approval-chain acceptance passed on real DeepSeek and OpenCode Go as opt-in tests; click-level desktop UI acceptance is not automated. Summary compaction depends on `--ctx-size` and degrades to dropping the oldest turns when the window is too small.
- Voice works only through DeepSeek's online API. If online TTS fails, there is no local or system TTS fallback. Recording is limited to 120 seconds and 8 MiB, and TTS to 10,000 characters per request.
- gaiacpp's `web_search` depends on web HTML from Bing/DuckDuckGo/360 rather than official search APIs. Page-structure changes can produce empty results or HTTP 502. Only HTTP(S) proxies are supported, SOCKS is not, and a proxy URL cannot contain credentials or a path. `/proxy` applies only to the gaiacpp search bridge.
- `/browser`, `/self`, and `/agent` are placeholders; the features planned for Phases 3–5 are not implemented.
- Under a DSH-controlled subprocess, writes to `%LOCALAPPDATA%` and HKCU Run can be denied; JianPi falls back to an executable-adjacent `JianPiData` directory. Normal desktop and Start menu launches do not have this restriction.
- If Explorer/taskbar runs as administrator while JianPi runs at normal integrity, tray registration is denied by Windows UIPI. JianPi reports the problem and falls back to minimizing to the taskbar. Run JianPi as administrator or restart Explorer as a standard user to restore the tray.
