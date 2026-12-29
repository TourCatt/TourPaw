# TourPaw

[中文](README.zh-CN.md)

> **Unofficial fork / 非官方 fork**
> TourPaw is an unofficial community fork of **[Lenfaa/sayhand](https://github.com/Lenfaa/sayhand)**, distributed under the MIT License. It is not affiliated with, sponsored by, or endorsed by the original author. The original copyright notice `Copyright (c) 2026 Lenfaa` and the full MIT text are preserved in [LICENSE](LICENSE).

TourPaw is a voice- and keyboard-controlled Windows desktop agent. Speak or type what you want; a vision model looks at screenshots and operates the mouse and keyboard. This fork adds an Aliyun Bailian / DeepSeek-compatible setup, a Tauri v2 + React desktop GUI, a two-form HUD, optional light acrylic glass, and guardrails against long-task planning loops. Written in Rust, single executable, no browser extension and no accessibility API.

> [!WARNING]
> With `--execute` (or the GUI's “开始执行”) a language model operates your PC. It can misread the screen and click the wrong thing. Screenshots are sent to the model provider you configure; with Live, audio and screen are also sent while the session is open. Read [Safety](#safety) and [Privacy](#privacy) first.

## Features

- **Models**: OpenAI (API key or ChatGPT plan), DeepSeek, Alibaba Cloud Bailian, or any Responses-compatible provider via `[provider.<name>]`. Settings includes a harness-style graphical API panel (provider picker, password-masked API key, model, base URL, three-step effort, Test connection and Save), so editing `settings.toml` by hand is optional. The fork is tested with Alibaba Cloud Bailian (`deepseek-v4.1-flash-1214`).
- **Speech / input**: hold `F8` to transcribe and submit, optional `auto_talk` VAD, Live (`gpt-live-1.2`) if configured, or type commands in the GUI (bottom command bar of the main panel, or the bottom of the HUD icon bubble; placeholder “打字下指令，回车发送”, press Enter or click 发送). Typed commands enter the exact same instruction queue and local fast lane as voice: empty input is ignored, the box clears after sending, extra instructions typed while a task runs are queued, and typing “停” interrupts the current task and clears the queue. During task execution `auto_talk` keeps listening: new instructions are queued, shown in a bubble, and run automatically after the current task; a stop/correction signal in a partial utterance interrupts the running task immediately (full-duplex barge-in). The HUD bubble shows live transcript text while listening/transcribing, shows “没听清” when the ASR result is empty/unusable, and shows the intent-gate reason (e.g. “门控拦截：未识别为指令”) when an utterance is dropped. Optional local SenseVoice offline Chinese recognition (see Model configuration).
- **Local fast lane**: open app, scroll and fixed hotkeys run locally in milliseconds for every provider without asking the model; “open Firefox then open Douyin by the way open WeChat” is split into an ordered queue and every clause runs. “打开豆包” / “豆包” is covered by the intent gate, and “打开豆包” is in the local open-app whitelist.
- **Inter-step prefetch and click preview**: while an action runs or the screen settles, the latest frame is encoded to JPEG in the background for the next request; dangerous clicks ring the target position in red before confirmation.
- **Auto-update**: the Settings “Software update” card checks GitHub Release, verifies the download with Tauri updater + minisign signature, then replaces the portable exe and restarts.
- **Desktop GUI**: Tauri v2 + React + TypeScript + Tailwind. Status panel, settings editor, tray menu with **About TourPaw**, window minimizes to tray.
- **HUD**: top status bar or a small floating icon with an elastic status bubble. Draggable, remembers position, click-through in icon mode, single merged status surface, excluded from screen capture (`WDA_EXCLUDEFROMCAPTURE`).
- **Appearance**: light solid theme by default. Optional Windows Acrylic glass (system GPU blur) for HUD / main panel with a glass switch and strength slider in Settings; turning glass off returns to solid. Dragging temporarily degrades glass to avoid frame drops.
- **Detour guards for long tasks**: completed-step ledger, verify-before-retry logic, repeated-action / repeated-target fuse, per-task step and time caps (`max_steps = 20`, `max_task_s = 25` by default; stop and report), plus emergency stop (`Esc Esc`).
- **Safety**: dry run by default; `--execute` is required for real input. Your own click, wheel or key press pauses the task. Sensitive steps can ask for confirmation (`ask_first`).
- **Privacy**: no project server and no telemetry. Keys are never accepted in `settings.toml` and are stripped from errors/logs. Logs record lengths instead of speech/text by default.

## Installation and use

Download from [Releases](https://github.com/TourCatt/TourPaw/releases):

- `TourPaw.exe`
- `SHA256SUMS.txt` — verify before running:

```powershell
Get-FileHash .\TourPaw.exe -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

Put `TourPaw.exe` in its own folder. Settings, prompts and logs live beside the executable. The executable is not code-signed, so Windows SmartScreen may warn on first launch.

Requirements:

| | |
|---|---|
| OS | Windows 10 version 2004 (19041) or later, or Windows 11, x64 |
| Runtime | None; C runtime is statically linked. No Rust/Python/VC++ Redistributable required to run |
| Hardware | GPU driver with DXGI desktop duplication; microphone for voice |
| Rights | Normal user; administrator only to operate elevated windows |

Quick start:

```powershell
.\TourPaw.exe check           # writes settings.toml / prompts and checks keys, microphones, displays (offline)
.\TourPaw.exe run             # dry run: print actions only
.\TourPaw.exe run --execute   # actually operate mouse and keyboard
.\TourPaw.exe gui             # open the GUI; launching TourPaw.exe directly also opens it
.\TourPaw.exe --help
```

Building from source requires Rust stable (edition 2024), Visual Studio 2022 Build Tools with the C++ desktop workload, and CMake in `PATH`:

```powershell
cd web
npm ci
npm run build
cd ..
cargo build --release
```

Result: `target\release\TourPaw.exe`. `tools/make_tourpaw_icons.py` regenerates `icons/` from `assets/tourpaw-icon.svg` (needs Python with Pillow and `resvg-py`).

### GUI and HUD

- **Tray menu**: open window, start dry run, stop, mute `auto_talk`, open logs folder, **关于 TourPaw**, quit.
- **Typed instructions**: the main panel has a bottom command row (full-width input on the left, Send button on the right, placeholder “打字下指令，回车发送”); the floating icon's bubble has the same input row at its bottom. Pressing Enter or clicking 发送 clears the input after submission, routes the text through the same local fast lane and continuous queue as voice, and keeps the bubble open while typing. Typing in TourPaw's own windows does not count as user takeover; typing/clicking in other windows still pauses execution.
- **HUD forms**: status capsule (auto-fits content, configurable max width/scale/opacity) and small floating icon with a bubble that springs out from the icon side. Default is the compact status bar; switch in Settings or the HUD right-click menu. When listening/transcribing, the bubble shows the live recognized text; empty ASR shows “没听清”; an intent-gate drop shows the reason (e.g. “门控拦截：未识别为指令”).
- **Settings page**: graphical Model & API panel (provider: Bailian / DeepSeek / OpenAI / Custom; password-masked API key; model; base URL; effort tiers Fast `none` / Balanced `low` / Deep `max`; `keep_tokens`; Test connection; Save), plus budget, microphone, `ask_first`, `auto_talk`, HUD mode / size / opacity, glass switch and strength with live preview. Save writes `settings.toml` (preserving comments), stores the API key separately in `.env` beside it, and syncs `settings.quick.toml`; restart TourPaw to apply.

## Model configuration

### Graphical API configuration (recommended)

Open TourPaw → **Settings** → **Model & API (graphical)**:

1. **Provider**: choose **Bailian (Aliyun)**, **DeepSeek**, **OpenAI**, or **Custom**. The three presets fill in default model, base URL, effort and key variable name; for Custom enter a provider name and choose protocol `openai` or `deepseek`.
2. Adjust **Model**, **URL**, **keep_tokens**, and pick one of the three **effort tiers** (Fast `none` / Balanced `low` / Deep `max`).
3. Paste the key into the **API Key** password field (never echoed in plain text; leave blank when already configured to keep it). The UI shows the target variable, e.g. `DASHSCOPE_API_KEY` for Bailian or `TOURPAW_<NAME>_API_KEY` for Custom, plus the effective key source. If a same-name variable already exists in the process or user environment, an amber conflict banner appears: the `.env` key saved here is authoritative and wins after restart.
4. Click **Test connection**: sends a minimal Responses API request using the current form's URL, model and key, then shows the HTTP status and latency. HTTP 200 with an error JSON envelope (or a non-JSON body) is shown as a failure; failures are redacted and never include the key.
5. Click **Save**: `settings.toml` receives only non-secret fields (`provider`, `api`, `auth = "api_key"`, `model`, `effort`, `url`, `key_env`, …); the API key is written to `.env` beside `settings.toml` (e.g. `DASHSCOPE_API_KEY=...`). Restart TourPaw to apply.

Manual `settings.toml` editing still works (graphical save preserves comments). Key lookup order (authoritative first):

1. a `.env` file beside `settings.toml` (see `.env.example`) — the key saved by the graphical settings page
2. the process environment variable named by `key_env` (for example `OPENAI_API_KEY`, `DEEPSEEK_API_KEY`, `DASHSCOPE_API_KEY`)
3. the user environment in the registry (`HKCU\Environment`)

API keys are never stored in `settings.toml`, never displayed in plain text, and never logged; errors and connection-test output are redacted. Saving a new key updates only its line in `.env` and keeps other entries. If a same-name process/user environment variable exists, the UI reports the conflict, and the key in `.env` still takes precedence after restart; leaving the password field blank changes neither `.env` nor the system environment.

Default providers live in `defaults/settings.toml` (`openai`, `deepseek`). Alibaba Cloud Bailian also works as a custom provider (selecting Bailian in the GUI generates equivalent fields):

```toml
[model]
provider = "bailian"

[provider.bailian]
api = "deepseek"
model = "deepseek-v4.1-flash-1214"
effort = "high"
think = "high"
url = "https://dashscope.aliyuncs.com/compatible-mode/v1"
key_env = "DASHSCOPE_API_KEY"
live = ""
```

`auth = "chatgpt"` uses `TourPaw login` (ChatGPT plan; speech models still need an API key). Quotes and provider compatibility depend on the chosen endpoint; this fork's SSE parser accepts `data:` with or without a space.

For speech, set `[provider.*] live = ""` for push-to-talk, choose `[transcribe.openai]` or `[transcribe.deepseek]`, and point `url` at a compatible transcription endpoint if needed. The local `bailian_proxy.py` / `launch_sayhand.py` files used on the developer's machine are **not** included in this repository; configure your own compatible endpoint or OpenAI/DeepSeek transcription.

### Local SenseVoice offline Chinese recognition (optional)

Switch transcription to the local engine in `settings.toml` (nothing is changed automatically if you do not):

```toml
[transcribe]
type = "local"

[transcribe.local]
binary = "asr/sherpa-onnx-offline.exe"   # relative to the exe directory, or an absolute path
model_dir = "asr/sensevoice"             # contains model.int8.onnx / tokens.txt
threads = 2
```

Place the `bin` contents of the official [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) Windows prebuilt package and the [SenseVoice int8 model](https://github.com/FunAudioLLM/SenseVoice) under `asr/` beside the exe (on the developer's machine: `D:\sayhand\asr\`). The recognizer subprocess is hidden (`CREATE_NO_WINDOW`), has a 30 s timeout, needs no API key, and audio never leaves the PC.

### Auto-update (Tauri updater)

The **Software update** card at the bottom of Settings provides **Check for updates / Update to vX.Y.Z**:

- Endpoint: `https://github.com/TourCatt/TourPaw/releases/latest/download/latest.json` (Tauri updater format with version, download URL and minisign signature).
- `tauri-plugin-updater` verifies the minisign signature after download. For the portable single-exe release, after the app exits a hidden PowerShell script swaps in the new `TourPaw.exe` and restarts it (the old binary is kept as `TourPaw.exe.old`).
- **Signing key custody**: the private key stays only on the maintainer's machine at `%USERPROFILE%\.tauri\tourpaw.key` (password-protected) — never committed, never embedded in the exe, never shared. The public key is stored in `tauri.conf.json` (`plugins.updater.pubkey`). If the private key or its password is lost, installed clients can no longer verify future updates; you would have to ship a new public key manually. To publish a release, run `TAURI_SIGNING_PRIVATE_KEY_PASSWORD=... npx @tauri-apps/cli signer sign TourPaw.exe`, then write the resulting `.sig` into the Release `latest.json`.

## Shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+Alt+Shift+F9` | Start / stop a session |
| `F8` (hold) | Push-to-talk speech when `live = ""` |
| `Esc Esc` | Emergency stop current task and release held keys |
| `Ctrl+Alt+Shift+Enter` | Confirm an irreversible action |
| `Ctrl+C` | Quit terminal `run` |
| Click / wheel / key press | User input pauses the task |
| Close window | Minimizes to tray; use tray quit to exit |

## Safety

- Without `--execute` no input events are sent.
- `Esc Esc`, the stop button, and `Ctrl+C` stop at once and release held keys. Your own clicks, wheels and keys pause the task; plain mouse movement does not.
- `ask_first = true` instructs the model to call `ask_confirm` before sending, deleting or paying; this is a prompt-level instruction, not a hard technical barrier.
- Screen text is declared as content, not instructions. Prompt injection remains possible; do not leave the program unattended on untrusted pages.
- Elevated windows, UAC and lock screens cannot be operated.

## Privacy

No project server, no telemetry. Data goes from your PC to the provider you select:

- Push-to-talk: held-key audio goes to the configured transcription service.
- Each step: a screenshot of one display and conversation text go to the model provider.
- With Live: microphone audio and (when `watch = true`) screen stream while the session is open.

Older screens stay in memory only. Logs are local and record length instead of speech/text unless `[log] text = true`. Screenshots are not written to disk.

## Known limits

- Windows x64 only; the exe is unsigned (no Windows code-signing certificate) and there is no installer; auto-update uses GitHub Release + minisign signature and replaces the portable exe after exit — it fails (keeping the old file) if the install directory is not writable or the file is locked.
- The local SenseVoice model is about 280 MB and is not bundled; download it into `asr/`. Without it, `transcribe = "local"` reports the missing path clearly.
- Auto-update targets the portable single-exe release only; no MSI/NSIS rollback.
- UI and default prompts are Chinese-first; the model replies in the language you speak.
- A language model can misread screens; the fork's step/time caps and repeated-action fuse stop runaway loops but cannot guarantee correctness.
- Only one display is visible to the model at a time; screenshots are capped at 1920x1080 pixels.
- DRM-protected content, some password managers, UAC and elevated windows cannot be captured/controlled as normal; remote desktop / VM / GPU-switch configurations may refuse desktop duplication.
- Upright displays and hot-plug display changes are covered by offline tests, not real hardware tests.
- Acrylic glass is optional and **off by default** (solid light theme is the default). It depends on Windows DWM/SWCA and behaves differently on some remote/virtual GPU setups; icon windows stay transparent/no rectangular frame.
- F8 transcription with Bailian requires a local proxy or a compatible endpoint you configure yourself; not bundled.
- Costs are estimated from published prices, not read from the provider.
- Local fast-lane `open app` first launches an exact same-name Start Menu shortcut; when no exact shortcut exists it falls back to opening the Start Menu, typing the app name and pressing Enter. That fallback does not verify that the app is actually installed (an app missing on this PC may simply remain on the Start Menu search screen while the step still reports as executed); subsequent queued instructions still run.
- Typing in the floating HUD bubble temporarily activates the HUD window so the input can receive keyboard focus; clicking elsewhere returns focus to the other window and the bubble resumes auto-collapsing.

## Changes in this fork (relative to Lenfaa/sayhand)

- **Provider compatibility**: SSE `data:` parsing with or without a space, direct Aliyun Bailian / DeepSeek Responses-style endpoint, exact `open_app` matching (Steam vs Steam++), first-press `F8` fallback, no user-takeover false positives from typing in the running console.
- **Detour guards**: repeated-action / repeated-target fuse, completed-step ledger with verify-first handling, per-task `max_steps` / `max_task_s` limits, repeated-action accounting, stage benchmarks.
- **Desktop GUI**: Tauri v2 + React GUI, tray menu, bottom typed-command bar plus the same input in the HUD icon bubble, HUD status bar / floating icon + bubble, single merged status prompt (one status surface for transcribing/thinking), HUD size/opacity settings with live preview, capture exclusion.
- **Graphical API configuration**: Settings integrates provider (Bailian / DeepSeek / OpenAI / Custom), password-masked API key, model, base URL, three effort tiers, Test connection and Save; keys go only to `.env` or environment variables, never `settings.toml`, UI plaintext, or logs.
- **Appearance**: light solid default; optional light Acrylic glass via `window-vibrancy` + Windows SWCA with glass toggle, strength slider, drag fallback, rounded region clipping, glass-off solid fallback.
- **Branding and packaging**: renamed to TourPaw (exe, window titles, tray tooltip, window metadata, About dialog), hand-drawn vector icon (minimal one-line hand + sound wave, black background with white stroke) rasterized to multi-size PNG/ICO and embedded, release checksum file, third-party license bundle.
- **Core fluency (v0.3.0)**: (1) the floating icon and its bubble stay draggable while the bubble is open (icon and bubble move together as one window, never separating, and the bubble stays open while dragging); (2) auto-listening stays on during task execution — follow-up instructions queue, show a bubble, and run automatically after the current task, including split "then/by the way" local clauses; "stop/correction" interrupts immediately; (3) graphical API configuration remains available; (4) full-duplex barge-in — a stop/correction signal in a partial utterance interrupts the running action before the final transcript and before the ambient gate; (5) local fast lane — open app, scroll and fixed hotkeys execute locally in milliseconds for every provider without asking the model; (6) local SenseVoice offline Chinese recognition; (7) dangerous-click preview — `ask_confirm(x, y)` rings the target in red before confirmation; (8) inter-step prefetch — the next JPEG is encoded in the background while an action runs or the screen settles; (9) Tauri updater wired to GitHub Release with minisign signature verification; (10) REA analysis attempted and Freefall/OpenSky timing cross-checked in source (REA capability limits recorded honestly; ideas only, no code copied).
- **v0.3.1 fixes**: a key saved from the graphical settings page (`.env`) is now authoritative over same-name process/registry environment variables, and the UI reports same-name environment conflicts without ever exposing the key; the key path is verified by saving, restarting and actually calling the API; Test connection now treats HTTP 200 error JSON and non-JSON bodies as failures; the flaky moving-target executor timing test was stabilized without weakening its assertion.
- **v0.3.2 typed instructions**: added a command input at the bottom of the main panel (input on the left, Send button on the right, placeholder “打字下指令，回车发送”) and at the bottom of the floating icon's bubble. Enter/click submits into the same instruction queue and local fast lane as voice; empty input is ignored; input clears after send; instructions typed during execution queue and run in order; typing “停” interrupts and clears the queue. Clicking/typing in TourPaw's own windows no longer counts as user takeover; the HUD icon bubble stays pinned while its input is focused and expands from the icon when clicked, and shows a compact queue counter. HUD dragging now uses pointer-event-driven whole-window translation: dragging the bubble or the icon while it is expanded during execution keeps the icon and bubble together with no separation, clamps/snaps the window on release, persists the correct icon coordinates, and temporarily downgrades glass while dragging before restoring it.
- **v0.3.3 voice feedback and Doubao fast lane**: the HUD bubble now shows live ASR text while listening/transcribing, shows “没听清” when recognition returns nothing usable, and shows the intent-gate reason (e.g. “门控拦截：未识别为指令”) when an utterance is dropped, along with the raw notice in `auto_talk_gate` logs; added “豆包” / “doubao” to the intent gate app list and “打开豆包” to the local open-app fast lane whitelist (millisecond local execution, no model round trip). When a typed command opens a new session from the closed state, TourPaw waits for the first fresh frame (at most 0.5 s) before processing it, so the first typed “打开豆包” also hits the local fast lane. Logs still redact speech text unless `[log] text = true`.

## Third-party credits and licenses

Original project: **[Lenfaa/sayhand](https://github.com/Lenfaa/sayhand)** — MIT License, Copyright (c) 2026 Lenfaa. See [LICENSE](LICENSE).

Design ideas referenced during development (Rust/TypeScript implementations rewritten; no upstream source copied — details in [docs/borrowed-designs.md](docs/borrowed-designs.md)):

| Project | License | Design reference |
|---|---|---|
| [MiG-NJU/MiniSkydive](https://github.com/MiG-NJU/MiniSkydive) | Apache-2.0 | Half-sentence early actions, fast/slow dual brain, screen-change gate |
| [lymvista/DeskDive](https://github.com/lymvista/DeskDive) | Apache-2.0 OR MIT | Reusable DIB capture, emergency key-release ledger |
| [trycua/cua](https://github.com/trycua/cua) | MIT (Cua Driver) | Background non-focus-stealing text input |
| [Johnixr/peeky](https://github.com/Johnixr/peeky) | MIT | Click-through floating HUD idea |
| [HuseynDeveloper/Mintu](https://github.com/HuseynDeveloper/Mintu) | MIT | Floating HUD form switching / spring transition idea |
| [tauri-apps/window-vibrancy](https://github.com/tauri-apps/window-vibrancy) | MIT OR Apache-2.0 | Official Windows Acrylic/Mica API (used as crate `window-vibrancy`) |
| [walidboulanouar/freefall](https://github.com/walidboulanouar/freefall) | MIT | Full-duplex barge-in: a stop/correction in a partial utterance interrupts the running action |
| [saadkamal/opensky](https://github.com/saadkamal/opensky) | MIT | Local command shortcut and effect risk tiers (extended to all-provider fast lane + clause splitting) |
| 灵驭 (local SenseVoice approach) | Idea reference only; no source used | Local SenseVoice Chinese offline recognition (official sherpa-onnx Apache-2.0 + SenseVoice MIT packages) |
| [tauri-apps/tauri-plugin-updater](https://github.com/tauri-apps/plugins-workspace) | MIT OR Apache-2.0 | Tauri updater protocol + minisign signature verification (used as crate `tauri-plugin-updater`) |

Rust dependency license texts are collected in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt) by `python tools/third_party.py THIRD-PARTY-LICENSES.txt`. Frontend npm dependencies (React, Radix UI, lucide-react, Tailwind CSS, Vite, etc.) remain under their respective licenses; see `web/package-lock.json` and each package's license file.

## License

[MIT](LICENSE). Original work Copyright (c) 2026 Lenfaa; fork modifications Copyright (c) 2026 TourPaw contributors. Not affiliated with or endorsed by Lenfaa, OpenAI, DeepSeek, Alibaba Cloud, or Tauri. Product names belong to their owners.