# gaiacpp daemon sidecar 显式 `nativeToolCalls` 支持方案

状态：**相关 PR 已合并入上游，随官方 v0.28.2 发布（2026-12-29 简 Pi 已切换为官方二进制）**。补丁由用户在 `amd/gaia` 工作树（基线 `bc029febf`）上完成，官方 v0.28.2 release 构建已包含 daemon sidecar 对显式 `--native-tools` 与 `GAIA_RESEND_REASONING` 的支持；简 Pi 不再内置本地编译产物及运行时 DLL。以下第 1–8 节保留提出方案时的原始分析，基线为 `v0.28.0` 与 `v0.28.2-rc12` 源码/二进制；本地实现与验证结果见第 10 节。

## 1. 背景

简 Pi 把内置 gaiacpp 当作宿主直启的 loopback HTTP+SSE sidecar（daemon 模式）使用，启动参数包含：

```text
--host 127.0.0.1 --port <随机端口> --cwd <workspace>
--base-url <OpenAI 兼容端点 /v1> -m <model>
--native-tools always --ctx-size 131072 --max-tokens 8192
--allow-dir <tmp> [--effort <level>]
```

实际行为与预期不一致：

- `--native-tools always` 在 daemon 模式下不生效，发往上游的 `/chat/completions` 请求没有顶层 `tools` / `tool_choice`；
- gaiacpp 退回文本 JSON 工具协议：工具定义写在系统提示里，模型在正文输出 `{"tool": "...", "tool_args": {...}}`，gaiacpp 再从正文解析并执行；
- 不设置思考等级时通常能正常工作；设置 `reasoning_effort`（如 `high`）后，官方 DeepSeek `deepseek-flash` 与 OpenCode Go `deepseek-v4.1-flash` 在多步工具任务中会漂移为模型原生的 DSML 工具调用标记；
- 由于请求没有声明 `tools`，DeepSeek / OpenCode Go 的 API 不会把 DSML 翻译成结构化 `tool_calls`，而是作为普通 `content` 返回；gaiacpp 的文本 JSON 解析器不认识 DSML，于是原始标记被当正文流式输出，工具不执行。
- 同一份 `gaiacpp.exe` 的 `-p` 模式会正常发送 44 个原生 `tools` 并收到原生 `tool_calls`，证明 agent 核心能力存在，缺失的是 daemon 模式的配置接线。

### 1.1 官方文档结论（v0.28.0）

- `docs/cpp/gaiacpp-reference.mdx`：
  - `--native-tools` 的适用模式是 **All**，文档定义为 interactive、`-p`、`--stdio`、`serve`、`--mcp`，**不含 daemon**；
  - "The daemon mode reads only `--host`, `--port`, `-m`, `--feature-tier`, `--ctx-size`, `--max-helpers`, `--skill-manifest`, `--skill-set`, `--config` and the `--no-*` feature flags."（不含 `--native-tools`，也不含 `--max-tokens`、`--effort`）。
- `docs/cpp/gaia-agent.mdx`：
  - daemon 的 agent 从 settings 文件只读角色键：`skillManifest`、`skillSet`、`disallowedTools`、`allowedTools`（外加实验性工具键），不读 `nativeToolCalls`；
  - 位于 daemon 之后时，`/query` 的 `reasoning_effort` 只决定该轮思考等级；
  - `auto` 模式下模型无 GAIA 模型卡、服务器又不声明工具能力时，走文本 JSON 工具协议，并提示可用 `--native-tools always` 覆盖。
- `docs/spec/gaiacpp-wire-protocol.mdx`：`/v1/gaia/query` 请求体没有 native tools 相关字段。

### 1.2 为什么 `Auto` 没有选中原生工具

`cpp/src/agent.cpp` 的 `Agent::autoNativeToolCalls()`（v0.28.0 约 L2606）：

