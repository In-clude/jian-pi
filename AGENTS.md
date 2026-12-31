# 简 Pi 项目规则（AGENTS.md）

本文件是本项目的协作规则，适用于所有在本仓库工作的 AI Agent 和人类开发者。
开始任何任务前，先读 `README.md` 和本文件；若两者冲突，以用户当前指令为准，其次以本文件为准。

## 1. 项目定位

**项目目标：轻量化的个人电脑助手。**

简 Pi（JianPi）是一个 Windows 桌面 AI Agent：

- **双内核，都可选但都不可修改**：默认是 `gaiacpp`（amd/gaia 的 C++17 agent core，由宿主启动 loopback HTTP+SSE sidecar，
  内置 v0.28.2 Windows 二进制并嵌入主程序）；Pi（`@earendil-works/pi-coding-agent`，RPC 子进程）保留为可选内核。
  两者只通过线协议接入；简 Pi 运行时不 fork/patch 上游源码。上游 gaiacpp 的分析、修改和 PR 在独立的被忽略工作树
  `.upstream/gaia` 中进行（见 `docs/upstream-gaiacpp.md`），不随简 Pi 提交，也不进入简 Pi 构建与发布链路
- **Tauri 2 + Preact** 提供单窗口界面
- 体积尽量小、可后台运行、可维护其他 Agent
- 前端只有对话窗口，所有功能通过斜杠命令进入
- 当前完成 Phase 0 / Phase 1、Phase 1.5 的 gaiacpp 适配与 Phase 2 语音（DeepSeek 在线 ASR/TTS、圆球四态）；
  gaiacpp 是默认内核，Pi 保留为可选；`/browser`、`/self`、`/agent` 仍是占位

不要把“未来阶段”的功能提前硬编码成已实现状态。

## 2. 不可破坏的约束

1. **不要 fork、patch 或修改 Pi / gaiacpp 源码**。升级时项目必须能直接替换版本；gaiacpp 是默认内核，Pi RPC 路径保留为可选内核，不要删除。
2. **不要新增设置页、侧栏、路由或多窗口**。保持单对话框 + 斜杠命令。
3. **不要让应用命令进入模型**。`/help`、`/config`、`/new` 等由应用自己执行，不能作为 prompt 发给内核；gaiacpp 模式下未开放的命令必须明确提示“gaiacpp 内核不支持”，不能转成普通 prompt。
4. **不要把 API Key 写进配置文件、日志、对话或 Git**。只用 Windows 凭据管理器。
5. **不要在托盘不可用时隐藏窗口**。托盘注册失败就最小化到任务栏，不能把窗口“弄丢”。
6. **不要在 release 构建开启 WebView2 远程调试端口**。只允许 `#[cfg(debug_assertions)]`。
7. **不要读取浏览器 Cookie、密码或自动填充内容**；浏览器能力只操作独立自动化 profile。
8. **不要加本地/系统 TTS 作为在线语音失败的回退**；语音只走 DeepSeek 在线接口。
9. **gaiacpp 默认手动审批，自动模式由用户显式开启**：`gaiacpp.approvalMode` 默认 `manual`；始终不传 `--full-access` / `--yolo` / `--dangerously-skip-permissions`。`manual` 模式下 `needs_confirmation` 必须显示真实审批卡片（允许一次 / 拒绝 / 本会话始终允许），不能自动同意，也不能悬空等待 15 分钟（宿主 5 分钟超时后发送 `timeout` 拒绝）；用户通过 `/approval auto` 或标题栏审批标签显式切到 `auto` 后，宿主自动回执 `allow` 并记录 `approval_resolved(reason=auto)`，切回 `manual` 立即恢复逐次审批。
10. **两种内核不能在同一会话混用**：`core` 只允许 `"pi"` 或 `"gaiacpp"`，切换用 `/core pi|gaiacpp`（宿主停止旧进程、更新配置并启动新内核；`/reload` 只重启当前内核；`/core` 无参数查看当前内核）；gaiacpp 不调用 Pi 的 `get_messages`，前端只持久化显示历史，并在 sidecar 每轮请求中把 user/assistant 文本按完整轮次（`turns` + `turns_complete`）回传以启用整段会话摘要压缩（不含工具/思考/审批细节），同时通过 `working_directory` / `allowed_paths` 下发 workspace 与专用临时目录（sidecar 不读取 `--cwd` / `--allow-dir`）；sidecar session ID 仅在进程内有效，不承诺内部状态跨应用重启。gaiacpp 的模型/provider/workspace/`GAIA_HOME` 使用独立配置与目录，不写入 Pi 的 `agent.*`，`GAIA_HOME` 指向 `<数据目录>/gaiacpp/home`，不污染 `~/.gaia`。

