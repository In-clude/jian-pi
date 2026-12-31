# Phase 1.5：gaiacpp 可选内核适配

状态：**2026-12-29 更新：默认内核 gaiacpp 已切换为 amd/gaia 官方 v0.28.2 release 的单文件二进制（不再内置本地补丁版）；宿主直启 loopback HTTP+SSE sidecar，API contract 2.27；真实 DeepSeek / OpenCode Go 多轮长程、摘要压缩、429 重试与审批全链路验收已通过（见文末）。**

当前实现：gaiacpp 已设为默认内核，内置官方 v0.28.2 单文件二进制；宿主直接启动 loopback HTTP+SSE sidecar，不依赖外部 GAIA daemon。本文按时间记录接入过程，下文带日期的 v0.28.0、`--stdio` 与本地补丁内容均为历史记录，不代表当前实现；当前行为以顶部状态和 [README](../README.md) 为准。

目标：为简 Pi 增加 [amd/gaia](https://github.com/amd/gaia) 的 C++17 agent core
`gaiacpp` 并完成验证，保留 Pi RPC 路径作为可选内核。

## Sidecar 实施方案（2026-12-22，v0.28.0 阶段）

用户选择由简 Pi 宿主直接启动 sidecar，不依赖外部 GAIA daemon；继续使用独立 `<root>/gaiacpp/home`、`workspace` 与临时目录。内置 gaiacpp v0.28.0 实测 API contract `2.27`。

- 启动：`--host 127.0.0.1 --port <随机空闲端口>`；随机 bearer token 仅通过 `GAIA_GAIA_SIDECAR_TOKEN` 子进程环境传入；provider key 通过 `GAIA_API_KEY` 环境传入（sidecar 模式拒绝 stdio 专用 `--api-key-env`）。宿主拒绝重定向，使用固定 loopback endpoint；启动探测 `/health` 与 `/v1/gaia/version` 并校验二进制版本。
- 查询：`POST /v1/gaia/query` + SSE；每轮使用 UUID `run_id`，进程内 session UUID；传入前端历史中 user/assistant 的文本块、`reasoning:true` 与 `reasoning_effort`；SSE `data:` events 映射原有 UI 事件，keepalive/comments 忽略，每行限制 8 MiB，必须遇到 `final` 或 `error` 结束。
- 控制：用 `/{run_id}/cancel` 中止、`/{run_id}/followup` 支持 `/steer` 和 `/follow`、`/{run_id}/tool_decision` 处理人工/自动审批；审批事件 run_id 要匹配活动轮次。保留宿主 5 分钟人工审批超时与手动审批默认值。
- 历史：前端恢复显示历史后，将纯 user/assistant 文本作为上下文重新提交；工具调用/结果、思考和审批信息不回传，不重放副作用。新应用进程新建 sidecar session，因此不承诺 sidecar 内部状态恢复。
- 兼容：保留 web_search 桥、OpenCode header 代理、GAIA_HOME/keyring/临时目录隔离；无外部请求转发到 sidecar 控制面。

截至此记录，TypeScript typecheck 已通过；前端 gaiacpp 命令门控旧测试仍需更新 `/steer`、`/follow`、`/thinking` 支持；Rust 测试进程此前残留占用 linker，安全清理未确认归属的进程被 auto mode 拒绝，release 构建尚未验证。**不得将此段视作验收通过。**

## 2026-12-22 Sidecar 迁移实施状态

原始 `--stdio` 实测和 2026-12-17 实现记录保留为历史基线；当前实现已按宿主直启 sidecar 迁移，旧的「当前只做 stdio、sidecar 后续备选」描述不再代表当前架构。

- 宿主直接启动内置 gaiacpp v0.28.0，使用随机 loopback 端口与随机 bearer token（通过子进程环境传递、不写配置或日志），探测 `/health`、`/v1/gaia/version`。
- 查询通过 HTTP+SSE，事件按 `data:` JSON 映射原 UI；每轮使用 UUID `run_id`，应用进程内 session UUID；宿主实现取消、follow-up、审批回执、5 分钟人工审批超时与进程树清理。
- 宿主每轮提交前端恢复/当前历史中的 user/assistant 文本上下文（不含思考/工具/审批细节）；sidecar session 内部状态不跨进程重启恢复。
- 内置 v0.28.0 sidecar `/health`、版本、单轮 query SSE 已实测；gaiacpp 专项 12 项、Rust 全量 41 项、前端 44 项均已通过。Tauri release 构建仍待本轮最终复核。
- 真实 DeepSeek/OpenCode 长程、多轮压缩、真实限流重试与真实审批验收仍未完成。

## 基线与依据（2026-12-17，v0.28.0 阶段）

- 上游：`amd/gaia`，MIT。`gaiacpp` 是 GAIA 的 C++ 原生 agent，不是只提供 loop 的库。
- 固定基线：`v0.28.0`（2026-12-10）的 `gaiacpp-windows-x64.exe`；升级版本前重新核对线协议。
- 文档：[gaiacpp 说明](https://github.com/amd/gaia/blob/main/docs/cpp/gaia-agent.mdx)、
  [wire protocols](https://github.com/amd/gaia/blob/main/docs/spec/gaiacpp-wire-protocol.mdx)
  （下文指 `--stdio` 一节）。
- 选它的原因：单个原生二进制（官方数据 Windows 约 11 MB）、不需要 Node/Python 运行时；
  自带 agent loop、工具、审批、MCP、skills、上下文压缩；MIT 允许以后按需嵌入或修改。
- 已知限制：`--stdio` 没有 steer/follow-up/`get_messages`，重启只靠 Pi 式的历史恢复不成立；
  运行时切换思考等级也没有对应控制。GAIA daemon 的 HTTP+SSE sidecar 有 follow-up，但接入面更大，
  本阶段只做 `--stdio`，sidecar 作为后续备选，不默默启用。

## 实测记录（2026-12-17）

环境：Windows x64，官方 `v0.28.0` Windows 二进制（`gaiacpp 0.28.0`）。
下载的 zip 与解压后的 exe 都匹配上游 `gaiacpp-SHA256SUMS.txt`：
zip `8fa892e5…c701a`、exe `5ba83ded…8d3f2`。密钥只通过子进程环境变量
`DEEPSEEK_API_KEY` 注入，没有写入命令行、配置或日志。测试模型为 `deepseek-flash`。

使用的启动参数：`--stdio --cwd <work> --base-url https://api.deepseek.com/v1
-m deepseek-flash --api-key-env DEEPSEEK_API_KEY --native-tools always
--ctx-size 131072 --max-tokens 8192`，并设 `GAIA_RESEND_REASONING=1`、
`GAIA_REASONING_BUDGET=32768`、独立的 `GAIA_HOME`。结果：

- `-p "只回复：OK" --output-format json`：exit 0，`status=success`，1 步，约 4.2 秒。
- `--stdio` 普通对话：收到 `status`、`token`、`final`，`final.answer="OK"`，约 1.8 秒。
- 读文件：`tool_call: file_read` → `tool_result` → `final`，2 步，回答 `GAIACPP_OK_123`。
- 审批允许：`needs_confirmation: file_write` → 发 `tool_decision: allow` → 文件生成且内容正确（约 3.7 秒）。
- 审批拒绝：发 `tool_decision: deny` → `final` 说明用户拒绝，目标文件不存在（约 4.2 秒）。
- 取消：`bash_execute` 的 `ping -n 30 127.0.0.1` 在 `tool_call` 后 1.5 秒发 `cancel`，
  约 3.6 秒收到 `final`（answer 为空），没有等满 30 秒。
- 负例：`--base-url https://api.deepseek.com`（不带 `/v1`）会请求
  `https://api.deepseek.com/api/v1/chat/completions` 并 HTTP 404；所以必须带 `/v1`。
- 对照：不设 `GAIA_RESEND_REASONING` 时，一次 `file_write` 工具往返仍成功；
  但 DeepSeek 文档要求带 tools 时回传历史 `reasoning_content`，长程多轮仍保留该项。

未覆盖：`deepseek-v4-pro`、`always` 审批、`clear_history`、`/model` 切换、长上下文压缩、
429/网络重试和 sidecar。stdout 全程只有 JSONL 协议事件；`--stdio` 单独测试时未设
`GAIA_STREAMING` 也能收到 `token` 事件。

## 实现记录（2026-12-17）

- Rust 独立模块 `src-tauri/src/gaiacpp.rs`：启动参数、`GAIA_HOME` 独立目录、密钥仅环境注入、8 MB 有界 JSONL 行读取、`status` 就绪握手、query 串行、并发 `cancel`、`needs_confirmation` 待审批表与 5 分钟宿主超时（发送 `timeout` 拒绝）、`final`/`error`/退出清理、超长行与异常退出落 Failed；`runtime.rs` 保留 Pi 实现并按 `core` 门面分发；`core` 可以在 Pi 模式下用 `/set core gaiacpp` 后 `/reload` 切换，gaiacpp 模式不开放 `/set`，切回 Pi 修改 `config.json` 后重启。
- 前端 `src/agent.ts` / `src/components/Transcript.tsx`：gaiacpp 事件映射、按工具名归并 `tool_call`/`tool_result`、审批卡片（允许一次 / 拒绝 / 本次会话始终允许，无 `always_scope` 时禁用始终允许）、`approval_resolved` 状态、`answer_check` 撤回重写、错误/退出收尾；gaiacpp 显示历史存 `localStorage`（`jianpi.gaiacpp.history.v1`），不调用 `get_messages`；gaiacpp 模式命令门控，其余命令显示“gaiacpp 内核不支持”。
- 配置：顶层 `core: "pi" | "gaiacpp"`（默认 `gaiacpp`；v1 旧配置里的 `pi` 一次性迁移），独立 `gaiacpp` 段（`binary`、`managedVersion`、`provider`、`model`、`baseUrl`、`workspace`、`ctxSize`、`maxTokens`、`effort`），不覆盖 Pi 的 `agent.sessionId` 等字段。`effort` 默认 `high`（配置 v3；旧空值迁移为 `high`，显式空字符串仍可关闭 `--effort`）。二进制优先级：`gaiacpp.binary` → `JIANPI_GAIACPP_BIN` → 内置/托管路径 `<root>/runtime/gaiacpp/<managedVersion>/gaiacpp.exe` → PATH；启动前 `--version` 校验。
- 测试：前端 25 个单元测试（新增 9 个 gaiacpp 事件/工具归并/审批/命令门控）；Rust 19 个测试（新增配置、启动参数、版本校验、内置二进制解压与版本探针、v1 默认内核迁移、OpenCode Go 预设/本地会话代理，以及假子进程覆盖流式/模型切换/`clear_history`/审批 allow|deny|always|timeout/取消/错误轮次/启动失败/启动超时/异常退出/超长行）；真实二进制冒烟由 `JIANPI_GAIACPP_REAL_SMOKE=1` 开启，已用官方 `gaiacpp-windows-x64.exe`（SHA-256 `5ba83ded…8d3f2`，14,466,048 字节）对 `JIANPI_GAIACPP_SMOKE_BASE_URL` 指向的本地 OpenAI 兼容 mock 验证 `GET /v1/models` + `POST /v1/chat/completions` 流式回答 `OK`，并确认写入的是 `<JIANPI_HOME>/gaiacpp/home`；真实 DeepSeek 多轮、真实文件写入审批拒绝/允许、429/网络重试仍未复跑。
- 开发模式实测：`npm run tauri dev` 默认 Pi 模式下窗口打开、状态“就绪 / Pi 核心已就绪”；切到 gaiacpp 模式后窗口显示“就绪 / gaiacpp 核心已就绪”，普通消息可流式显示；用真实 gaiacpp v0.28.0 + 本地 mock 模型触发 `file_write` 审批卡片：点“允许一次”后 `allowed.txt` 落盘且卡片变“已允许一次”，点“拒绝”后目标文件未创建且卡片显示“已拒绝”；审批期间 gaiacpp 进程工作集约 13.8 MB。该 UI 实测用的是本地 mock 模型，不是 DeepSeek。
- OpenCode Go 支持（2026-12-17）：新增 `/provider [deepseek|opencode-go|opencode] [model]`（并在 gaiacpp 下支持 `/model opencode-go/<id>` 切换 provider）；`opencode-go` 预设端点 `https://opencode.ai/inference/go/openai/v1`、默认模型 `deepseek-v4.1-flash`，复用凭据 `provider/opencode`（`OPENCODE_API_KEY`）；`opencode` 端点 `https://opencode.ai/inference/openai/v1`。gaiacpp v0.28.0 没有自定义 header 参数，宿主启动 127.0.0.1 临时 HTTP 代理注入必需的 `x-opencode-session` 并转发 SSE/分块响应。已用真实 gaiacpp + 本地 mock 验证代理转发时上游同时收到 `x-opencode-session` 与 `Authorization`；并用已保存的 OpenCode 凭据对真实 OpenCode Go 完成一轮“只回复：OK”冒烟（约 7 秒，未输出或记录密钥）。
- OpenCode Go 界面实测：全新数据目录启动签名后的 `release/jian-pi.exe`，在界面执行 `/provider opencode-go` 后 gaiacpp 重启并显示“就绪 / gaiacpp 核心已就绪”；`config.json` 写入 `provider=opencode-go`、`model=deepseek-v4.1-flash`、`baseUrl=https://opencode.ai/inference/go/openai/v1`；随后在界面发送“只回复：OK”收到真实回答 `OK`，未记录或输出密钥。
- 默认思考强度（2026-12-17）：`gaiacpp.effort` 默认从空改为 `high`（配置 v3；v1/v2 旧配置中的空 effort 迁移为 `high`，v3 中显式清空仍表示不传 `--effort`）。真实 gaiacpp + OpenCode Go 在默认 `--effort high` 下完成一轮“只回复：OK”冒烟成功。
- 思考词数提示（2026-12-18）：gaiacpp v0.28.0 的 `--stdio` 不输出思考正文（`token.delta` 已去掉 `<think>`，`status` 只在 `phase: "reasoning"` 时给出 `words` 词数，按空白分词）。前端把该词数渲染为对话里的“思考中… N 词”瞬时块，收到 `token` / `tool_call` / `tool_result` / `needs_confirmation` 或 `final` / `error` 后移除，不写入显示历史；Pi 内核的 `thinking_delta` 折叠正文路径不变。
- 分发与默认内核（2026-12-17 用户要求更新）：`src-tauri/resources/gaiacpp.exe`（v0.28.0，SHA-256 `5ba83ded…8d3f2`，MIT）通过 `include_bytes!` 编进 `jian-pi.exe`，首次使用解压到 `<数据目录>/runtime/gaiacpp/0.28.0/gaiacpp.exe`；仍可用配置/环境变量覆盖。`core` 默认改为 `gaiacpp`，Pi 保留为可选内核；真实 DeepSeek 端到端验收仍待有 Key 的环境复跑。
- 内置后验证：开发模式在全新数据目录、配置未写 `core` 且未设置 `JIANPI_GAIACPP_BIN` 时，gaiacpp 自动从内置二进制解压（SHA-256 与内置一致）并以默认内核进入“就绪”，本地 mock 下消息流式返回 `OK`；`npm run release` 已重新签名构建：加入 OpenCode Go 会话代理与默认 `effort=high` 后 `release/jian-pi.exe` 27.96 MiB、安装包 7.53 MiB，发布程序已确认无构建账户 `.cargo` 路径且包含 `C:\cargo\registry\src`。

## 工作项

### 1. 验证尖刺（已完成，2026-12-17）

- 用 `v0.28.0` 的 Windows 二进制手动跑 `gaiacpp --stdio`，确认：
  - 通过 `--base-url` + `--api-key-env` 接 DeepSeek（OpenAI 兼容 `/chat/completions`）可用；
    官方只点名 Lemonade/Fireworks，DeepSeek 属于待验证项。先试 `--native-tools always`，
    不行再试 `never`（文本 JSON 工具协议），并显式给 `--ctx-size`。
  - 真实模型下能产生 `token`、`tool_call`、`tool_result`、`final`，每个 query 恰好一个终结事件。
  - `needs_confirmation` → `gaia_control: tool_decision` 的 allow / deny / always 往返；
    `gaia_control: cancel`、`clear_history` 生效。
  - 密钥只从环境变量注入（沿用凭据管理器 → 子进程环境），不出现在命令行、日志或配置里。
- 把结论（包括失败样例）补进本文件。**DeepSeek 工具调用或 stdio 协议不通就停止，不进入工作项 2。**

### 2. 宿主适配层

- 在 Rust 宿主中新增独立的 gaiacpp runtime 模块，保留现有 Pi 实现；用配置项
  `core = "pi" | "gaiacpp"` 选择，默认 `gaiacpp`。两种内核不能在同一会话里混用。
- 启动参数：`--stdio --cwd <workspace>`、`--base-url https://api.deepseek.com/v1`
  （必须以 `/v1` 结尾，否则会被改写成 `/api/v1`）、`--api-key-env`、`--ctx-size`、
  `--native-tools always`（`auto` 对未知的 DeepSeek 模型会退回文本 JSON 工具协议）；
  设 `GAIA_RESEND_REASONING=1`、`GAIA_REASONING_BUDGET=32768` 和独立的 `GAIA_HOME`；
  不默认使用 `--full-access` / `--yolo` / `--dangerously-skip-permissions`；
  用 `--allow-dir <root>/gaiacpp/tmp` 并重定向 `TEMP` / `TMP` / `TMPDIR` 给 bash/脚本提供专用临时目录。
- `gaiacpp` 路径与版本可配置并校验；安装包体积和分发方式（随包 / 首个托管二进制）在实现阶段
  根据实测决定。`GAIA_HOME` 指到简 Pi 数据目录下的独立子目录，避免污染用户已有的 `~/.gaia`。
- 复用并改造 [runtime.rs](../src-tauri/src/runtime.rs) 的进程监督和 JSONL 行长限制；协议从
  “请求 id 匹配响应”改成“一次 query 的事件流”，并发取消与 query 串行要分别处理。

### 3. 协议映射

| 简 Pi 操作 | gaiacpp `--stdio` |
| --- | --- |
| 发送用户消息 | stdin：`{"gaia_query":"..."}` |
| 中止 | `{"gaia_control":"cancel"}` |
| 审批回执 | `{"gaia_control":"tool_decision","decision":"allow\|deny\|always","confirm_id":"..."}` |
| 新会话 | `{"gaia_control":"clear_history"}` |
| 流式正文 | `token` |
| 工具卡片 | `tool_call` / `tool_result` |
| 轮次结束 | `final` / `error`（同时清掉流式状态） |
| 切换模型 | query `"/model <id>"`；`"/model"` 列举（需实测模型 id） |

`needs_confirmation` 在默认 `manual` 模式下必须渲染成真实审批卡片（允许一次 / 拒绝 / 本次会话始终允许）；
不能让审批请求悬空等 15 分钟，也不能自动同意。用户显式通过 `/approval auto` 切到 `auto` 后，宿主会自动回执 `allow` 并记录 `approval_resolved(reason=auto)`；仍不接受不安全的启动参数。
恢复会话首版只恢复前端自己持久化的历史；
不要沿用 Pi 的 `get_messages` 路径。

### 4. 命令与配置

- gaiacpp 模式首版只开放：普通对话、`/new`、`/abort`、`/model`、`/models`、`/key`、`/reload`、
  `/clear`、`/help`、`/quit`、`/doctor`。其余命令在该模式下明确提示“gaiacpp 内核不支持”，
  不能把 `/steer`、`/thinking` 等转成普通 prompt 发给模型。
- 设置思考等级用启动参数 `--effort` / `GAIA_REASONING_EFFORT`（需重启）；不做运行中切换。
- 模型、provider、workspace 等配置写入独立字段，不能与 Pi 的 `agent.sessionId` 等互相覆盖。
- `README.md`、`AGENTS.md` 中“Pi 是不可修改内核”的约束在实现 gaiacpp 后要改成双内核描述；
  本阶段只加计划，不改这些约束。

### 5. 验证与验收

- 单元测试：gaiacpp 事件解析、工具卡片归并、审批状态、终止事件、进程退出 / 超时 / 超长行。
- 集成测试：假子进程覆盖协议与故障；真实 gaiacpp 冒烟由环境变量开启，不进入默认 `npm test`。
- 验收：DeepSeek 下真实一轮回答可流式显示；一次文件写入能走审批并被拒绝 / 允许；取消在限定时间内
  回到 idle；进程异常退出后 UI 收尾并说明原因；Pi 模式回归 `npm run typecheck`、`npm test`、
  `cargo check` 仍通过。
- 记录 gaiacpp 单文件大小、冷启动时间、典型任务内存，和 Pi 对比后再决定是否把默认内核切过去。

## 明确不在本阶段

- 不改 gaiacpp 上游源码，不做 Lemonade 模型管理、语音、浏览器、自我改进。
- 不删除 Pi RPC 路径，不自动把旧会话迁移到 gaiacpp。
- 不在默认路径启用无审批执行；不把 `--dangerously-skip-permissions` / `--full-access` / `--yolo` 暴露成启动参数或普通按钮；自动审批必须由用户显式切换 `/approval auto` 或标题栏审批标签开启。

## 停止条件

以下任一情况成立就保留 Pi 为默认内核并停下：DeepSeek 原生工具调用经上述参数仍不可用；
stdio 协议在 v0.28.0 的 Windows 二进制上不稳定；审批 / 取消无法可靠闭环；或接入后安装包与内存
收益明显低于 Pi 路径。

## 2026-12-24 内核升级：gaiacpp 0.28.2 本地补丁版

- 问题：v0.28.0 与 v0.28.2-rc12 的 daemon sidecar 不读取 `--native-tools`，退回文本 JSON 工具协议；设置 `reasoning_effort`（如 `high`）后，官方 DeepSeek 与 OpenCode Go 多步工具调用会漂移输出 DSML 原始标记，gaiacpp 当正文透传、工具不执行。完整分析与上游方案见 `docs/gaiacpp-daemon-native-tools.md`。
- 修复：本地基于 amd/gaia `bc029febf` 打补丁编译 `gaiacpp 0.28.2`，daemon 读取 `--native-tools auto|always|never` 并在每轮应用显式值；新增 `GAIA_RESEND_REASONING=0|1` 使原生工具调用轮次回传 `reasoning_content`。
- 内置（当时）：`src-tauri/resources/gaiacpp.exe`（12,327,936 字节，SHA-256 `8eb4a5ab…93356`）为动态链接构建，同时内置 `libssl-3-x64.dll`、`libcrypto-3-x64.dll`、`libz.dll` 及 OpenSSL/zlib 许可证；首次启动解压到 `<数据目录>/runtime/gaiacpp/0.28.2/` 并设为 Medium 完整性。2026-12-29 起已改为官方单文件二进制。
- 配置：内置默认 `gaiacpp.managedVersion` 升为 `0.28.2`，配置版本升为 v4；v3 及以前仍使用内置默认 `0.28.0` 且 `binary` 为空的配置一次性迁移到 `0.28.2`，自定义 `binary` 或显式固定的其它版本不覆盖。
- 验收：Rust 41 项测试通过（含解压内置 exe+DLL 并执行 `--version`）；真实 sidecar + 官方 DeepSeek `deepseek-flash` + `effort=high` 单步与多步巡检（此前必现泄漏的 prompt）全部原生 `tool_calls` 执行成功、无原始 DSML 输出；默认不传 `--native-tools` 时仍保持 `Auto` 旧行为。OpenCode Go 因 402 额度未复测。
- 构建验证（2026-12-24）：`npm run typecheck`、`npm test`（44 项）、`cargo check`、`cargo test`（41 项，含解压内置 exe+DLL 并 `--version`）通过；按 `RUSTFLAGS=--remap-path-prefix=<user>\.cargo=C:\cargo` 执行 `cargo clean --release` 后 `npm run release` 成功：`release/jian-pi.exe` 与 `src-tauri/target/release/jian-pi.exe` 32.46 MiB（34,040,088 字节，SHA-256 `e78c3456e8ca965399fc2f37dc85b1c4736897ca163e6193a580d690694443a1`），`release/JianPi_0.1.0_x64-setup.exe` 与 target NSIS 包 8.87 MiB（9,303,008 字节，SHA-256 `d1aeea8d9d2ba961ee2505dd7fe86676fbbac3ec6fa784f129df8c38186a97cc`）；四份产物 Authenticode 均为 `Valid`（本地开发证书 `CN=JianPi Local Signing`）、Medium 完整性，主程序含 `C:\cargo\registry\src` 且不含构建账户 `.cargo` 路径。用临时数据目录与旧版 v3 配置（`managedVersion: 0.28.0`）实际启动 `release/jian-pi.exe`：成功解压 `runtime/gaiacpp/0.28.2/gaiacpp.exe` 与 3 个 DLL，并拉起 sidecar（命令行含 `--native-tools always --effort high`）。

## 2026-12-29 内核切换：改用官方 v0.28.2 release 二进制

- 背景：用户相关 PR 已合并入 amd/gaia v0.28.2，官方 release 构建已包含 daemon sidecar 对 `--native-tools` 与 `GAIA_RESEND_REASONING` 的支持；简 Pi 不再使用本地补丁编译产物。
- 官方资产：`gaiacpp-windows-x64.exe`（release v0.28.2，2026-12-26 发布），SHA-256 `16fcc645554b4a63abae551ff7967625fcc4fd8232d05d3602a9a09bc4bdb719`，与官方 `gaiacpp-SHA256SUMS.txt` 一致；大小 17,927,168 字节。官方 zip 仅含 `gaiacpp.exe`、`LICENSE.md`、`THIRD_PARTY_NOTICES.md`，可执行文件静态链接、仅依赖系统 DLL。
- 内置文件：`src-tauri/resources/gaiacpp.exe` 替换为官方二进制；移除 `libssl-3-x64.dll`、`libcrypto-3-x64.dll`、`libz.dll` 及对应的 OpenSSL/zlib 许可证，保留官方 MIT 许可证并加入官方第三方声明。
- 宿主改动：`src-tauri/src/gaiacpp.rs` 去掉三个 DLL 的 `include_bytes!` 与解压逻辑；首次使用仍解压到 `<数据目录>/runtime/gaiacpp/0.28.2/gaiacpp.exe` 并设为 Medium 完整性，同时清理旧版本地补丁构建遗留在该目录的 3 个 DLL。配置版本与默认 `managedVersion: "0.28.2"` 不变。
- 二进制验证：官方 exe `--version` 输出 `gaiacpp 0.28.2`；最小 PATH 下可独立运行，导入表仅系统 DLL。直启 sidecar 探测 `/health` 正常，`/v1/gaia/version` 返回 `version: 0.28.2`、`apiVersion: 2.27`。
- 原生工具回归（本地 mock OpenAI 端点）：主请求携带 39 个 `tools`、`tool_choice` 与 `reasoning_effort: high`；流式原生 `tool_calls` 触发真实 `bash_execute`（`SIDE_DONE`），后续请求 assistant 消息带回 `tool_calls` 与 `reasoning_content`，工具结果按 `tool_call_id` 回传，最终 `final` 正常且无 DSML 泄漏。
- 测试验证（2026-12-29）：`npm run typecheck`、`npm test`（46 项）、`cargo check`、`cargo test`（45 项，含解压内置官方 exe、`--version` 校验与清理旧版遗留 DLL）全部通过。
- 发布验证（2026-12-29）：按 `RUSTFLAGS=--remap-path-prefix=<user>\.cargo=C:\cargo` 执行 `cargo clean --release` 后 `npm run release` 成功。`release/jian-pi.exe` 与 `src-tauri/target/release/jian-pi.exe` 32.03 MiB（33,581,336 字节，SHA-256 `a8d53994888bca8f86d7230e136b1514f9e2fae0ad4503c9121eaa50cde6665d`）；`release/JianPi_0.1.0_x64-setup.exe` 与 target NSIS 包 8.69 MiB（9,108,664 字节，SHA-256 `dccc326200bcf22104340024a5a3d8fca0f2e50009484925935a8d130730d36b`）。四份产物 Authenticode 均为 `Valid`（本地开发证书 `CN=JianPi Local Signing`）、Medium 完整性；主程序含 `C:\cargo\registry\src`、不含构建账户 `.cargo` 路径，且包含官方 gaiacpp exe 的完整字节。
- 实机验证：用临时 `JIANPI_HOME` 启动 `release/jian-pi.exe`（预先在托管目录放置旧 DLL 与旧尺寸 exe），成功替换为官方 `gaiacpp.exe`（SHA-256 `16fcc645…db719`）并清理 3 个旧 DLL；子进程以 `--native-tools always --effort high` 启动 sidecar，窗口状态显示“就绪 · gaiacpp 核心已就绪”。

## 2026-12-29 真实多轮长程验收（DeepSeek / OpenCode Go）

环境：Windows x64，官方 `gaiacpp 0.28.2`（API contract 2.27），真实凭据来自 Windows 凭据管理器 `provider/deepseek` 与 `provider/opencode`，未写入命令行、配置、日志或仓库。验收代码在 [`src-tauri/src/gaiacpp.rs`](../src-tauri/src/gaiacpp.rs) 的 `real_gaiacpp_acceptance_*` 三个测试中，默认跳过，设置 `JIANPI_GAIACPP_REAL_ACCEPTANCE=1` 才执行；数据目录使用非隐藏路径（`src-tauri/target/gaiacpp-accept-*`）。

```powershell
$env:JIANPI_GAIACPP_REAL_ACCEPTANCE = "1"
$env:JIANPI_HOME = "src-tauri\target\gaiacpp-accept-deepseek"
cargo test --manifest-path src-tauri/Cargo.toml real_gaiacpp_acceptance -- --nocapture --test-threads=1
# OpenCode Go：再加 $env:JIANPI_GAIACPP_SMOKE_PROVIDER = "opencode-go"，换一个 JIANPI_HOME
```

结果（同一套测试分别对两个 provider 各跑 3 项，全部通过）：

| 场景 | DeepSeek（`deepseek-flash`，默认 `effort=high`） | OpenCode Go（`deepseek-v4.1-flash`） |
| --- | --- | --- |
| 多轮长程 + 摘要压缩 | 第 3 轮触发 `Summarized 2 earlier turns …`（`history_cut.turns=2`，`tokens=8393`）；压缩后回答第一轮编号 `K7-ALPHA-3219` 正确 | 第 3 轮触发 `Summarized 2 earlier turns …`（`history_cut.turns=2`，`tokens=8380`）；压缩后回忆编号正确 |
| 429 限流重试 | 本地回环注入代理在真实 provider 链路前两次 `chat/completions` 返回 429 + `Retry-After: 0`；gaiacpp 打印 `retry 1/3`、`retry 2/3` 后由真实 provider 返回 `RETRY_OK` | 相同，`retry 1/3`、`retry 2/3` 后真实回答 `RETRY_OK` |
| 真实 `file_write` 审批全链路 | 允许一次（落盘 + `approval_resolved allow/user`）、拒绝（无文件 + `deny/user`）、宿主 5 秒超时（`timeout/timeout`，无文件）、显式 auto（`allow/auto`，落盘）、本会话始终允许（首次 `always/user` 且事件带 `always_scope`，同目录第二次写入不再出审批卡）全部通过 | 相同，全部通过 |

三项测试的验收口径：

- **多轮长程**：`--ctx-size 40960`、每轮约 20 KB 值班资料并回传前端 user/assistant 全文；检查确实出现 `phase=summarizing` 与 `Summarized …` + `history_cut`，再由后续提问验证摘要保留了第一轮的关键编号。
- **限流重试**：429 是本地回环代理注入的合成响应，但重试逻辑、真实 provider 请求与真实回答都经由官方 gaiacpp 与真实网络完成；不是真实账户被限流的事件。
- **审批全链路**：真实模型调用 `file_write`，宿主按手动/自动模式回执并校验文件副作用与 `approval_resolved` 事件；超时用 `Limits.approval_timeout = 5s` 缩短（默认仍为 5 分钟）；`always` 仅在非隐藏 workspace 且事件带 `always_scope` 时可用，隐藏目录（点开头路径）由 gaiacpp 安全策略拒绝提供始终允许。

验收过程中发现并修复的两个宿主集成缺口：

1. **工作目录与允许目录**：sidecar 在 daemon 模式下不读取启动参数 `--cwd` / `--allow-dir`（与 `--native-tools` 同类问题），最初 `file_write` 实际写到 `C:\Users\<用户名>`，且审批卡没有 `always_scope`。宿主改为每轮 query 显式发送 `working_directory=<gaiacpp.workspace>` 与 `allowed_paths=[<gaiacpp.workspace>, <root>/gaiacpp/tmp]`；修复后 sidecar 日志的 `folders` 为这两个目录、工具写入落在 workspace，审批卡才带 `always_scope`。
2. **整段会话摘要压缩**：只发送 `context` 时 sidecar 的 `historyCompaction=false`，不会生成会话摘要（超窗只丢弃最旧轮次，而宿主下一轮重发全文又把它覆盖，等于没有压缩）。宿主改为把前端 user/assistant 文本按“每个 user 开始一轮、后续 assistant 归入该轮”分组为 `turns` 并带 `turns_complete: true`，同时仍发送空 `context` 数组（sidecar 要求该字段存在）；摘要状态与始终允许授权只保存在 sidecar 进程内会话，不跨重启。

回归与限制：`npm run typecheck`、`npm test`（46 项）、`cargo check`、`cargo test`（49 项，其中 3 个真实验收默认跳过）通过；按 `RUSTFLAGS=--remap-path-prefix=<user>\.cargo=C:\cargo` 执行 `npm run tauri build -- --no-bundle` 成功生成 `src-tauri/target/release/jian-pi.exe`（33,580,544 字节，SHA-256 `18b950d8d0c2ddf4caee66253c722cd5f7c308aaf7e24cdd152124c50dcf4b10`，已设 Medium 完整性）。用该 release 程序以全新 `%LOCALAPPDATA%\JianPi` 实际启动：窗口显示“就绪 / gaiacpp 核心已就绪 / 审批：手动”，发送“只回复：UI_OK”后界面显示真实回复 `UI_OK`（临时数据目录随后清理）。未覆盖：真实账户限流（只用合成 429）、桌面 UI 审批卡片的点击级端到端复跑（审批事件/卡片映射由前端单测覆盖）、跨应用重启后的摘要/授权恢复。

## 2026-12-30 `/core` 内核切换与重新发布

- 功能：新增 `/core`（`/core pi|gaiacpp|status`）。宿主命令 `agent_switch_core` 保存 `core`、停止旧内核并启动目标内核，前端随后切换界面并恢复各自会话历史；`/core` 在两种内核下都可用。
- 命令菜单：修复斜杠菜单在 `Composer` 与 `SlashMenu` 两处截断为前 12 条的问题，Pi 模式展示全部 32 条命令；切回 gaiacpp 后按内核过滤，只展示 18 条开放命令，Pi 专属与占位命令隐藏。
- 验证：`npm run typecheck`、`npm test`（50 项）、`cargo check`、`cargo test`（50 项）通过；`npm run tauri build -- --no-bundle` 成功。开发模式隔离实例与发布版二进制实测 `/core status`、`/core pi`、`/core gaiacpp`：Pi/gaiacpp 内核均进入“就绪”，斜杠菜单分别为 32 / 18 条且方向键可到达最后一条，`config.json` 的 `core` 与子进程随切换正确变化。
- 发布验证（2026-12-30）：按 `RUSTFLAGS=--remap-path-prefix=<user>\.cargo=C:\cargo` 执行 `cargo clean --release` 后 `npm run release` 成功。`release/jian-pi.exe` 与 `src-tauri/target/release/jian-pi.exe` 32.08 MiB（33,642,776 字节，SHA-256 `c4064b2b2f2b34beada38d87650dfd4b3875814476a7be453920af88ff9ec90c`）；`release/JianPi_0.1.0_x64-setup.exe` 与 target NSIS 包 8.70 MiB（9,127,520 字节，SHA-256 `dfef8901f21dc2d8ee0ffee04dbcaec92e45bb9b9c65ec4d0394cf4496250b3a`）。四份产物 Authenticode 均为 `Valid`（本地开发证书 `CN=JianPi Local Signing`）、Medium 完整性、无 Zone.Identifier；主程序含 `C:\cargo\registry\src`、不含构建账户 `.cargo` 路径。

## 2026-12-31 v0.2.0 发布

- 版本范围：自 `v0.1.0` 以来 12 个提交——内置 gaiacpp 切换为 amd/gaia 官方 v0.28.2 单文件二进制并移除随附 OpenSSL/zlib DLL；`web_search` 有 DeepSeek Key 时优先走 DeepSeek 搜索 API；新增 `/core` 双内核切换与按内核过滤的斜杠命令菜单；输入框支持粘贴图片；Pi 内核补齐内置命令菜单；修正思考动画并同步文档。
- 测试：`npm run typecheck` 通过；`npm test` 51 项通过；`cargo test --manifest-path src-tauri/Cargo.toml` 55 项通过（测试进程受工作区 Low 完整性影响时，把 `TEMP/TMP` 指向工作区内可写的 `target/test-tmp` 后运行）。
- 发布验证（2026-12-31）：按 `RUSTFLAGS=--remap-path-prefix=<user>\.cargo=C:\cargo` 执行 `cargo clean --release` 后 `npm run release` 成功。`release/jian-pi.exe` 与 `src-tauri/target/release/jian-pi.exe` 32.29 MiB（33,859,864 字节，SHA-256 `cb35ea6a7064f86ff60f9010bedcd133b7cdb1c34f16c2a025bcff646925a5fe`）；`release/JianPi_0.2.0_x64-setup.exe` 与 target NSIS 包 8.74 MiB（9,160,984 字节，SHA-256 `d11f4875cb8454ee7d97feaac79f11338b46448728a3d279f2fc47ca2225d041`）。四份产物 Authenticode 均为 `Valid`（本地开发证书 `CN=JianPi Local Signing`）、Medium 完整性、无 Zone.Identifier；主程序含 `C:\cargo\registry\src`、不含构建账户 `.cargo` 路径。
- 发布版冒烟：使用隔离数据目录（全新 v4 `config.json`，手动审批、关闭自启）实际启动 `release/jian-pi.exe`，进程存活，成功解压内置 `gaiacpp.exe` 并输出 `gaiacpp 0.28.2`，sidecar 以仅回环 `--host 127.0.0.1 --port <随机端口>`、`--native-tools always --effort high` 启动；测试后进程与临时目录已清理。
- 远程发布：<https://github.com/In-clude/jian-pi/releases/tag/v0.2.0>。