1. 查 GAIA 内置模型表 `knownToolCalling(modelId)`；
2. 否则查模型服务器元数据 `lookupServerModel()`（Lemonade 目录 / `/models` 的 `tool-calling` 标签等）；
3. 仍无答案则尝试 llama.cpp 风格的 `/props`（`chat_template_caps.supports_tools`）；
4. 都没有答案时返回 `false`，保持文本协议并提示设置 `always`。

官方 DeepSeek `https://api.deepseek.com/v1` + `deepseek-flash`、OpenCode Go + `deepseek-v4.1-flash` 都不提供这三类信号，所以 `Auto` 安全地落到文本协议。而 daemon 不给外部宿主显式覆盖的入口。

### 1.3 实测证据

- `v0.28.0` 与 `v0.28.2-rc12` sidecar 带 `--native-tools always` 启动，抓包显示上游 POST body keys 为 `max_tokens, messages, model, reasoning_effort, stream, stream_options, temperature`，`toolsCount: 0`；
- rc12 `--debug` 每个 step 日志 `native_tool_calls: 0`；
- 传 `--max-tokens 8192`，上游实际是 `32768`，佐证 daemon 只应用了文档列出的小部分参数；
- rc12 用官方 DeepSeek `deepseek-flash` + `effort=high` 跑多步巡检任务：5 次模型调用、4 次文本 JSON 工具调用，`native_tool_calls` 全为 0；第 1 次响应正文已混入 DSML，第 2、5 次响应出现整段 DSML 泄漏，`token` 与 `final` 都带原始标记；
- 同一二进制 `-p` 模式 + `--native-tools always`：上游请求含 44 个顶层 `tools`、`tool_choice: auto`，响应为原生 `tool_calls`，日志 `native_tools=yes`；
- OpenCode Go 当时配额耗尽（HTTP 402）未能复跑多步，但 sidecar 抓包同样是文本 JSON 协议、无 `tools`，机制一致；
- `v0.28.2-rc12` 单步 `echo` 正常、多步 `high` 仍泄漏，说明 rc12 未修复。

## 2. 目标与非目标

### 目标

- daemon sidecar 在启动时接受显式 `nativeToolCalls` 策略（`auto | always | never`），并应用到该进程内每个聊天的每一轮模型请求。
- 不传时默认行为与现有版本完全一致：`fireworks.*` → `Always`，其它 → `Auto`。
- Agent UI 自身的自动选择行为不受影响。
- 改动限制在 daemon 外壳与 sidecar 选项传递；不改 `Agent::autoNativeToolCalls()` 的探测逻辑、工具注册、审批、SSE 事件格式。

### 非目标（第一版不做）

- 不要求 daemon 读取 settings 文件的 `nativeToolCalls`（可选，见 §3.4）。
- 不新增 per-query 覆盖字段（可选，见 §3.4）。
- 不处理 `--max-tokens`、`--effort` 等其它在 daemon 下被忽略的参数（`reasoning_effort` 逐轮字段已可用）。
- 不改变 GAIA 的模型目录或让 `Auto` 认识更多外部模型。

## 3. 改动设计

### 3.1 `cpp/agents/gaiacpp/sidecar.h`

`NativeToolCalls` 枚举与 `nativeToolCallsFromString()` 已在 `cpp/include/gaia/types.h` 定义：

```cpp
enum class NativeToolCalls { Auto, Always, Never };   // types.h:464
GAIA_API NativeToolCalls nativeToolCallsFromString(const std::string& s);
```

在 `SidecarOptions` 增加字段：

```cpp
#include <optional>
#include "gaia/types.h"
...
// 空 = 未显式指定，沿用原行为（fireworks.* -> Always，其余 -> Auto）。
std::optional<NativeToolCalls> nativeToolCalls;
```

使用 `std::optional` 是为了区分“未传”和“显式传 `auto`”，否则无法覆盖 `fireworks.*` 的历史特判。

### 3.2 `cpp/agents/gaiacpp/main.cpp`

