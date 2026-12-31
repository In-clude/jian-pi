# 简 Pi（JianPi）

[English](README.en.md) | 简体中文

**项目目标：轻量化的个人电脑助手。**

本仓库代码采用 [MIT 许可证](LICENSE)。内置的 `gaiacpp.exe` 等第三方组件保留各自原许可证（见 `src-tauri/resources/gaiacpp-LICENSE.md`）。

基于 Pi / gaiacpp 双可选内核 + Tauri 2 + Preact 构建，当前完成 **Phase 0 / Phase 1**、**Phase 1.5** 的 gaiacpp 适配与 **Phase 2** 语音；**gaiacpp 是默认内核**（内置 v0.28.2 二进制），Pi 仍保留为可选内核。

![简 Pi 界面一览：Phase 1 单对话框、Release 构建、斜杠命令菜单、API Key 掩码输入、托盘不可用提示](docs/screenshots/overview.png)

## 已完成

- Tauri 2 单窗口（无系统标题栏）+ Preact 单对话框
- 圆球状态组件、思考折叠组件、工具卡片
- 助手回复 Markdown 渲染（GFM 表格/代码块/列表，链接用系统浏览器打开）
- Pi RPC 子进程接入：`pi --mode rpc`、会话持久化、模型/思考/会话/压缩/中止/插话
- gaiacpp 默认内核：内置 amd/gaia 官方 v0.28.2 release 的 gaiacpp Windows x64 单文件二进制（静态链接，无随附 DLL），并在首次启动解压到数据目录；宿主直接以 `--host 127.0.0.1 --port <随机端口>` 启动带随机 bearer token 的 HTTP+SSE sidecar（仅 loopback，token 不写配置/日志）；provider key 通过 `GAIA_API_KEY` 环境变量注入（sidecar 模式不可使用 stdio 专用的 `--api-key-env`），通过 sidecar 查询接入 DeepSeek 与 OpenCode Go（`/provider opencode-go`，宿主本地模型代理注入 OpenCode 必需的 `x-opencode-session` 头）；流式正文、工具卡片、真实审批卡片（允许一次 / 拒绝 / 本次会话始终允许，5 分钟超时自动拒绝）、`/approval manual|auto` 手动/自动审批模式切换、专用临时目录（`<数据目录>/gaiacpp/tmp`，bash/脚本可写）、中止、模型切换、`/new`、以用户/助手文本上下文实现跨应用重启恢复（每轮以 `turns` + `turns_complete` 提交完整轮次以启用 gaiacpp 整段会话摘要压缩，并下发 `working_directory` / `allowed_paths`，确保工具只工作在配置的 workspace 与专用临时目录）、逐轮思考等级与思考流、`/steer` / `/follow` 插话
- gaiacpp `web_search`：宿主在 `127.66.66.66` 上启动本地搜索桥，再通过 `GAIA_WEB_SEARCH_URL` / `GAIA_WEB_ALLOWED_HOSTS` 接入（有 DeepSeek Key 时优先用 DeepSeek 搜索 API；gaiacpp 在连接失败时不会回退到 Tavily/Brave/SearXNG）。检测到 HTTP(S) 代理时，经代理优先转发 DuckDuckGo HTML（1.5 秒/次节流；被 DuckDuckGo 人机验证拦过之后冷却 60 秒起、逐次翻倍，冷却期间不再请求它）；DuckDuckGo 不可用或没配代理时，中文查询先查 360 搜索、英文查询先查 Bing，再互相兜底，并把结果生成 gaiacpp 认识的 DuckDuckGo HTML。返回前会核对结果标题/摘要/URL 是否命中查询词：与查询无关的结果（例如搜天气却返回 Twitch、搜“北京 天气 今天”只返回泛化的北京百科）会被丢弃，所有上游都没有相关结果时返回搜索失败而不是 `status: success` 的垃圾结果；`/proxy` 可查看/设置代理（立即生效）
- 斜杠命令系统：`/` 菜单只显示当前内核支持的命令（Pi 内核下补齐显示 Pi 内置命令，gaiacpp 下隐藏不支持的 Pi/占位命令）、模糊过滤、键盘选择、`/help`
- Phase 2 语音（DeepSeek 在线 ASR/TTS，只走 DeepSeek，不回退本地/系统 TTS）：麦克风录音（Web Audio 采集，16 kHz 单声道 16-bit PCM WAV，单次 ≤120 秒；检测到说话后静音约 1.5 秒自动停止，8 秒未检测到语音也会停止，点击按键可提前结束）、`/voice on|off` 开关、`/voice auto on|off` 自动朗读、`/voice voice stella|tide` 音色、`/voice test` 在线 TTS → ASR 往返探针、`/voice say <文本>` 朗读测试；助手回复自动朗读（只读正文，跳过思考块，独立 `---` 行之后不读）；圆球四态联动 `idle / listening / thinking / speaking`
- 已接入命令：`/help`、`/clear`、`/config`、`/set`、`/doctor`、`/core`、`/provider`、`/approval`、`/proxy`、`/model`、`/models`、`/thinking`、`/new`、`/abort`、`/steer`、`/follow`、`/bash`、`/compact`、`/commands`、`/reload`、`/autostart`、`/key`（掩码输入）、`/voice`、`/pkg`、`/mcp`、`/login`、`/quit`
- Pi 内核内置命令（仅 Pi 内核显示）：`/resume [序号|id]`（列出/切换历史会话）、`/session`（会话信息与统计）、`/name [name]`（会话名称）、`/export [path]`、`/copy`、`/clone`、`/fork [序号]`、`/tree`；`/settings`、`/scoped-models`、`/logout`、`/llama`、`/import`、`/share`、`/bug`、`/trust`、`/hotkeys`、`/changelog` 也列在菜单里，但目前只提示去 Pi 终端使用
- 输入框支持粘贴图片（Ctrl+V）：图片以缩略图显示在输入框上方，可逐张移除；发送时随消息一起提交并显示在对话中。Pi 内核通过 RPC `images` 字段直接传给模型（模型需支持视觉）；gaiacpp 内核的 sidecar 不接受内联图片，宿主把图片写到 `<数据目录>/gaiacpp/tmp/attachments/`（位于每轮 `allowed_paths` 内）并把路径附在消息末尾，由模型用 `analyze_image` 工具读取
- 托盘图标（原生 Win32 Shell_NotifyIcon）+ 关窗隐藏 + 单实例 + 开机自启（默认关，`/autostart on` 开启）
- 密钥存 Windows 凭据管理器，启动时注入 `DEEPSEEK_API_KEY` / `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` / `OPENROUTER_API_KEY` / `GEMINI_API_KEY` / `OPENCODE_API_KEY`
- 真实网络验收（2026-12-29，官方 v0.28.2）：真实 DeepSeek（`deepseek-flash`）与 OpenCode Go（`deepseek-v4.1-flash`）分别通过 3 项环境变量门控验收——多轮长程与整段会话摘要压缩（第 3 轮触发 `Summarized 2 earlier turns`，压缩后仍能回忆起第一轮编号）、429 限流重试（本地回环代理在真实 provider 链路上注入两次 429 + `Retry-After: 0`，gaiacpp 重试后拿回真实回答）、真实 `file_write` 审批全链路（允许一次 / 拒绝 / 宿主超时 / 显式 auto / 本会话始终允许及后续免审批）。详见 [`docs/gaiacpp-adapter-plan.md`](docs/gaiacpp-adapter-plan.md)
- 测试：50 个前端单元测试通过；50 个 Rust 单元 / 假子进程集成测试通过（含 5 个语音配置 / 本地 mock 接口测试与 17 个 `web_search` 搜索桥测试；另含 3 个默认跳过的真实网络验收测试，设置 `JIANPI_GAIACPP_REAL_ACCEPTANCE=1` 后运行）；`cargo check` / `cargo build` 通过