## 3. 技术栈与目录

- 前端：Preact 10、`@preact/signals`、Vite 7、TypeScript 5（strict）
- 宿主：Tauri 2.13、Rust（MSVC toolchain）、Tokio、serde、keyring、winreg
- 包管理：**npm**（不要引入 pnpm / yarn / bun lockfile）
- 数据：`%LOCALAPPDATA%\JianPi`；不可写时回退到 exe 同目录 `JianPiData`；可用 `JIANPI_HOME` 覆盖
- WebView2 数据：优先数据目录；中文路径失败时用 8.3 短路径 / `C:\Users\Public\JianPi\WebView` / 数据目录回退

关键文件：

| 路径 | 作用 |
| --- | --- |
| `src/App.tsx` | 单窗口、斜杠命令分发 |
| `src/agent.ts` | Pi / gaiacpp 事件 → UI、启动/会话/命令、gaiacpp 前端历史 |
| `src/voice.ts` | 语音录音（16 kHz WAV）、DeepSeek ASR/TTS 调用、自动朗读文本提取 |
| `src/store.ts` | signals 状态（含语音开关与圆球四态优先级） |
| `src/commands/` | 命令解析、注册表、测试 |
| `src/components/` | Header、Transcript、Composer、Orb、KeyPrompt |
| `src-tauri/src/runtime.rs` | Pi RPC 子进程、JSONL、事件 |
| `src-tauri/src/gaiacpp.rs` | gaiacpp daemon sidecar 子进程、loopback HTTP+SSE、审批/超时、取消、进程监督 |
| `src-tauri/src/voice.rs` | DeepSeek 在线 ASR/TTS 客户端、探针、语音配置状态 |
| `src-tauri/resources/gaiacpp.exe` | 内置 amd/gaia 官方 v0.28.2 release 的 gaiacpp Windows x64 单文件二进制（静态链接，无随附 DLL，`include_bytes!` 嵌入主程序，MIT） |
| `src-tauri/src/commands.rs` | Tauri 命令、密钥、CLI、窗口 |
| `src-tauri/src/tray.rs` | 原生 Win32 托盘 |
| `src-tauri/src/config.rs` | 配置、数据目录、原子保存 |
| `src-tauri/src/autostart.rs` | HKCU Run 开机自启 |
| `src-tauri/src/secrets.rs` | Windows Credential Manager |

## 4. 常用命令

在项目根目录、PowerShell 中执行：

```powershell
# 前端
npm run typecheck
npm test

# 开发（需 cargo 在 PATH）
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
npm run tauri dev

# Rust 检查
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml

# 每次修改后的编译验证：Tauri release 构建（可跳过 NSIS 打包）
$env:RUSTFLAGS = "--remap-path-prefix=${env:USERPROFILE}\.cargo=C:\cargo"
npm run tauri build -- --no-bundle

# 发布（含 NSIS、代码签名，并同步 release/）
# 必须先映射 Cargo 依赖源码路径，否则构建账户用户名会被嵌进 exe
$env:RUSTFLAGS = "--remap-path-prefix=${env:USERPROFILE}\.cargo=C:\cargo"
cargo clean --manifest-path src-tauri/Cargo.toml --release
npm run release
```

发布产物：

- `src-tauri/target/release/jian-pi.exe`（签名后同步到 `release/jian-pi.exe`）
- `src-tauri/target/release/bundle/nsis/JianPi_0.1.0_x64-setup.exe`（签名后同步到 `release/`）
- 单独执行 `npm run tauri build` 时，Tauri 打包后会还原未签名的独立主程序；需要已签名主程序时必须用 `npm run release`

