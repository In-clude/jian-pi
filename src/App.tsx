import { useCallback, useEffect } from "preact/hooks";
import {
  allCommands,
  availableCommands,
  commandSupportedByCore,
  findCommand,
  unsupportedCoreMessage,
  type CommandSpec,
} from "./commands/registry";
import { parseSlashCommand, tokenizeArgs } from "./commands/parse";
import {
  applyApprovalMode,
  initAgent,
  disposeAgent,
  submitUserText,
  loadDynamicCommands,
  reloadPiConversation,
  respondApproval,
  restartCore,
  setApprovalMode,
  switchCore,
} from "./agent";
import {
  activeCore,
  approvalMode,
  appendSystem,
  clearMessages,
  dynamicCommands,
  keyPrompt,
  messages,
  orbState,
  refreshOrb,
  voiceBusy,
  voiceEnabled,
  voiceListening,
} from "./store";
import {
  applyVoiceConfig,
  finishVoiceInput,
  speakText,
  startRecording,
  stopSpeaking,
} from "./voice";
import { call, isTauri } from "./ipc";
import type { ApprovalDecision, CoreName, ImageAttachment } from "./types";
import { ChatHeader } from "./components/ChatHeader";
import { Composer } from "./components/Composer";
import { KeyPrompt } from "./components/KeyPrompt";
import { Transcript } from "./components/Transcript";

type Json = Record<string, unknown>;

function rec(value: unknown): Json | null {
  return value !== null && typeof value === "object" ? (value as Json) : null;
}