## 未完成（按计划）

Phase 3：独立自动化 Edge（CDP、专用 profile、`/browser`）；对电脑的操作（屏幕截图、鼠标/键盘输入、窗口与应用控制）
Phase 4：自我改进（guardian/memory/self、干跑、回滚）
Phase 5：多 Agent Hub、`/agent`、MCP
Phase 6：加固、NSIS 打包、文档

## 开发

```powershell
npm install
npm run tauri dev
```

每次修改后的编译验证必须包含一次 Tauri release 构建（可跳过 NSIS 打包）：

```powershell
$env:RUSTFLAGS = "--remap-path-prefix=${env:USERPROFILE}\.cargo=C:\cargo"
npm run tauri build -- --no-bundle
```

仅 `cargo check` / `cargo test` 不等于 release 构建通过；完整发布（NSIS 打包、签名并同步 `release/`）仍使用 `npm run release`。构建产物若为 Low 完整性，用 `icacls src-tauri\target\release\jian-pi.exe /setintegritylevel M` 恢复 Medium（同步到 `release/` 的产物同样处理）。

> `npm run tauri dev` 会先把 `src-tauri/target/debug` 设为 Medium 完整性，让新构建的 debug 版继承该标签，避免在 DSH 工作区里构建时 `jian-pi.exe` 变成 Low 完整性而导致 gaiacpp 的 Git Bash 无法启动；若进程仍以 Low 运行，启动时会在对话中提示。