**发布构建必须做路径重映射**：Rust 依赖会把编译时的源码绝对路径写进 exe（如 panic 位置），直接发布会泄露构建账户的 Windows 用户名。`RUSTFLAGS` 仅对当前 PowerShell 会话有效，若已有其他 flags 用空格追加，不要覆盖；`C:\cargo` 只是写入二进制的通用前缀，不需要真实存在。改完 `RUSTFLAGS` 后用 `cargo clean --release` 确保依赖重新编译；`npm run release` 及其打包、签名步骤会继承该环境变量。仅 `strip` 不能去掉这些字符串，发布时也不要用 `npm run tauri build` 替代 `npm run release`。

**每次修改后的编译验证必须包含 Tauri release 构建**：按上面的命令执行 `npm run tauri build -- --no-bundle`，成功生成 `src-tauri/target/release/jian-pi.exe` 才算验证通过；仅 `cargo check` / `cargo test` 不算。NSIS 打包可以不做，只有正式发布时才执行 `npm run release`。构建产物若因 DSH 沙箱继承 Low 完整性，需用 `icacls src-tauri\target\release\jian-pi.exe /setintegritylevel M` 恢复 Medium；同步到 `release/` 的产物同样处理。

发布后确认 `release/jian-pi.exe` 不再包含 `${env:USERPROFILE}\.cargo`，且包含替换后的 `C:\cargo\registry\src`；安装包必须由重新构建后的主程序生成。

在 DSH 受控子进程中开发时，应用可能无法写 `%LOCALAPPDATA%`，需要：

```powershell
$env:JIANPI_HOME = "$PWD\.data"
$env:JIANPI_WEBVIEW_DIR = "$PWD\.data\webview"
npm run tauri dev
```

## 5. Windows / 本机环境注意

- 系统：Windows 10.0.26300，200% DPI，2880×1800 物理分辨率
- Rust：MSVC 1.100.1；VS Build Tools 2022 已安装；`cargo` 不一定在 PATH
- Pi：全局 `%APPDATA%\npm\pi.cmd`（1.10.0）
- 包镜像：`src-tauri/.cargo/config.toml` 使用 rsproxy；不要随意删除
- 前端端口固定 5173；启动前若被占用，先结束监听进程
- `dist/`、`node_modules/`、`src-tauri/target/`、`.data/`、`.scratch/` 都是本地产物，不要提交
- DSH 的 workspace 会给文件打 Low 完整性标签；`release.mjs` 会把发布产物设为 Medium 完整性并解除 `Zone.Identifier`，应用解压/复用内置 gaiacpp 时也会把托管 exe 设为 Medium，避免 gaiacpp 的 Git Bash 在 Low 令牌下因 MSYS2 命名空间冲突而启动失败（`NtCreateDirectoryObject ... 0xC0000022`）；`npm run tauri dev` 通过 `scripts/tauri.mjs` 在启动前把 `target/debug` 设为 Medium，应用启动检测到 Low 时会在对话中提示；用 `--no-bundle` 构建出的 `src-tauri/target/release/jian-pi.exe` 若为 Low，需用 `icacls ... /setintegritylevel M` 恢复 Medium

**DPI / 窗口尺寸**：Tauri 的 `set_size` 在本机高 DPI 下不可靠。窗口尺寸由前端上报 `devicePixelRatio`，Rust 命令 `ui_set_scale` 用 Win32 设置外框。不要删除或绕过这条链路。

**托盘**：`src-tauri/src/tray.rs` 是原生 Win32 `Shell_NotifyIcon`。注册结果写入 `TRAY_READY`：
- `TRAY_READY == true`：`×` 隐藏到托盘，`–` 最小化
- `TRAY_READY == false`：`×` 和 `–` 都必须最小化到任务栏

`Shell_NotifyIcon` 受 Windows UIPI 完整性限制：Medium 进程无法注册到 High 完整性
的 Explorer，`GetLastError() == 5`。不要试图静默提权或绕过；`tray_status` 会返回
`appIntegrity` / `shellIntegrity` / `reason`，前端据此提示用户“以管理员运行或重启
Explorer 为标准用户”。Windows 11 新托盘图标默认在 `^` 溢出区；这是系统行为，不是 bug。

## 6. 内核协议约定

### Pi RPC