`--native-tools` 已被解析到 `cli.nativeTools`（rc12 L598），无需改解析器。在 daemon 分支（约 L2441 构造 `gaia::SidecarOptions so` 处）增加：

```cpp
if (!cli.nativeTools.empty()) {
    try {
        so.nativeToolCalls = gaia::nativeToolCallsFromString(cli.nativeTools);
    } catch (const std::exception& e) {
        usageError(std::string("--native-tools: ") + e.what());
    }
}
```

- 非法值启动即报 usage error，不静默回退。
- 该分支当前没有拒绝 `--native-tools`，无需删除报错逻辑；它只是从未被消费。
- 第一版推荐只做 CLI 显式覆盖：简 Pi 已经传 `--native-tools always`，GAIA 自家 daemon 不传该参数，默认路径零影响。

### 3.3 `cpp/agents/gaiacpp/sidecar.cpp`

每轮构造 `AgentConfig` 时（rc12 约 L2365，当前代码为）：

```cpp
// Cloud models behind Lemonade speak native tool calls.
cfg.nativeToolCalls =
    cfg.modelId.rfind("fireworks.", 0) == 0 ? NativeToolCalls::Always : NativeToolCalls::Auto;
```

改为：

```cpp
if (opts_.nativeToolCalls.has_value()) {
    cfg.nativeToolCalls = *opts_.nativeToolCalls;
} else {
    cfg.nativeToolCalls = cfg.modelId.rfind("fireworks.", 0) == 0
                              ? NativeToolCalls::Always
                              : NativeToolCalls::Auto;
}
```

`sidecar.cpp` 中没有其它写 `nativeToolCalls` 的位置；`ensureAgent()` 创建的初始 `AgentConfig` 默认 `Auto`，首轮 `setConfig(cfg)` 会写入正确策略。`cfg.useNativeToolCalls()`、`agent.cpp` 中的 `tools` 发送、流式原生 `tool_calls` 聚合、`reasoning_content` 回传、审批、事件输出全部复用现有实现。

### 3.4 可选扩展（第一版不做）

- **settings 文件 `nativeToolCalls`**：在 `applyRole()` 中读取并做类型/取值校验，优先级“缺省 < settings < CLI”。需注意 GAIA 自家 Agent UI 与服务端 CLI 共用 settings；旧行为刻意忽略该键，改动可能影响已有用户的 UI 行为，需上游确认。rc12 的 `checkSettingsFile()` 已把 `nativeToolCalls` 列为字符串键，但 `applyRole()` 不读取。
- **per-query 覆盖**：在 `POST /v1/gaia/query` 增加字段（如 `native_tool_calls`），仅影响该轮。需扩展 wire protocol contract、版本号/文档与客户端；对简 Pi 启动级覆盖已够用。
- **环境变量**：目前没有 `GAIA_NATIVE_TOOLS` 之类入口，不建议第一版新增，避免配置面扩大。

## 4. 行为矩阵

| 是否显式传 `--native-tools` | 模型 | 每轮 `cfg.nativeToolCalls` | 效果 |
| --- | --- | --- | --- |
| 不传（旧行为） | `fireworks.*` | `Always` | 原生 `tools` |
| 不传（旧行为） | 其它 | `Auto` | 按 GAIA 表 / 服务器元数据 / `/props` 自动探测 |
| `always` | 任意 | `Always` | 强制发原生 `tools` 并解析原生 `tool_calls` |
| `never` | 任意 | `Never` | 强制文本 JSON 工具协议 |
| `auto` | 任意（含 `fireworks.*`） | `Auto` | 显式回到自动探测 |

## 5. 测试计划

放 `cpp/tests/`：

1. **CLI / 启动参数**
   - daemon（设置 `GAIA_GAIA_SIDECAR_TOKEN` 或 `_FILE`）接受 `--native-tools always|auto|never` 并成功启动；
   - 非法值（如 `sometimes`）以非零退出并给出可用值；
   - 不传时与现版本一致。