> 在 DSH 的受控子进程中运行时，应用进程可能无法写 `%LOCALAPPDATA%` 与 HKCU Run。
> 开发时用工作区目录隔离：

```powershell
$env:JIANPI_HOME = "$PWD\.data"
$env:JIANPI_WEBVIEW_DIR = "$PWD\.data\webview"
npm run tauri dev
```

正常从桌面/开始菜单启动时不需要这些环境变量。

### 上游 gaiacpp 源码工作树（仅开发/提 PR 用）

需要分析或修改 gaiacpp 源码、向 amd/gaia 提交补丁时，使用被 Git 忽略的独立 fork 克隆
`.upstream/gaia`（`origin` 指向 `In-clude/gaia`，`upstream` 指向 `amd/gaia`，已配置只含构建所需
目录的 sparse checkout）。它不属于简 Pi 的发布源码，简 Pi 仍只接入官方 release 二进制。
初始化、稀疏目录范围、拉取上游和推送 PR 的步骤见 [`docs/upstream-gaiacpp.md`](docs/upstream-gaiacpp.md)。

## 快捷键与常用命令

- `/`：命令菜单；`↑/↓` 选择，`Enter` 执行/补全，`Esc` 关闭
- `/key <provider>`：设置 API Key（掩码输入，保存到凭据管理器并重启当前内核）。可用 `deepseek`、`openai`、`anthropic`、`openrouter`、`gemini`、`opencode`、`opencode-go`
  - OpenCode Zen（`opencode`）与 OpenCode Go（`opencode-go`）在 Pi 中共用 `OPENCODE_API_KEY`，两个入口保存的是同一份凭据 `provider/opencode`，后设置的会覆盖先设置的
  - gaiacpp 同样复用这份凭据：`/key opencode-go` 后执行 `/provider opencode-go`（或 `/model opencode-go/deepseek-v4.1-flash`）即可使用 OpenCode Go 订阅
  - OpenCode Go 订阅 Key 要选 `opencode-go/...` 下的模型（如 `/model opencode-go/deepseek-v4.1-flash`）；`opencode/...` 是 Zen 按余额计费，余额为空时会报 402
- `/model`、`/thinking`、`/new`、`/compact`、`/abort`
- `/core`、`/core pi`、`/core gaiacpp`：查看或切换内核。`/core pi|gaiacpp` 会保存 `core`、停止旧内核并启动目标内核，两边会话历史相互隔离，未完成的运行随旧内核停止；当前已是目标内核时只提示，需要重启请用 `/reload`
- `/model`、`/thinking` 成功后会写回配置（`agent.defaultProvider` / `agent.defaultModel` / `agent.thinking`），重启应用或 `/new` 时自动重新应用
- `/new` 会清空当前显示并新建会话，同时沿用已保存的模型与思考等级
- `/doctor`：查看数据目录、Pi / gaiacpp 路径、当前内核运行状态与配置
- `/autostart`：查看开机自启状态；`/autostart on` 开启（默认关闭），`/autostart off` 关闭
- `/voice`：查看语音状态与用法
  - `/voice on` / `/voice off`：语音总开关（麦克风按钮 + 助手回复自动朗读），默认关闭
  - `/voice auto on|off`：只切换自动朗读
  - `/voice voice stella|tide`：TTS 音色（stella 女声默认，tide 男声）
  - `/voice test`：DeepSeek 在线 TTS → ASR 往返探针（会产生极少量费用）
  - `/voice say <文本>`：用 DeepSeek TTS 朗读一段文字
  - 语音 Key 复用 `/key deepseek`（`provider/deepseek`）；点击麦克风按钮开始录音，说完后安静约 1.5 秒自动停止并识别（点击按键可提前结束；8 秒没有说话也会停止），识别结果填入输入框，不自动发送