- 启动：`pi --mode rpc --agent-dir <root>/agent --session-dir <root>/sessions --session-id <id> --name JianPi`
- 协议是**严格 JSONL**，只能按 `\n` 切分；每行去掉尾部 `\r`
- **不要用 `readline`**：Pi 文本里可能出现 U+2028/U+2029
- 单行上限 8 MB；超长要报错并停止
- 请求带 `id`，响应按 `id` 匹配；不要按顺序假设
- 命令：`prompt`、`steer`、`follow_up`、`abort`、`clear_queue`、`new_session`、`get_state`、`get_messages`、`get_available_models`、`set_model`、`set_thinking_level`、`get_commands`、`bash`、`compact`、`export_html` 等
- 忙碌时发送消息要使用 `streamingBehavior: "steer" | "followUp"`，不要并发乱发
- `extension_ui_request` 目前自动取消；做审批卡片时要回复 `{ type: "extension_ui_response", id, ... }`
- 启动时从 keyring 注入 `DEEPSEEK_API_KEY` / `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` / `OPENROUTER_API_KEY` / `GEMINI_API_KEY` / `OPENCODE_API_KEY`；不要把 key 写到命令行参数
- OpenCode Zen（`opencode`）与 OpenCode Go（`opencode-go`）在 Pi 里共用 `OPENCODE_API_KEY`，两个 `/key` 入口都存到 keyring 的 `provider/opencode`，后设置的覆盖先设置的
- `pi_cli_run` 必须显式传 `--agent-dir <root>/agent`，否则 Pi 会去写默认 `~/.pi` 并失败

修改 Pi 协议相关代码后，至少验证一次真实的 `agent_start` + `get_state` + 一条命令响应。

### gaiacpp daemon sidecar（HTTP+SSE）