function arr(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function text(value: unknown, fallback = ""): string {
  return typeof value === "string" ? value : fallback;
}

function pretty(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

function truncate(value: string, max = 6000): string {
  return value.length > max ? `${value.slice(0, max)}\n…（已截断）` : value;
}

async function persistAgentConfig(patch: {
  defaultProvider?: string;
  defaultModel?: string;
  thinking?: string;
}): Promise<void> {
  const cfg = rec(await call<unknown>("config_get"));
  const agent = rec(cfg?.agent);
  if (!cfg || !agent) return;
  Object.assign(agent, patch);
  await call("config_set", { config: cfg });
}

function proxySourceText(source: string): string {
  switch (source) {
    case "env":
      return "环境变量";
    case "system":
      return "Windows 系统代理";
    default:
      return source || "未知";
  }
}

function coreLabel(core: CoreName): string {
  return core === "gaiacpp" ? "gaiacpp" : "Pi";
}

function describeProxy(status: Json, core: string): string[] {
  const mode = text(status.mode, "auto");
  const effective = text(status.effectiveProxy);
  const configured = text(status.configured);
  const source = text(status.source);
  const lines: string[] = [];
  if (mode === "direct") {
    lines.push("web_search 代理：强制直连（不探测环境变量与系统代理）");
  } else if (mode === "custom") {
    lines.push(
      `web_search 代理：${effective || configured || "已配置"}（指定代理，优先于环境变量与系统代理）`,
    );
    if (!effective) {
      lines.push("注意：保存的代理地址无效或不受支持，搜索桥会退回直连 Bing；请用 /proxy <url> 重新设置。");
    }
  } else {
    lines.push("web_search 代理：自动检测");
    if (effective) {
      lines.push(`当前生效代理：${effective}（来源：${proxySourceText(source)}）`);
    } else if (source === "env") {
      lines.push("当前生效：直连（环境变量要求直连）");
    } else if (source === "invalid") {
      lines.push("当前生效：直连（环境变量中的代理地址无效或不受支持）");
    } else {
      lines.push("当前生效：直连 Bing（未检测到环境变量或系统代理）");
    }
  }
  if (status.bridgeActive === true) {
    lines.push(
      `当前 gaiacpp 搜索桥：运行中（${status.bridgeUsesProxy === true ? "正在使用代理" : "直连"}）`,
    );
  } else if (core === "gaiacpp") {
    lines.push("当前 gaiacpp 搜索桥：未运行（gaiacpp 尚未就绪，或已被 GAIA_WEB_SEARCH_URL 接管）");
  } else {
    lines.push("当前内核：Pi；代理设置将在 gaiacpp 启动后生效。");
  }
  return lines;
}

export function App() {
  useEffect(() => {
    void initAgent();
    return () => disposeAgent();
  }, []);

  const toggleThinking = useCallback((messageId: string, index: number) => {
    messages.value = messages.value.map((m) => {
      if (m.id !== messageId) return m;
      return {
        ...m,
        blocks: m.blocks.map((b, i) =>
          i === index && b.kind === "thinking" ? { ...b, collapsed: !b.collapsed } : b,
        ),
      };
    });
  }, []);

  const decideApproval = useCallback((confirmId: string, decision: ApprovalDecision) => {
    void respondApproval(confirmId, decision);
  }, []);

  const quit = useCallback(() => {
    if (isTauri()) void call("app_quit").catch(() => undefined);
    else window.close();
  }, []);

  async function listModels(search?: string): Promise<string> {
    const data = rec(await call<unknown>("agent_get_models"));
    const models = arr(data?.models);
    const q = (search ?? "").toLowerCase();
    const lines = models
      .map((m) => rec(m))
      .filter((m): m is Json => m !== null)
      .map((m) => {
        const provider = text(m.provider);
        const id = text(m.id);
        const name = text(m.name);
        return { provider, id, name };
      })
      .filter((m) => !q || `${m.provider}/${m.id} ${m.name}`.toLowerCase().includes(q));
    if (lines.length === 0) return "没有匹配的模型。";
    return lines
      .map((m, i) => `${i + 1}. ${m.provider}/${m.id}${m.name && m.name !== m.id ? ` — ${m.name}` : ""}`)
      .join("\n");
  }

  async function switchModel(pattern: string): Promise<void> {
    const data = rec(await call<unknown>("agent_get_models"));
    const models = arr(data?.models)
      .map((m) => rec(m))
      .filter((m): m is Json => m !== null);
    const q = pattern.trim().toLowerCase();
    if (!q) {
      appendSystem("用法：/model <供应商/模型>，例如 /model opencode-go/deepseek-v4.1-flash", "模型");
      return;
    }
    const fields = models.map((m) => ({
      provider: text(m.provider),
      id: text(m.id),
      name: text(m.name),
    }));
    const ref = (x: { provider: string; id: string }) => `${x.provider}/${x.id}`.toLowerCase();
    // 同名模型可能分别挂在 opencode（按余额计费）和 opencode-go（订阅）下，不能盲选第一个。
    let matches = fields.filter((x) => ref(x) === q);
    if (matches.length === 0) {
      matches = fields.filter((x) => x.id.toLowerCase() === q || x.name.toLowerCase() === q);
    }
    if (matches.length === 0) {
      matches = fields.filter((x) => ref(x).includes(q) || x.id.toLowerCase().includes(q));
    }
    if (matches.length === 0) {
      appendSystem(`未找到模型 “${pattern}”。用 /models 查看列表。`, "模型");
      return;
    }
    if (matches.length > 1) {
      const shown = matches.slice(0, 12).map((x) => `- ${x.provider}/${x.id}`);
      if (matches.length > shown.length) shown.push(`… 另有 ${matches.length - shown.length} 个`);
      appendSystem(`匹配到多个模型，请用 供应商/模型 指定：\n${shown.join("\n")}`, "模型");
      return;
    }
    const match = matches[0];
    if (!match) return;
    await call("agent_set_model", { provider: match.provider, modelId: match.id });
    await persistAgentConfig({ defaultProvider: match.provider, defaultModel: match.id });
    appendSystem(`已切换到 ${match.provider}/${match.id}`, "模型");
  }

  async function listDynamic(): Promise<void> {
    await loadDynamicCommands();
    const items = dynamicCommands.value;
    if (items.length === 0) {
      appendSystem("没有额外命令。", "命令");
      return;
    }
    appendSystem(
      items.map((c) => `/${c.name}${c.description ? ` — ${c.description}` : ""}`).join("\n"),
      "扩展 / 技能 / 模板命令",
    );
  }

  async function execute(cmd: CommandSpec, args: string): Promise<void> {
    if (activeCore.value === "gaiacpp" && !commandSupportedByCore(cmd.name, "gaiacpp")) {
      appendSystem(unsupportedCoreMessage(cmd.name, "gaiacpp"), "不支持");
      return;
    }
    const context = {
      input: args,
      appendSystem: (t: string) => appendSystem(t),
      appendCard: (title: string, body: string) => appendSystem(body, title),
      clear: () => clearMessages(),
      quit,
    };
    switch (cmd.name) {
      case "help": {
        if (activeCore.value === "gaiacpp" && !args) {
          const lines = availableCommands("gaiacpp")
            .map((c) => `/${c.name}${c.args ? " " + c.args : ""} — ${c.summary}`)
            .join("\n");
          appendSystem(
            `当前内核：gaiacpp（首版只开放以下命令；其余命令会提示不支持）\n\n${lines}`,
            "可用命令",
          );
          return;
        }
        if (args) {
          const target = findCommand(args.trim().replace(/^\//, ""));
          if (target) {
            const supported = commandSupportedByCore(target.name, activeCore.value);
            appendSystem(
              `/${target.name}${target.args ? " " + target.args : ""}\n${target.summary}\n来源：${target.source}${
                supported ? "" : "\n当前 gaiacpp 内核不支持该命令。"
              }`,
              "帮助",
            );
          } else {
            appendSystem(`没有命令 /${args}`, "帮助");
          }
          return;
        }
        const lines = allCommands()
          .map((c) => `/${c.name}${c.args ? " " + c.args : ""} — ${c.summary}`)
          .join("\n");
        appendSystem(lines, "可用命令");
        if (dynamicCommands.value.length > 0) {
          appendSystem(
            dynamicCommands.value.map((c) => `/${c.name}`).join("\n"),
            "扩展 / 技能 / 模板命令",
          );
        }
        return;
      }
      case "clear":
        context.clear();
        return;
      case "quit":
        context.quit();
        return;
      case "config": {
        const cfg = await call<unknown>("config_get");
        appendSystem(pretty(cfg), "配置");
        return;
      }
      case "models":
        if (activeCore.value === "gaiacpp") {
          await call("agent_submit", { text: "/model" });
          return;
        }
        appendSystem(await listModels(args || undefined), "模型");
        return;
      case "model": {
        if (activeCore.value === "gaiacpp") {
          if (!args) {
            await call("agent_submit", { text: "/model" });
            return;
          }
          if (args === "next") {
            appendSystem("gaiacpp 内核不支持 /model next；请用 /model <id> 指定。", "模型");
            return;
          }
          const slash = args.indexOf("/");
          if (slash > 0) {
            const provider = args.slice(0, slash).trim().toLowerCase();
            const modelId = args.slice(slash + 1).trim();
            if (
              modelId &&
              ["deepseek", "opencode-go", "opencode"].includes(provider)
            ) {
              const result = rec(
                await call<unknown>("agent_gaiacpp_set_provider", { provider, model: modelId }),
              );
              appendSystem(
                `已切换 provider：${text(result?.provider, provider)}，模型：${text(
                  result?.model,
                  modelId,
                )}（gaiacpp 已重启，上下文已重置）`,
                "模型",
              );
              return;
            }
          }
          await call("agent_set_model", { provider: "gaiacpp", modelId: args.trim() });
          appendSystem(`已请求切换模型：${args.trim()}（等待 gaiacpp 确认）`, "模型");
          return;
        }
        if (!args) {
          appendSystem(await listModels(), "模型");
        } else if (args === "next") {
          appendSystem("模型循环将在后续接入；先用 /model <name> 指定。", "模型");
        } else {
          await switchModel(args);
        }
        return;
      }
      case "thinking": {
        if (!args) {
          const state = rec(await call<unknown>("agent_get_state"));
          const gaiacpp = rec(rec(state?.config)?.gaiacpp);
          appendSystem(
            `当前思考等级：${text(activeCore.value === "gaiacpp" ? gaiacpp?.effort : state?.thinkingLevel, "unknown")}`,
            "思考",
          );
        } else {
          if (activeCore.value === "gaiacpp") {
            await call("agent_set_thinking", { level: args });
          } else {
            await call("agent_set_thinking", { level: args });
            await persistAgentConfig({ thinking: args });
          }
          appendSystem(`思考等级已设为 ${args}（下一轮生效）`, "思考");
        }
        return;
      }
      case "new": {
        await call("agent_new_session");
        clearMessages();
        appendSystem("已开始新会话。", "会话");
        return;
      }
      case "abort": {
        await call("agent_abort");
        appendSystem("已请求中止。", "运行");
        return;
      }
      case "steer":
      case "follow": {
        if (!args) {
          appendSystem(`用法：/${cmd.name} <text>`, "命令");
          return;
        }
        await submitUserText(args, cmd.name === "steer" ? "steer" : "follow");
        return;
      }
      case "bash": {
        if (!args) {
          appendSystem("用法：/bash <command>", "命令");
          return;
        }
        const result = await call<unknown>("agent_bash", { command: args });
        appendSystem(truncate(pretty(result)), "bash");
        return;
      }
      case "compact": {
        const result = await call<unknown>("agent_compact");
        appendSystem(truncate(pretty(result)), "压缩");
        return;
      }
      case "commands":
        await listDynamic();
        return;
      case "reload": {
        const label = activeCore.value === "gaiacpp" ? "gaiacpp" : "Pi";
        appendSystem(`正在重启 ${label} 核心…`, "重载");
        const result = await restartCore();
        if (result.changed) {
          appendSystem(
            `已切换到 ${result.core === "gaiacpp" ? "gaiacpp" : "Pi"} 内核；旧内核会话已隔离。`,
            "重载",
          );
        } else {
          if (activeCore.value !== "gaiacpp") await loadDynamicCommands();
          appendSystem(`${label} 核心已重启。`, "重载");
        }
        return;
      }
      case "core": {
        const arg = args.trim().toLowerCase();
        if (!arg || arg === "status") {
          appendSystem(
            `当前内核：${coreLabel(activeCore.value)}\n` +
              "用法：/core pi|gaiacpp\n" +
              "  /core gaiacpp — 停止 Pi，切换到 gaiacpp（HTTP+SSE sidecar）\n" +
              "  /core pi — 停止 gaiacpp，切换到 Pi（RPC）\n" +
              "切换会停止旧内核（未完成的运行随之中止），两边会话历史相互隔离。",
            "内核",
          );
          return;
        }
        if (arg !== "pi" && arg !== "gaiacpp") {
          appendSystem(`未知内核 “${args.trim()}”。用法：/core pi|gaiacpp`, "内核");
          return;
        }
        if (arg === activeCore.value) {
          appendSystem(
            `当前已是 ${coreLabel(arg)} 内核。如需重启，请用 /reload。`,
            "内核",
          );
          return;
        }
        try {
          const result = await switchCore(arg);
          if (result.startError) {
            appendSystem(
              `已切换到 ${coreLabel(arg)} 内核，但启动失败：${result.startError}\n` +
                `修复后可用 /core ${arg} 或 /reload 重试。`,
              "内核",
            );
          } else {
            appendSystem(
              `已切换到 ${coreLabel(arg)} 内核；旧内核进程已停止，两边会话不会混用。`,
              "内核",
            );
          }
        } catch (e) {
          appendSystem(`切换内核失败：${String(e)}`, "内核");
        }
        return;
      }
      case "doctor": {
        const boot = rec(await call<unknown>("get_bootstrap_state"));
        const tray = rec(await call<unknown>("tray_status"));
        appendSystem(
          pretty({
            core: boot?.core,
            dataDir: boot?.dataDir,
            pi: boot?.pi,
            gaiacpp: boot?.gaiacpp,
            runtime: boot?.runtime,
            tray,
            config: boot?.config,
          }),
          "诊断",
        );
        return;
      }
      case "provider": {
        if (activeCore.value !== "gaiacpp") {
          appendSystem(
            "当前是 Pi 内核；/provider 仅用于 gaiacpp。Pi 请使用 /model 供应商/模型。",
            "内核",
          );
          return;
        }
        const parts = tokenizeArgs(args);
        if (parts.length === 0) {
          const cfg = rec(await call<unknown>("config_get"));
          const gaia = rec(cfg?.gaiacpp);
          appendSystem(
            `当前 provider：${text(gaia?.provider, "deepseek")}\n当前模型：${text(
              gaia?.model,
            )}\n端点配置：${text(gaia?.baseUrl)}\n可用：deepseek、opencode-go、opencode\n用法：/provider <name> [model]（OpenCode 凭据用 /key opencode-go 或 /key opencode 保存到同一份 provider/opencode）`,
            "内核",
          );
          return;
        }
        const provider = parts[0] ?? "";
        const model = parts.slice(1).join(" ").trim();
        const result = rec(
          await call<unknown>("agent_gaiacpp_set_provider", {
            provider,
            model: model || undefined,
          }),
        );
        appendSystem(
          `已切换 provider：${text(result?.provider, provider)}，模型：${text(
            result?.model,
          )}（gaiacpp 已重启，上下文已重置）`,
          "内核",
        );
        return;
      }
      case "approval": {
        if (activeCore.value !== "gaiacpp") {
          appendSystem("当前是 Pi 内核；/approval 仅用于 gaiacpp 审批。", "审批");
          return;
        }
        const modeArg = args.trim().toLowerCase();
        if (!modeArg || modeArg === "status") {
          appendSystem(
            `当前审批模式：${approvalMode.value === "auto" ? "自动（auto）" : "手动（manual）"}\n` +
              "  manual — 每次文件读写、bash 等操作都弹出审批卡片等待确认（默认）\n" +
              "  auto — 宿主自动允许 gaiacpp 的审批请求，工具仍受 workspace 与专用临时目录约束\n" +
              "用法：/approval manual|auto，也可点击标题栏的审批模式标签切换。",
            "审批",
          );
          return;
        }
        if (modeArg !== "manual" && modeArg !== "auto") {
          appendSystem("用法：/approval manual|auto", "审批");
          return;
        }
        await setApprovalMode(modeArg);
        return;
      }
      case "proxy": {
        const arg = args.trim();
        const lower = arg.toLowerCase();
        if (arg && lower !== "status") {
          const status = rec(await call<unknown>("websearch_proxy_set", { proxy: arg }));
          if (!status) {
            appendSystem("无法读取代理状态。", "代理");
            return;
          }
          const lines = describeProxy(status, activeCore.value);
          if (status.bridgeUpdated === true) {
            lines.push("已保存并立即应用到当前 gaiacpp web_search（无需重启 gaiacpp）。");
          } else if (activeCore.value === "gaiacpp") {
            lines.push("已保存；当前没有可更新的搜索桥，将在 gaiacpp 下次启动或 /reload 后生效。");
          } else {
            lines.push("已保存；切换到 gaiacpp 后生效。");
          }
          appendSystem(lines.join("\n"), "代理");
          return;
        }
        const status = rec(await call<unknown>("websearch_proxy_get"));
        if (!status) {
          appendSystem("无法读取代理状态。", "代理");
          return;
        }
        const lines = describeProxy(status, activeCore.value);
        lines.push(
          "用法：/proxy [status|auto|direct|<url>]\n" +
            "  /proxy <url> — 设置 HTTP(S) 代理（如 127.0.0.1:7897 或 http://127.0.0.1:7897），立即生效\n" +
            "  /proxy direct — 强制直连（不探测环境变量与系统代理）\n" +
            "  /proxy auto — 自动检测（JIANPI_WEBSEARCH_PROXY → HTTPS_PROXY/HTTP_PROXY/ALL_PROXY → Windows 系统代理）",
        );
        appendSystem(lines.join("\n"), "代理");
        return;
      }
      case "set": {
        const parts = tokenizeArgs(args);
        const path = parts[0];
        if (!path || parts.length < 2) {
          appendSystem("用法：/set <key> <value>，例如 /set ui.alwaysOnTop true", "配置");
          return;
        }
        // tokenizeArgs 会去掉引号；直接截原始 args 会把引号留在值里（"true" 变字符串、路径带引号）。
        const raw = parts.slice(1).join(" ");
        const value: unknown =
          raw === "true"
            ? true
            : raw === "false"
              ? false
              : raw !== "" && !Number.isNaN(Number(raw))
                ? Number(raw)
                : raw;
        const cfg = rec(await call<unknown>("config_get"));
        if (!cfg) {
          appendSystem("无法读取配置。", "配置");
          return;
        }
        const segs = path.split(".").filter(Boolean);
        let cursor: Json = cfg;
        for (let i = 0; i < segs.length - 1; i += 1) {
          const seg = segs[i];
          if (!seg) break;
          const next = rec(cursor[seg]);
          if (!next) {
            appendSystem(`配置路径不存在：${path}`, "配置");
            return;
          }
          cursor = next;
        }
        const last = segs[segs.length - 1];
        if (!last) {
          appendSystem("配置路径无效。", "配置");
          return;
        }
        cursor[last] = value;
        await call("config_set", { config: cfg });
        if (path === "gaiacpp.approvalMode") applyApprovalMode(value);
        if (path === "core") {
          appendSystem(
            `已设置 core = ${JSON.stringify(value)}。执行 /reload 后切换到新内核并隔离旧会话；也可以直接用 /core pi|gaiacpp 一步切换。`,
            "配置",
          );
        } else {
          appendSystem(`已设置 ${path} = ${JSON.stringify(value)}`, "配置");
        }
        return;
      }
      case "voice": {
        const parts = tokenizeArgs(args);
        const sub = (parts[0] ?? "").toLowerCase();
        const cfg = rec(await call<unknown>("config_get"));
        const voice = rec(cfg?.voice);
        const usage =
          "用法：/voice [on|off|auto on|off|voice stella|tide|test|say <text>]\n" +
          "  /voice on|off — 语音总开关（麦克风输入 + 自动朗读）\n" +
          "  /voice auto on|off — 只切换自动朗读助手回复\n" +
          "  /voice voice stella|tide — TTS 音色（女声 / 男声）\n" +
          "  /voice test — DeepSeek 在线 TTS → ASR 往返探针\n" +
          "  /voice say <文本> — 用 DeepSeek TTS 朗读一段文字";
        if (!cfg || !voice) {
          appendSystem("无法读取语音配置。", "语音");
          return;
        }
        if (!sub || sub === "status") {
          const status = rec(await call<unknown>("voice_status"));
          appendSystem(
            `语音：${voice.enabled === true ? "已开启" : "已关闭"}\n` +
              `自动朗读：${voice.autoSpeak !== false ? "开" : "关"}\n` +
              `音色：${text(status?.voice, text(voice.voice, "stella"))}\n` +
              `DeepSeek Key：${status?.keyPresent === true ? "已配置" : "未配置（先 /key deepseek）"}\n` +
              `ASR：${text(status?.asrUrl)}\nTTS：${text(status?.ttsUrl)}\n${usage}`,
            "语音",
          );
          return;
        }
        if (sub === "on" || sub === "off") {
          voice.enabled = sub === "on";
          await call("config_set", { config: cfg });
          applyVoiceConfig(voice);
          if (sub === "off") stopSpeaking();
          const status = rec(await call<unknown>("voice_status"));
          const keyNote =
            sub === "on" && status?.keyPresent !== true
              ? "\n注意：DeepSeek API Key 未配置，先 /key deepseek 才能识别和朗读。"
              : "";
          appendSystem(
            sub === "on"
              ? `语音已开启：点击麦克风按钮录音输入，助手回复会自动朗读（/voice auto off 可关闭自动朗读）。${keyNote}`
              : "语音已关闭：麦克风输入与自动朗读已停用。",
            "语音",
          );
          return;
        }
        if (sub === "auto") {
          const value = (parts[1] ?? "").toLowerCase();
          if (value !== "on" && value !== "off") {
            appendSystem("用法：/voice auto on|off", "语音");
            return;
          }
          voice.autoSpeak = value === "on";
          await call("config_set", { config: cfg });
          applyVoiceConfig(voice);
          if (value === "off") stopSpeaking();
          appendSystem(`自动朗读已${value === "on" ? "开启" : "关闭"}。`, "语音");
          return;
        }
        if (sub === "voice") {
          const name = (parts[1] ?? "").toLowerCase();
          if (name !== "stella" && name !== "tide") {
            appendSystem("用法：/voice voice stella|tide（stella 女声，tide 男声）", "语音");
            return;
          }
          voice.voice = name;
          await call("config_set", { config: cfg });
          applyVoiceConfig(voice);
          appendSystem(`TTS 音色已设为 ${name}（${name === "stella" ? "女声" : "男声"}）。`, "语音");
          return;
        }
        if (sub === "test") {
          appendSystem("正在测试 DeepSeek 语音接口（TTS → ASR 往返，可能产生极少量费用）…", "语音");
          const result = rec(await call<unknown>("voice_probe", { live: true }));
          appendSystem(
            result?.ok === true
              ? `探针通过：音色 ${text(result.voice)}，TTS 音频 ${text(String(result.ttsBytes ?? "?"))} 字节，ASR 识别为「${text(result.asrText)}」，耗时 ${text(String(result.elapsedMs ?? "?"))} ms。`
              : `探针返回异常：${pretty(result)}`,
            "语音",
          );
          return;
        }
        if (sub === "say") {
          const speech = args.trim().replace(/^\S+\s*/, "").trim();
          if (!speech) {
            appendSystem("用法：/voice say <文本>", "语音");
            return;
          }
          try {
            await speakText(speech);
          } catch (e) {
            appendSystem(`朗读失败：${String(e)}`, "语音");
          }
          return;
        }
        appendSystem(usage, "语音");
        return;
      }
      case "browser":
      case "self":
      case "agent":
        appendSystem(`/${cmd.name} 将在对应阶段接入。`, "提示");
        return;
      case "autostart": {
        if (!args) {
          const st = rec(await call<unknown>("autostart_get"));
          appendSystem(
            `开机自启：${st?.enabled === true ? "已启用" : "已关闭"}\n配置值：${st?.configured === true ? "开" : "关"}`,
            "开机自启",
          );
          return;
        }
        if (args !== "on" && args !== "off") {
          appendSystem("用法：/autostart [on|off]", "命令");
          return;
        }
        const st = rec(await call<unknown>("autostart_set", { enabled: args === "on" }));
        appendSystem(
          args === "on"
            ? st?.enabled === true
              ? "已启用开机自启。"
              : "配置已更新，但注册项写入失败（可能被系统策略拦截）。"
            : "已关闭开机自启。",
          "开机自启",
        );
        return;
      }
      case "key": {
        const provider = args.trim().toLowerCase();
        if (!provider) {
          appendSystem(
            "用法：/key <provider>\n可用：deepseek、openai、anthropic、openrouter、gemini、opencode、opencode-go",
            "密钥",
          );
          return;
        }
        if (
          !["deepseek", "openai", "anthropic", "openrouter", "gemini", "opencode", "opencode-go"].includes(
            provider,
          )
        ) {
          appendSystem(
            `不支持的 provider：${args.trim()}\n可用：deepseek、openai、anthropic、openrouter、gemini、opencode、opencode-go`,
            "密钥",
          );
          return;
        }
        keyPrompt.value = provider;
        return;
      }
      case "pkg": {
        const parts = tokenizeArgs(args || "list");
        const res = rec(await call<unknown>("pi_cli_run", { args: parts }));
        appendSystem(formatCli(res), "Pi 包管理");
        return;
      }
      case "mcp": {
        const res = rec(
          await call<unknown>("pi_cli_run", { args: ["mcp", ...tokenizeArgs(args || "list")] }),
        );
        appendSystem(formatCli(res), "Pi MCP");
        return;
      }
      case "login": {
        if (!args.trim()) {
          appendSystem("用法：/login <provider>", "登录");
          return;
        }
        const res = rec(
          await call<unknown>("pi_cli_run", {
            args: ["auth", "login", args.trim()],
            timeout_secs: 30,
          }),
        );
        appendSystem(formatCli(res), "Pi 登录");
        return;
      }
      case "tools":
        appendSystem("/tools 尚未接入（Phase 1 后续）。", "提示");
        return;
      case "resume": {
        const data = rec(await call<unknown>("pi_sessions"));
        const sessions = arr(data?.sessions)
          .map((item) => rec(item))
          .filter((item): item is Json => item !== null);
        if (sessions.length === 0) {
          appendSystem("没有可恢复的 Pi 会话。", "会话");
          return;
        }
        const wanted = args.trim();
        if (!wanted) {
          const lines = sessions.slice(0, 20).map((item, index) => {
            const label = text(item.name) || "(未命名)";
            const when = new Date(Number(item.modified) || 0).toLocaleString();
            return `${index + 1}. ${label} · ${text(item.id).slice(0, 8)} · ${when} · ${text(item.cwd)}`;
          });
          appendSystem(
            `共 ${sessions.length} 个会话；用 /resume <序号或 id 前缀> 切换：\n${lines.join("\n")}`,
            "会话列表",
          );
          return;
        }
        let target: Json | undefined;
        if (/^\d+$/.test(wanted)) target = sessions[Number(wanted) - 1];
        else
          target = sessions.find(
            (item) => text(item.id).startsWith(wanted) || text(item.path) === wanted,
          );
        if (!target) {
          appendSystem(`没有找到会话「${wanted}」。用 /resume 查看列表。`, "会话");
          return;
        }
        await call("pi_rpc", {
          cmd: { type: "switch_session", sessionPath: text(target.path) },
        });
        await reloadPiConversation();
        appendSystem(
          `已切换到会话 ${text(target.name) || text(target.id).slice(0, 8)}。`,
          "会话",
        );
        return;
      }
      case "session": {
        const state = rec(await call<unknown>("pi_rpc", { cmd: { type: "get_state" } }));
        const stats = rec(await call<unknown>("pi_rpc", { cmd: { type: "get_session_stats" } }));
        appendSystem(
          [pretty(state), stats ? pretty(stats) : ""].filter(Boolean).join("\n\n"),
          "会话信息",
        );
        return;
      }
      case "name": {
        if (!args.trim()) {
          const state = rec(await call<unknown>("pi_rpc", { cmd: { type: "get_state" } }));
          appendSystem(`当前会话名称：${text(state?.sessionName) || "(未命名)"}`, "会话名称");
          return;
        }
        await call("pi_rpc", { cmd: { type: "set_session_name", name: args.trim() } });
        appendSystem(`会话名称已设为「${args.trim()}」。`, "会话名称");
        return;
      }
      case "export": {
        const rpc: Record<string, unknown> = { type: "export_html" };
        if (args.trim()) rpc.outputPath = args.trim();
        const res = await call<unknown>("pi_rpc", { cmd: rpc });
        appendSystem(truncate(pretty(res)), "导出会话");
        return;
      }
      case "copy": {
        const res = rec(
          await call<unknown>("pi_rpc", { cmd: { type: "get_last_assistant_text" } }),
        );
        const last = text(res?.text);
        if (!last) {
          appendSystem("还没有可复制的助手回复。", "复制");
          return;
        }
        await navigator.clipboard.writeText(last);
        appendSystem("已复制最后一条助手回复。", "复制");
        return;
      }
      case "clone": {
        const res = await call<unknown>("pi_rpc", { cmd: { type: "clone" } });
        await reloadPiConversation();
        appendSystem(truncate(pretty(res)), "克隆会话");
        return;
      }
      case "fork": {
        const res = rec(
          await call<unknown>("pi_rpc", { cmd: { type: "get_fork_messages" } }),
        );
        const forkable = arr(res?.messages)
          .map((item) => rec(item))
          .filter((item): item is Json => item !== null);
        if (!args.trim()) {
          if (forkable.length === 0) {
            appendSystem("当前会话里没有可用于分叉的用户消息。", "分叉");
            return;
          }
          const lines = forkable.map((item, index) => `${index + 1}. ${text(item.text).slice(0, 80)}`);
          appendSystem(`用 /fork <序号> 从对应消息分叉：\n${lines.join("\n")}`, "分叉会话");
          return;
        }
        const index = Number(args.trim());
        const chosen = Number.isFinite(index) ? forkable[index - 1] : undefined;
        if (!chosen) {
          appendSystem("序号无效；先用 /fork 查看可选的用户消息。", "分叉");
          return;
        }
        const out = await call<unknown>("pi_rpc", {
          cmd: { type: "fork", entryId: text(chosen.entryId) },
        });
        await reloadPiConversation();
        appendSystem(truncate(pretty(out)), "分叉会话");
        return;
      }
      case "tree": {
        const res = rec(await call<unknown>("pi_rpc", { cmd: { type: "get_tree" } }));
        appendSystem(truncate(JSON.stringify(res?.tree ?? null, null, 2)), "会话树");
        return;
      }
      case "settings":
      case "scoped-models":
      case "logout":
      case "llama":
      case "import":
      case "share":
      case "bug":
      case "trust":
      case "hotkeys":
      case "changelog":
        appendSystem(
          `/${cmd.name} 是 Pi 终端里的交互命令，简 Pi 尚未接入对应界面；可以在 Pi 终端或命令行里使用。`,
          "提示",
        );
        return;
      default:
        if (cmd.run) {
          await cmd.run(context, args);
          return;
        }
        appendSystem(`/${cmd.name} 尚未实现。`, "命令");
    }
  }

  async function submit(raw: string, images: ImageAttachment[] = []): Promise<void> {
    stopSpeaking();
    const parsed = parseSlashCommand(raw);
    if (!parsed) {
      if (raw.trim().startsWith("/")) {
        appendSystem("无法解析这条命令。输入 /help 查看可用命令。", "命令");
        return;
      }
      await submitUserText(raw, undefined, images);
      return;
    }

    const cmd = findCommand(parsed.name);
    const dynamic = dynamicCommands.value.find((c) => c.name === parsed.name);

    if (!cmd && !dynamic) {
      const suggestions = availableCommands(activeCore.value)
        .filter((c) => c.name.startsWith(parsed.name.slice(0, 2)) || c.name.includes(parsed.name))
        .slice(0, 5)
        .map((c) => `/${c.name}`);
      appendSystem(
        `未知命令 /${parsed.name}。${suggestions.length ? `你是不是想用：${suggestions.join("、")}` : "输入 /help 查看命令。"}`,
        "命令",
      );
      return;
    }

    if (!cmd && dynamic) {
      await submitUserText(raw);
      return;
    }

    try {
      await execute(cmd as CommandSpec, parsed.args);
    } catch (e) {
      appendSystem(String(e), "命令失败");
    }
  }

  async function toggleMic() {
    if (voiceListening.value) {
      await finishVoiceInput();
      return;
    }
    if (voiceBusy.value) {
      appendSystem("正在识别上一段语音，请稍候…", "语音");
      return;
    }
    if (!voiceEnabled.value) {
      appendSystem("语音已关闭。输入 /voice on 开启语音功能。", "语音");
      return;
    }
    stopSpeaking();
    try {
      await startRecording(() => {
        void finishVoiceInput();
      });
      voiceListening.value = true;
      refreshOrb();
    } catch (e) {
      appendSystem(`无法开始录音：${String(e)}`, "语音");
    }
  }

  return (
    <div class="app">
      <ChatHeader orb={orbState.value} />
      <Transcript
        messages={messages.value}
        onToggleThinking={toggleThinking}
        onApprovalDecision={decideApproval}
      />
      <Composer onSubmit={(v, images) => void submit(v, images)} onMic={() => void toggleMic()} />
      <KeyPrompt />
    </div>
  );
}

function formatCli(result: Json | null): string {
  if (!result) return "没有输出。";
  const code = result.code;
  const stdout = text(result.stdout).trim();
  const stderr = text(result.stderr).trim();
  const parts = [`退出码：${code ?? "unknown"}`];
  if (stdout) parts.push(stdout);
  if (stderr) parts.push(stderr);
  return truncate(parts.join("\n\n"));
}