2. **sidecar 行为（mock 模型服务器）**
   - `always`：抓取上游 `/chat/completions` 请求体，断言含 `tools` 数组与 `tool_choice: "auto"`；
   - mock 返回流式原生 `tool_calls`，断言 sidecar 发出 `tool_call`、真实执行、`tool_result`、`final`；
   - `never`：请求体无 `tools`，走文本 JSON；
   - 默认（不传、非 fireworks）：与现有 Auto 用例一致。
   - 多轮：第二轮请求消息里 assistant 带 `tool_calls`、工具结果 `role: "tool"` 带 `tool_call_id`；`GAIA_RESEND_REASONING=1` 时 `reasoning_content` 正确回传（沿用现有测试工具）。
3. **兼容性 / 文档同步**
   - 不传参数时 `fireworks.*` 仍为 `Always`；
   - 显式 `never` 可覆盖 fireworks；
   - 仓库若保留 flags/settings 与 reference 文档一致性测试（PR #11350 引入），同步更新后应通过。
4. **真实模型手工验收（不进默认单测）**
   - 官方 DeepSeek `deepseek-flash`、`reasoning_effort=high`、多步巡检任务：上游每次请求有 `tools`，响应 `finish_reason: tool_calls`，gaiacpp 每步 `tool_call → tool_result`，最终 `final` 无原始 DSML 标记；
   - OpenCode Go `deepseek-v4.1-flash` 同用例（配额可用时）。

## 6. 文档更新

- `docs/cpp/gaiacpp-reference.mdx`
  - `--native-tools MODE` 的适用模式加入 daemon（或调整 "All" 定义说明）；
  - "The daemon mode reads only ..." 列表加入 `--native-tools`。
- `docs/cpp/gaia-agent.mdx`
  - 说明 daemon 支持启动级 `--native-tools` 显式覆盖，默认仍自动；若实现 settings，再更新"daemon 只读角色键"的段落。
- `docs/spec/gaiacpp-wire-protocol.mdx`：第一版无 API 变更，无需修改；若加 per-query 字段则同步更新并评估 contract 版本。

## 7. 对简 Pi 的落地影响

1. 上游合并发版后，用修复版本重新编译/嵌入 `src-tauri/resources/gaiacpp.exe`；
2. 更新 `gaiacpp.managedVersion`、内置二进制哈希校验、`README.md` / `CLAUDE.md` 中关于 sidecar 参数的说明（这是提出方案时的历史待办：当时文档写成 `--native-tools always` 在 sidecar 生效，与上游 v0.28.0 行为不符；官方 v0.28.2 已支持，相关文档已同步更新）；
3. 回归：
   - `npm run typecheck`、`npm test`、`cargo check/test`；
   - Tauri release 无打包构建（含 `RUSTFLAGS` 路径重映射）；
   - 真实 gaiacpp sidecar + 官方 DeepSeek，`/thinking high|max` 多步真实工具调用无 DSML 泄漏；
   - OpenCode Go 配额恢复后补测；
4. 删除或保留宿主侧 `--max-tokens` 传参说明：上游 daemon 仍忽略该参数时应改文档或另提上游。

## 8. 风险与备选

- **风险**：仅在显式传参时改变行为，默认路径与其它模式不动，回归风险低；主要不确定性是上游是否接受把该覆盖开放给 daemon 的外部宿主使用。
- **若上游不接受**：
  - 宿主侧代理适配：拦截所有上游 SSE（官方 DeepSeek 目前直连也需接管），把流式 DSML 转成 gaiacpp 文本 JSON 工具协议。需处理跨 chunk、混合正文（正常 JSON + DSML 同响应）、多工具参数、残缺标记，规模几百行 Rust + 测试，维护成本高，仅作备选；
  - 退回旧 `--stdio` 宿主集成：会失去逐轮 `reasoning_effort`、`/steer`、`/follow` 等 sidecar 能力，且需先实测内置 v0.28.0 `--stdio` 的原生工具行为；
  - 临时规避：关闭思考等级（需先修宿主 `effort` 为空时仍发送 `reasoning_effort: ""` 导致 sidecar HTTP 422 的问题，并在为空时省略该字段）。