- 启动：宿主直接启动 `gaiacpp --host 127.0.0.1 --port <随机空闲端口> --cwd <gaiacpp.workspace 或 <root>/workspace> --base-url <.../v1> -m <model> --native-tools always --ctx-size <N> --max-tokens <N> --allow-dir <root>/gaiacpp/tmp`；`gaiacpp.effort` 默认 `high`，非空时加 `--effort <word>`（用于 sidecar 默认值）。sidecar 模式不可传 stdio 专用 `--api-key-env`，provider key 必须由宿主设置到子进程环境 `GAIA_API_KEY`。baseUrl 必须以 `/v1` 结尾；始终不传 `--full-access` / `--yolo` / `--dangerously-skip-permissions`
- 认证与绑定：sidecar 只能 bind `127.0.0.1`，端口启动时由 OS 分配；宿主生成随机 token 并通过 `GAIA_GAIA_SIDECAR_TOKEN` 子进程环境传入，token 只存运行时内存，不进入参数/配置/日志；provider key 通过 `GAIA_API_KEY` 子进程环境传入，sidecar 模式不可使用 `--api-key-env`。HTTP 客户端拒绝重定向，路由使用固定 loopback 地址，不受代理环境影响；启动必须通过 `/health` 与 `/v1/gaia/version` 探测并校验二进制版本/API contract
- 请求：`POST /v1/gaia/query`，每轮新 UUID `run_id`，复用进程内 UUID `session_id`；宿主通常把前端提供的 user/assistant 正文组织为完整轮次 `turns`，同时发送 `context: []` 与 `turns_complete: true`（无法分组时回退为 `context`），并传入 `reasoning:true` 与逐轮 `reasoning_effort`；SSE 的 `data:` JSON 映射为统一 `agent:gaiacpp-event`。每行上限 8 MiB；`: keepalive`/未知 SSE 行忽略，要求每个请求有 `final` 或 `error` 终结事件
- 控制：运行中 `POST .../{run_id}/followup` 支持 steer/follow，`.../cancel` 中止；审批通过 `.../{run_id}/tool_decision` 回执，审批事件的 run_id 必须与当前 run 一致。宿主保留 5 分钟人工审批超时、auto 显式允许、最终事件/退出清理；每条审批记录关联 run_id
- 会话：`/new` 生成新 session_id；不调用 Pi `get_messages`，也不重放工具操作。前端只持久化当前对话的展示历史，每轮将其中的 user/assistant 正文按完整轮次（`turns` + `turns_complete: true`，`context: []`）提交以启用整段会话摘要压缩；思考、审批、工具调用与结果不发送。重启后前端显示历史可恢复，sidecar 内部 session 状态不跨进程重启恢复；当前只有这一份显示历史，没有多会话索引
- 兼容桥：OpenCode `x-opencode-session` 代理与 `web_search` 搜索桥随 gaiacpp 子进程生命周期创建/释放；API Key 只注入子进程环境
- 环境变量：`GAIA_HOME=<root>/gaiacpp/home`、`GAIA_RESEND_REASONING=1`、`GAIA_REASONING_BUDGET=32768`，并把 `TEMP` / `TMP` / `TMPDIR` 指向 `<root>/gaiacpp/tmp`（启动前自动创建，配合 `--allow-dir` 让 bash/脚本可写临时目录）；只通过子进程环境注入对应 provider 的 API Key，不进入命令行/配置/日志
- 二进制：`gaiacpp.binary` → `JIANPI_GAIACPP_BIN` → 内置解压/托管路径 `<root>/runtime/gaiacpp/<managedVersion>/gaiacpp.exe` → PATH；内置的官方 v0.28.2 单文件二进制在首次使用时从主程序解压到托管路径（设为 Medium 完整性），并清理旧版本地补丁构建遗留的同目录 DLL；启动前执行 `--version` 校验 `gaiacpp.managedVersion`。官方 v0.28.2 的 sidecar 已应用 `--native-tools always` 并支持 `GAIA_RESEND_REASONING=1`；旧配置 v3 中仍使用内置默认 `managedVersion: "0.28.0"` 且 `binary` 为空的会在加载时一次性迁移为 `0.28.2`（配置 v4），自定义 `binary` 或显式固定的版本不覆盖。内置二进制的哈希、来源与许可证见 `src-tauri/resources/README.md`
- provider：`deepseek`（`https://api.deepseek.com/v1`）、`opencode-go`（`https://opencode.ai/inference/go/openai/v1`）、`opencode`（`https://opencode.ai/inference/openai/v1`）；后两者复用凭据 `provider/opencode`（`OPENCODE_API_KEY`），默认模型 `deepseek-v4.1-flash`。gaiacpp 没有自定义 header 参数，OpenCode 必需的 `x-opencode-session` 由宿主本地 127.0.0.1 代理注入并转发流式响应；代理不记录 Authorization/Key
- 审批：`gaiacpp.approvalMode` 默认 `manual`，宿主记录待审批 `confirm_id`，用户回执或 5 分钟超时后发送 `tool_decision` 并发 `approval_resolved`；`final`/`error`/进程退出/停止时清理剩余审批。`/approval auto`（或标题栏审批标签）把模式写回配置并立即自动允许当前待审批项，之后新的 `needs_confirmation` 直接回执 `allow`、发 `approval_resolved(reason=auto)`；`/approval manual` 切回逐次审批。`/approval` 属于 gaiacpp 开放命令，Pi 下说明仅 gaiacpp 可用
- `web_search`：gaiacpp 的 `web_search` 默认只请求 DuckDuckGo HTML，连接失败时不会自动回退；宿主在专用回环地址 `127.66.66.66` 启动本地搜索桥，通过子进程环境 `GAIA_WEB_SEARCH_URL` 与 `GAIA_WEB_ALLOWED_HOSTS` 注入（已有的 ALLOWED_HOSTS 保留）；宿主环境已显式设置非空 `GAIA_WEB_SEARCH_URL` 时不启动搜索桥。搜索桥随 gaiacpp 进程启停。代理优先级：`webSearch.proxy`（由 `/proxy` 设置：空值自动检测、`direct` 强制直连、HTTP(S) URL 指定代理）→ 自动检测时的 `JIANPI_WEBSEARCH_PROXY`（`direct`/`off`/`none` 强制直连）→ `HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY` → Windows 系统代理；有代理时所有出站搜索只走该 HTTP(S) 代理（先经代理转发 DuckDuckGo HTML，失败再经代理用 Bing），无代理时直连 Bing 并转成 DuckDuckGo HTML；不支持 SOCKS，代理 URL 不能内嵌账号密码或带路径
- `/proxy`：`/proxy` 或 `/proxy status` 查看当前配置、生效代理及搜索桥状态；`/proxy <url>`（如 `/proxy 127.0.0.1:7897` 或 `/proxy http://127.0.0.1:7897`）设置 HTTP(S) 代理并立即更新运行中的搜索桥（无需重启 gaiacpp）；`/proxy direct` 强制直连；`/proxy auto` 恢复自动检测。gaiacpp 未运行或处于 Pi 内核时只保存配置，待 gaiacpp 启动/重载后生效。对应宿主命令 `websearch_proxy_get` / `websearch_proxy_set`
- 模型：切换 query `"/model <id>"`，列举 `"/model"`；仅在切换成功的 `final` 后写回 `gaiacpp.model`
- 只开放命令：普通对话、`/new`、`/abort`、`/provider`、`/approval`、`/proxy`、`/model`、`/models`、`/key`、`/voice`、`/core`、`/reload`、`/clear`、`/help`、`/quit`、`/doctor`；其余显示“gaiacpp 内核不支持”
- 真实 gaiacpp 冒烟不进入默认测试：设置 `JIANPI_GAIACPP_REAL_SMOKE=1`（以及可用二进制和 DeepSeek Key）后运行 `cargo test --manifest-path src-tauri/Cargo.toml real_gaiacpp_smoke -- --nocapture`