## 内核 gaiacpp（默认）

默认 `core` 为 `"gaiacpp"`；主程序内置 [amd/gaia](https://github.com/amd/gaia) 官方 v0.28.2 release 的 Windows x64 单文件二进制（`src-tauri/resources/gaiacpp.exe`，MIT，静态链接、无随附 DLL），首次启动解压到 `<数据目录>/runtime/gaiacpp/0.28.2/`；从旧版本地补丁构建升级时会清理同目录遗留的 DLL。哈希与来源见 `src-tauri/resources/README.md`。配置示例：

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

- 二进制优先级：`gaiacpp.binary` → 环境变量 `JIANPI_GAIACPP_BIN` → 内置解压/托管路径 `<数据目录>/runtime/gaiacpp/<managedVersion>/gaiacpp.exe` → `PATH`；启动前用 `--version` 校验 `managedVersion`
- 启动参数：`--host 127.0.0.1 --port <随机端口> --cwd <workspace> --base-url <.../v1> -m <model> --native-tools always --ctx-size <N> --max-tokens <N> --allow-dir <root>/gaiacpp/tmp`（默认追加 `--effort high`；把 `effort` 设为空字符串则不传）。provider key 只通过子进程环境 `GAIA_API_KEY` 注入。官方 v0.28.2 的 sidecar 应用 `--native-tools always`：向模型发送原生 `tools`，并使用 `reasoning_content` 回传（`GAIA_RESEND_REASONING=1`）；旧版 v0.28.0 的 daemon 会忽略 `--native-tools` 而退回文本 JSON 工具协议。HTTP API 使用仅传给子进程的随机 bearer token；客户端关闭重定向并只访问固定 loopback endpoint，不走外部代理。始终不传 `--full-access` / `--yolo` / `--dangerously-skip-permissions`，工具仍受 workspace 与专用临时目录约束。gaiacpp 子进程的 `TEMP` / `TMP` / `TMPDIR` 指向 `<root>/gaiacpp/tmp`，bash/脚本可正常使用临时目录
- 审批模式：`gaiacpp.approvalMode` 默认 `manual`，每次 `needs_confirmation` 都显示审批卡片；用 `/approval auto` 或点击标题栏“审批：手动”切换为 `auto` 后，宿主自动回执 `allow` 并在对话中记录“已自动允许（自动模式）”，尚未处理的审批也会立即自动允许。`/approval manual` 或再次点击标题栏标签即可切回逐次手动确认；自动模式不需要重启内核
- 密钥仍存 Windows 凭据管理器：先用 `/key deepseek` 设置（或设置环境变量 `DEEPSEEK_API_KEY`），只注入子进程环境；`GAIA_HOME` 固定在 `<数据目录>/gaiacpp/home`，不读写 `~/.gaia`
- `web_search`：gaiacpp 默认只请求 DuckDuckGo 的 HTML 接口，而该接口在部分网络不可达，且连接失败时不会触发内置的 Tavily/Brave/SearXNG 回退。宿主会启动只监听 `127.66.66.66` 的本地搜索桥：有代理时先经代理请求 DuckDuckGo HTML（html / lite）；它被限流/不可用或没配代理时，中文查询查 360 搜索、英文查询查 Bing（`https://cn.bing.com/search` 失败再试 `https://www.bing.com/search`），并把结果转成 gaiacpp 能解析的 DuckDuckGo HTML。如果设置了 DeepSeek Key（`/key deepseek` 或环境变量 `DEEPSEEK_API_KEY`，与对话模型、语音共用），搜索桥会**先用 DeepSeek 的搜索接口**（`POST https://api.deepseek.com/v1/tools/search`，返回结构化结果，按成功请求计费）——它不受 DuckDuckGo 限流影响；没有 Key、请求失败或没有结果时再走上面的链路。子进程会收到 `GAIA_WEB_SEARCH_URL=http://127.66.66.66:<随机端口>/html/`，宿主把该地址并入 `GAIA_WEB_ALLOWED_HOSTS`（已有的值保留）。如果宿主进程环境里已经显式设置了非空的 `GAIA_WEB_SEARCH_URL`，则尊重该设置、不启动搜索桥。搜索桥随 gaiacpp 进程启停，停止/重载 gaiacpp 时自动关闭
- `web_search` 走代理：用 `/proxy` 查看/设置，保存到 `webSearch.proxy`。优先级为：`/proxy` 保存的配置（`direct` 强制直连，HTTP(S) URL 为指定代理）→ 空值时自动检测 `JIANPI_WEBSEARCH_PROXY`（URL 或 `direct`/`off`/`none`）→ `HTTPS_PROXY` / `HTTP_PROXY` / `ALL_PROXY`（含小写）→ Windows“Internet 设置”的系统代理（`ProxyEnable` + `ProxyServer`，支持 `https=...;http=...` 按协议列表）。检测到代理时所有出站搜索请求只走该 HTTP(S) 代理（不直连）：先经代理请求 DuckDuckGo HTML（html / lite），被限流或没有相关结果时再经代理查 360（中文优先）或 Bing；没有代理时全部直连：中文查 360、英文查 Bing（不尝试通常不可达的 DuckDuckGo）。只支持 HTTP(S) 代理，不支持 SOCKS；代理 URL 不能内嵌账号密码或带路径。`/proxy` 修改代理会立即更新正在运行的搜索桥，不需要重启 gaiacpp
- `/proxy [status|auto|direct|<url>]`：查看或设置 gaiacpp `web_search` 的代理。`/proxy`（或 `/proxy status`）显示当前配置、生效代理及搜索桥是否正在使用代理；`/proxy <url>` 设置 HTTP(S) 代理（如 `/proxy 127.0.0.1:7897` 或 `/proxy http://127.0.0.1:7897`），立即生效并持久化；`/proxy direct` 强制直连；`/proxy auto` 恢复自动检测。未运行 gaiacpp 或处于 Pi 内核时只保存配置，待 gaiacpp 启动/重载后生效
- `baseUrl` 必须以 `/v1` 结尾；`effort` 默认 `high`，通过 `/thinking <level>` 保存并在下一轮生效，也可修改配置显式清空以不传 `reasoning_effort`
- gaiacpp 模式开放：普通对话、`/new`、`/abort`、`/steer`、`/follow`、`/thinking`、`/provider`、`/approval`、`/proxy`、`/model`、`/models`、`/key`、`/core`、`/reload`、`/clear`、`/help`、`/quit`、`/doctor`、`/voice`；斜杠菜单只列出这些已开放命令，手动输入其余命令仍会提示“gaiacpp 内核不支持”。切换内核用 `/core pi|gaiacpp`（`/core` 查看当前内核，两步都可省略参数写法 `/core status`）：宿主停止旧内核、写入 `core` 并启动目标内核；`/reload` 只重启当前内核。旧的 `/set core ...`（仅 Pi 内核可用）+ `/reload` 方式仍然有效；v1 旧配置会自动迁移到 gaiacpp 默认值
- `/provider`：查看/切换 gaiacpp provider；`/provider opencode-go` 使用 `https://opencode.ai/inference/go/openai/v1` 与默认模型 `deepseek-v4.1-flash`，`/provider opencode-go deepseek-v4-pro` 可指定模型；`/model opencode-go/<id>` 等价于切 provider + 模型（会重启 gaiacpp 并重置上下文）。gaiacpp 不原生支持自定义 header，宿主为 OpenCode（Go / Zen）启动 127.0.0.1 临时代理，转发请求并注入 `x-opencode-session`，不记录 Authorization/Key
- `/model <id>` 在当前 provider 内发送 `"/model <id>"` 并在成功后写回 `gaiacpp.model`；`/model`（或 `/models`）发送 `"/model"` 列举。中断用 `/abort`；`/steer` / `/follow` 通过 sidecar 对当前 `run_id` 追加消息
- sidecar 每轮由宿主提交文本上下文（仅 user/assistant 正文，不含思考/工具细节），前端历史恢复后下一轮可继续使用上下文；sidecar 自身 session 只在本次进程生命周期内存在，应用重启会创建新 session
- 真实 gaiacpp 冒烟需显式开启，不进入默认测试：

```powershell
$env:JIANPI_GAIACPP_BIN = "D:\path\to\gaiacpp.exe"
$env:JIANPI_GAIACPP_REAL_SMOKE = "1"
cargo test --manifest-path src-tauri/Cargo.toml real_gaiacpp_smoke -- --nocapture
```

本地 OpenAI 兼容 mock 可用 `JIANPI_GAIACPP_SMOKE_BASE_URL` / `JIANPI_GAIACPP_SMOKE_MODEL` 覆盖地址和模型；不要把真实 Key 发到不可信的 mock 服务。

真实多轮长程验收同样默认不跑（需要已保存的 `provider/deepseek` 或 `provider/opencode` 真实凭据与网络）：

```powershell
$env:JIANPI_GAIACPP_REAL_ACCEPTANCE = "1"
$env:JIANPI_HOME = "src-tauri\target\gaiacpp-accept"
cargo test --manifest-path src-tauri/Cargo.toml real_gaiacpp_acceptance -- --nocapture --test-threads=1
```

可选：`JIANPI_GAIACPP_SMOKE_PROVIDER=opencode-go` 切到 OpenCode Go，`JIANPI_GAIACPP_SMOKE_MODEL` 指定模型，`JIANPI_GAIACPP_ACCEPTANCE_EFFORT` 覆盖思考等级。数据目录请放在非隐藏路径（如上面的 `target` 目录）：gaiacpp 对位于点开头隐藏目录的 workspace 不提供“始终允许”，会让 always 审批用例失败。

## 目录

- `src/`：Preact 前端（单对话框）
- `src-tauri/`：Rust 宿主、Pi RPC / gaiacpp HTTP+SSE sidecar 客户端、配置、托盘
- `agent-seed/`：后续能力层种子（尚未接入）
- `docs/`：后续文档

- `–`：最小化到任务栏
- `×`：隐藏到托盘；如果托盘图标注册失败，会自动退化为最小化，不会让窗口消失
- 右上角电源按钮：彻底退出简 Pi，同时结束 Pi 核心子进程，不驻留托盘
- Windows 11 的新托盘图标默认放在右下角 `^` 溢出区，点开 `^` 后可把“简 Pi”拖到任务栏固定
- 托盘图标：左键显示窗口，右键菜单可“显示简 Pi / 退出”

## 构建产物

- 发布程序：`src-tauri/target/release/jian-pi.exe`、`release/jian-pi.exe`（32.08 MiB，33,642,776 字节，内含 gaiacpp 官方 v0.28.2 单文件二进制，需系统 WebView2）
- 安装包：`src-tauri/target/release/bundle/nsis/JianPi_0.1.0_x64-setup.exe`、`release/JianPi_0.1.0_x64-setup.exe`（8.70 MiB，9,127,520 字节）
- 仓库内副本：`release/jian-pi.exe`、`release/JianPi_0.1.0_x64-setup.exe`（均用本地开发证书 `JianPi Local Signing` 签名并设为 Medium 完整性）

## 代码签名

发布构建使用 `npm run release`：先执行 `tauri build`，再签名 Tauri 打包后还原的独立主程序，并把已签名的主程序与安装包同步到 `release/`。构建阶段通过 `bundle.windows.signCommand` 调用 `scripts/sign-windows.ps1`，为打进安装包的主程序、NSIS 安装包、卸载程序及打包用插件添加 SHA-256 Authenticode 签名。签名依赖 Windows SDK 的 `signtool.exe`（自动查找，也可用 `JIANPI_SIGNTOOL_PATH` 指定）。

> Tauri 2.13 打包后会把 `target/release/jian-pi.exe` 还原成未签名版本，所以单独执行 `npm run tauri build` 时只有安装包处于已签名状态；发布请用 `npm run release`。

本地开发证书位于当前用户证书存储 `Cert:\CurrentUser\My`（`CN=JianPi Local Signing`），私钥不可导出，也不会进入仓库。新机器首次构建前执行一次：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\new-jianpi-dev-cert.ps1
npm run release
```

这是自签名证书，不受 Windows 信任；其他机器打开仍会显示“未知发布者”，不能消除 SmartScreen 提示。正式分发需安装 CA 签发的代码签名证书（含私钥），并设置 `JIANPI_SIGN_THUMBPRINT` 为当前用户或本机个人证书存储中的 SHA-1 指纹；非自签名证书默认使用 `http://timestamp.digicert.com` 时间戳，可用 `JIANPI_SIGN_TIMESTAMP_URL` 覆盖。没有可用证书时构建会直接失败。

## 绿色版

直接运行 `release/jian-pi.exe`。如果 exe 同目录已经存在带 `config.json` 的 `JianPiData`，会优先继续
使用这个绿色版目录；否则首次启动优先使用 `%LOCALAPPDATA%\JianPi`。启动时会真的写一个探针文件确认
目录可写（只看“目录存在”会误判），不可写就自动回退到 exe 同目录的 `JianPiData`（配置、会话、日志、
WebView 缓存都在这里），不会静默退出。

如果仍然打不开，请看 `%TEMP%\jianpi-startup.log`，或把 exe 放到有写权限的目录再试。

## 已知限制

- Pi 未配置模型 Key 时，对话会返回 “No API key found”；先 `/key deepseek`。
- gaiacpp 已随主程序内置，无需另装；Pi 内核仍使用已安装的 Pi（`pi.cmd` / `pi.exe`），Pi 的自动下载运行时尚未实现。
- sidecar 接入当前基于 gaiacpp v0.28.2 官方二进制（API contract 2.27）；宿主自行通过随机回环端口启动，不依赖外部 GAIA daemon。宿主仅从前端持久化文本构造上下文；工具调用/结果不重放，sidecar 会话状态（含摘要与始终允许授权）不跨应用重启。真实多轮长程、摘要压缩、429 重试与审批全链路已用真实 DeepSeek 与 OpenCode Go 通过环境变量门控验收（429 由本地回环代理注入到真实 provider 链路；桌面 UI 点击级验收未纳入自动化）；摘要压缩预算依赖 `--ctx-size`，过小时会退化为丢弃最旧轮次。
- 语音只走 DeepSeek 在线接口（`POST /v1/tools/asr`、`POST /v1/tools/tts`），不会回退到本地/系统 TTS；单次录音上限 120 秒、8 MiB，TTS 单次上限 10000 字符；`/voice` 在 Pi 与 gaiacpp 两种内核下都可用（宿主侧能力）。
- gaiacpp 的 `web_search` 依赖宿主本地搜索桥：设置了 DeepSeek Key 时先走 DeepSeek 搜索 API（`/v1/tools/search`，按成功请求计费）；否则没有代理时直连 Bing 的网页 HTML（不是官方搜索 API）；有代理时先经代理访问 DuckDuckGo HTML，失败再经代理查 Bing。Bing 页面结构变化时可能返回空结果/`HTTP 502`；只支持 HTTP(S) 代理，不支持 SOCKS，代理 URL 不能内嵌账号密码；`/proxy` 只能在 gaiacpp 的 web_search 搜索桥上生效，不影响其他内核或工具的网络请求。
- `/browser`、`/self`、`/agent` 仅为占位，后续阶段实现。
- 在 DSH 的受控子进程中启动时，应用进程会被限制写入 `%LOCALAPPDATA%` 和 HKCU Run，此时会自动
  回退到 exe 同目录的 `JianPiData`；从桌面/开始菜单正常启动不需要。数据目录和 WebView 数据目录
  都会先实测写入，避免把 WebView2 指到写不了的位置（那会白屏后闪退）。
- 中文用户名下 WebView2 数据目录优先使用 8.3 短路径，其次 `C:\Users\Public\JianPi\WebView`，
  最后回退到数据目录。
- 如果 Explorer/任务栏以管理员（High 完整性）运行，而简 Pi 以普通权限（Medium）运行，
  Windows UIPI 会拒绝托盘注册；应用会明确提示，并让 `×` 退化为最小化。以管理员运行简 Pi，
  或把 Explorer 重启为标准用户即可恢复托盘。