## 9. 上游提交建议

- 建议标题：`fix(gaiacpp): honor explicit --native-tools in the daemon sidecar`
- 类型：小 PR；核心代码为 `sidecar.h` 一个字段、`main.cpp` 少许校验赋值、`sidecar.cpp` 一个分支，其余为测试与文档。
- 提交说明应引用实测：`--native-tools always` 在 `-p` 生效、在 daemon 被忽略；`Auto` 对自定义 OpenAI 兼容端点返回文本协议；`reasoning_effort` 高等级下文本协议会漂移产生 DSML 泄漏。

## 10. 本地实现与验证结果（2026-12-24）

补丁已在 `D:\zhen\dsh_project\gaia`（基于 `bc029febf` 的工作树）实现并编译：

- `cpp/agents/gaiacpp/sidecar.h`：`SidecarOptions` 增加 `std::optional<NativeToolCalls> nativeToolCalls` 与 `bool resendReasoning`。
- `cpp/agents/gaiacpp/main.cpp`：daemon 分支把 `cli.nativeTools` 解析进 `so.nativeToolCalls`；读取 `GAIA_RESEND_REASONING=0|1` 写入 `so.resendReasoning`。
- `cpp/agents/gaiacpp/sidecar.cpp`：显式策略优先，缺省保持 `fireworks.* -> Always / 其它 -> Auto`；`ensureAgent()` 应用 `cfg.resendReasoning = opts_.resendReasoning`。
- 同时补充 `cpp/tests/test_gaiacpp_sidecar.cpp` 及 `cpp/README.md`、`docs/cpp/gaia-agent.mdx`、`docs/cpp/gaiacpp-reference.mdx`、`util/gen_cpp_doc_tables.py`。

本地编译产物 `gaiacpp 0.28.2`（12,327,936 字节，SHA-256 `8eb4a5ab8473dcc8d6745cc05ade9d2ab671acfcb04e965c192d5287fb493356`）为动态链接 MSVC 构建，依赖同目录的 `libssl-3-x64.dll`、`libcrypto-3-x64.dll`、`libz.dll`；当时简 Pi 已把三个 DLL 一并嵌入并在首次启动时解压到 `<数据目录>/runtime/gaiacpp/0.28.2/`（2026-12-29 起改为官方单文件二进制，不再内嵌这三个 DLL）。

真实 sidecar 回归（官方 DeepSeek `deepseek-flash`、`--effort high`、`--native-tools always`、`GAIA_RESEND_REASONING=1`）：

- 单步 `bash_execute`：上游请求含 39 个 `tools`、`tool_choice: auto`、`reasoning_effort: high`；响应 `finish_reason: tool_calls`、`native_tool_calls: 1`；后续请求 assistant 带 `tool_calls` 与 `reasoning_content`，tool 结果按 `tool_call_id` 回传；工具真实执行成功，最终 `SIDE_DONE`，无原始 DSML 标记。
- 多步巡检（此前 rc12 必现泄漏的同一 prompt）：5 次模型调用，前 4 次 `finish_reason: tool_calls`（`native_tool_calls` 1/1/3/2，共 7 个工具调用），最后 1 次正常文本收尾；所有响应无 DSML 标记，`token` 与 `final` 无原始标记，最终正常汇总。
- 默认路径回归：省略 `--native-tools` 时仍为 `Auto`/文本 JSON 协议（上游 `toolsCount: 0`），单步工具调用正常。
- OpenCode Go 当时仍返回 HTTP 402（额度用尽），未做真实模型复测。