### 语音（Phase 2，宿主侧能力，两种内核通用）

- 只走 DeepSeek 在线接口：`POST https://api.deepseek.com/v1/tools/asr`（multipart `file`，16-bit PCM WAV 或 Ogg Opus，≤8 MiB / 120 秒，返回 `{text,durationMs}`）与 `POST /v1/tools/tts`（JSON `{text,voice_id:"stella"|"tide",format:"wav",filter_markdown:true}`，≤10000 字符，返回 WAV）；不得回退本地/系统 TTS
- Key 复用 `provider/deepseek`（或环境变量 `DEEPSEEK_API_KEY`），不写入配置/日志；`reqwest` 未启用 `json`/`multipart` feature，JSON 手写序列化、multipart 手拼 boundary
- 配置 `voice: {enabled:false, autoSpeak:true, voice:"stella", baseUrl:"https://api.deepseek.com"}`；命令 `/voice [on|off|auto on|off|voice stella|tide|test|say <text>]`，`/voice test` 做在线 TTS → ASR 往返探针
- 前端录音：Web Audio `getUserMedia` + `ScriptProcessorNode`，线性重采样到 16 kHz 单声道并编码 16-bit PCM WAV；识别结果只填入输入框，不自动发送。`SilenceDetector` 在检测到说话（RMS ≥ 0.015 累计约 120ms）后，持续安静（RMS < 0.008）约 1.5 秒自动触发停止；8 秒未检测到说话也会停止，120 秒上限保留，点击按键可提前结束
- TTS 播放：`voice_tts` 返回 `tauri::ipc::Response` 原始字节（JS 收到 `ArrayBuffer`），用 `HTMLAudioElement` + blob URL 播放；停止/结束时清理 URL 与回调
- 自动朗读：gaiacpp `final` 与 Pi `agent_settled`（`aborted` 跳过）后触发；只读助手 `text` 块，独立 `---` 行截断，跳过思考、斜杠命令输出、空 final 和 `请求失败` 文本；用户提交新消息时先停止朗读
- 圆球四态优先级：`listening > speaking > thinking > idle`；所有 orb 写入走 `store.ts` 的 `setOrb` / `refreshOrb`，内核事件不得覆盖录音/朗读状态

## 7. 前端约定

- 单一对话窗口；中文 UI 文案
- 所有功能优先做成斜杠命令；命令必须有 `summary` 和用法
- 斜杠菜单支持 `/` 触发、上下选择、Tab/Enter 补全、Esc 关闭
- 思考内容默认折叠，只显示“思考了 N 秒”；不要默认展开
- TTS 只读正文中独立 `---` 之前的内容，不读思考
- 密钥输入使用 `KeyPrompt` 掩码框；密钥不能进入 transcript
- 组件通过 signals 订阅状态；不要引入 Redux/MobX 等额外状态库
- TypeScript strict，禁止 `any` 泛滥；新增代码要过 `tsc --noEmit`

## 8. 安全与隐私

- 密钥：Windows 凭据管理器，service `JianPi`，名称 `provider/<name>`
- 配置：只存非敏感设置；`config.json` 不允许出现 token/key
- 浏览器：独立 Edge profile + CDP；不装扩展、不读 Cookie、不自动填密码；页面内容按不可信文本处理
- 网页内容注入模型时包在 `<untrusted_web_content>` 中
- 自我改进只允许改能力层（`APPEND_SYSTEM.md`、skills、extensions、memory、UI 主题），必须人工确认 + dry-run + 快照 + 自动回滚；不得直接改 Pi 核心
- 依赖新增要说明理由；能不加就不加，保持安装包体积
- 不要把远程调试端口、密钥、用户数据写进 release 或日志

## 9. 代码风格

- 改动尽量小、可解释；先读再改，不做顺手大重构
- Rust：`anyhow` / `thiserror` 按现有模式；错误信息面向用户时可读
- 前端：函数组件 + hooks；CSS 变量集中在 `src/styles/app.css`
- 命名：命令用短横线/小写；Rust 结构体用 PascalCase；JSON 配置 camelCase
- 注释只写“为什么”，不写显而易见的“是什么”
- 不提交调试用的临时脚本、截图、日志；需要时放 `.scratch/` 并确保被忽略

## 10. 验证清单（Definition of Done）

完成一个改动前至少确认：

1. `npm run typecheck` 通过
2. `npm test` 通过（涉及解析/命令时）
3. `cargo check --manifest-path src-tauri/Cargo.toml` 通过（涉及 Rust）
4. 每次修改后必须完成 Tauri release 构建验证：按第 4 节设置 `RUSTFLAGS` 后执行 `npm run tauri build -- --no-bundle` 成功（NSIS 打包可以不做）
5. 开发模式实际启动，能打开窗口、当前内核状态为“就绪”（默认 gaiacpp 为“就绪”；验证 Pi 时切到 Pi）
6. 改动的命令/按钮实际点过或调用过，而不是只看编译通过
7. 涉及发布时，`npm run release` 成功并记录安装包大小
8. 行为/命令/限制变化时同步更新 `README.md`；架构或协作规则变化时同步本文件
9. 最终回复说明：改了什么、验证了什么、还有什么没验证

## 11. 分阶段范围

- **Phase 0/1（当前基础）**：Tauri 壳、Pi RPC、单窗口、斜杠命令、托盘/单实例/自启、密钥、配置、发布
- **Phase 1.5（默认内核已切换）**：以 amd/gaia 的 C++17 `gaiacpp`（loopback HTTP+SSE sidecar）为默认内核，内置官方 v0.28.2 单文件二进制（daemon 支持显式 `--native-tools` 与 `GAIA_RESEND_REASONING`）；宿主直接启动 sidecar，不依赖外部 GAIA daemon；Pi RPC 路径保留为可选内核，不删除。详细计划与验收记录见 `docs/gaiacpp-adapter-plan.md`
- **Phase 2（已完成）**：DeepSeek 在线 ASR/TTS（`/v1/tools/asr`、`/v1/tools/tts`）、圆球四态（idle/listening/thinking/speaking）、`/voice` 语音开关/音色/自动朗读/探针；不做本地/系统 TTS 回退
- **Phase 3**：独立 Edge 自动化（CDP、profile、页面快照、截图、人工接管）与对电脑的操作（屏幕截图、鼠标/键盘输入、窗口与应用控制）
- **Phase 4**：自我改进（guardian/memory/self、提案、diff、应用、回滚）
- **Phase 5**：多 Agent Hub、外部 CLI 适配、MCP 管理
- **Phase 6**：加固、文档、安装包优化

不要在执行 Phase 3 时顺手重写 Phase 4 的自我改进层；按阶段提交。

## 12. Git 规则

- 分支：`main` 保持可运行；大改动用 `feat/...`、`fix/...`
- 提交信息：Conventional Commits，例如 `feat(voice): add DeepSeek TTS probe`
- 必须提交：源码、`package-lock.json`、`Cargo.lock`、文档、图标
- 不提交：`release/*.exe`、`JianPiData/`、`.data/`、`dist/`、`target/`、日志、密钥
- 不要改写已推送历史，除非用户明确要求
- 提交前检查 `git status` 和 `git diff --stat`，确认没有生成物或敏感文件

## 13. Agent 行为规则

- 先读相关文件，再动手；不基于猜测编码
- 遇到失败先查日志/进程/路径，不要盲目重试或另起方案
- 一次只推进一个明确目标；多步骤任务用 todo 清单
- 不请求沙箱升级；被拒绝就换安全做法
- 不留下临时产物；交付前清理 `.scratch/`、测试数据、临时任务
- 不确定方向时先问一个简洁问题，不要连续追问
- 最终回复先给结论，再给验证结果和未完成项
