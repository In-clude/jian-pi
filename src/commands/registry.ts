import type { CommandContext, CoreName } from "../types";
import { clearMessages } from "../store";

export type CommandSource = "app" | "pi" | "extension" | "skill" | "template" | "cli";

export interface CommandSpec {
  name: string;
  summary: string;
  args?: string;
  source: CommandSource;
  run?: (ctx: CommandContext, args: string) => void | Promise<void>;
}

const appCommands: CommandSpec[] = [
  {
    name: "help",
    summary: "列出所有可用命令",
    args: "[command]",
    source: "app",
    run: (ctx) => {
      const lines = allCommands()
        .map((c) => `/${c.name}${c.args ? " " + c.args : ""} — ${c.summary}`)
        .join("\n");
      ctx.appendCard("命令", lines);
    },
  },
  {
    name: "clear",
    summary: "清空当前对话显示（不删除 Pi 会话）",
    source: "app",
    run: () => clearMessages(),
  },
  {
    name: "config",
    summary: "查看当前应用配置",
    source: "app",
    run: (ctx) => ctx.appendCard("配置", "在对话中输入 /config 查看完整配置。"),
  },
  {
    name: "set",
    summary: "修改应用配置（点路径，如 ui.alwaysOnTop）",
    args: "<key> <value>",
    source: "app",
  },
  {
    name: "doctor",
    summary: "查看运行环境与核心状态",
    source: "app",
  },
  {
    name: "core",
    summary: "查看/切换内核（pi / gaiacpp）",
    args: "[pi|gaiacpp|status]",
    source: "app",
  },
  {
    name: "provider",
    summary: "查看/切换 gaiacpp provider（deepseek / opencode-go / opencode）",
    args: "[name] [model]",
    source: "app",
  },
  {
    name: "voice",
    summary: "语音开关、音色与 DeepSeek 在线探针（Phase 2）",
    args: "[on|off|auto on|off|voice stella|tide|test|say <text>]",
    source: "app",
    run: (ctx) => ctx.appendCard("语音", "在对话中输入 /voice 查看状态与用法。"),
  },
  {
    name: "approval",
    summary: "切换 gaiacpp 审批模式（手动确认 / 自动允许）",
    args: "[manual|auto]",
    source: "app",
  },
  {
    name: "proxy",
    summary: "查看/设置 gaiacpp web_search 代理",
    args: "[status|auto|direct|<url>]",
    source: "app",
  },
  {
    name: "browser",
    summary: "独立自动化浏览器（Phase 3）",
    args: "[launch|tabs|open <url>|stop|reset]",
    source: "app",
    run: (ctx) => ctx.appendCard("浏览器", "浏览器将在 Phase 3 接入独立 Edge 窗口。"),
  },
  {
    name: "self",
    summary: "自我改进提案与回滚（Phase 4）",
    args: "[status|proposals|diff|apply|rollback]",
    source: "app",
    run: (ctx) => ctx.appendCard("自我改进", "将在 Phase 4 接入。"),
  },
  {
    name: "agent",
    summary: "子 Agent 管理（Phase 5）",
    args: "[list|spawn|say|stop]",
    source: "app",
    run: (ctx) => ctx.appendCard("Agent", "将在 Phase 5 接入。"),
  },
  {
    name: "quit",
    summary: "退出应用",
    source: "app",
    run: (ctx) => ctx.quit(),
  },
];

const phase1Commands: CommandSpec[] = [
  { name: "model", summary: "切换模型", args: "[name|next]", source: "pi" },
  { name: "models", summary: "列出可用模型", args: "[search]", source: "pi" },
  { name: "thinking", summary: "设置思考等级", args: "[off|low|medium|high|max]", source: "pi" },
  { name: "new", summary: "新建会话", source: "pi" },
  { name: "resume", summary: "切换会话", args: "[id]", source: "pi" },
  { name: "compact", summary: "压缩上下文", source: "pi" },
  { name: "abort", summary: "中止当前运行", source: "pi" },
  { name: "steer", summary: "插话", args: "<text>", source: "pi" },
  { name: "follow", summary: "追加后续指令", args: "<text>", source: "pi" },
  { name: "bash", summary: "执行命令", args: "<cmd>", source: "pi" },
  { name: "tools", summary: "查看/启停工具", args: "[on|off <name>]", source: "pi" },
  { name: "commands", summary: "列出扩展/技能/模板命令", source: "pi" },
  { name: "reload", summary: "重启 Pi 核心并重载资源", source: "pi" },
  { name: "pkg", summary: "Pi 包管理", args: "[list|install|remove|update]", source: "cli" },
  { name: "mcp", summary: "MCP 服务器管理", args: "[list|add|remove|login]", source: "cli" },
  { name: "login", summary: "登录 provider", args: "<provider>", source: "cli" },
  { name: "key", summary: "设置 API Key（掩码输入）", args: "<provider>", source: "app" },
  { name: "autostart", summary: "开机自启开关", args: "[on|off]", source: "app" },
];

/**
 * Pi 内置（终端）命令里简 Pi 没有单独实现的那些。列在这里是为了让 Pi 内核下 `/` 菜单完整
 * 显示 Pi 支持的命令；gaiacpp 内核按 GAIACPP_COMMANDS 白名单过滤，不会显示它们。
 */
const piBuiltinCommands: CommandSpec[] = [
  { name: "settings", summary: "Pi 设置", source: "pi" },
  { name: "scoped-models", summary: "配置交互模式轮换的模型", source: "pi" },
  { name: "logout", summary: "移除 provider 登录", args: "<provider>", source: "pi" },
  { name: "llama", summary: "管理 llama.cpp 路由模型", source: "pi" },
  { name: "name", summary: "设置或查看当前会话名称", args: "[name]", source: "pi" },
  { name: "session", summary: "显示当前会话信息与统计", source: "pi" },
  { name: "tree", summary: "查看会话树", source: "pi" },
  { name: "fork", summary: "从较早的用户消息分叉新会话", args: "[序号]", source: "pi" },
  { name: "clone", summary: "复制当前会话来分叉", source: "pi" },
  { name: "import", summary: "导入 JSONL 会话", args: "<path>", source: "pi" },
  { name: "copy", summary: "复制最后一条助手回复", source: "pi" },
  { name: "export", summary: "导出会话（HTML/JSONL）", args: "[path]", source: "pi" },
  { name: "share", summary: "上传会话并获取分享链接", source: "pi" },
  { name: "bug", summary: "生成私有 bug 报告", args: "[描述]", source: "pi" },
  { name: "trust", summary: "保存当前项目的信任决定", source: "pi" },
  { name: "hotkeys", summary: "查看快捷键", source: "pi" },
  { name: "changelog", summary: "查看更新日志", source: "pi" },
];

/** gaiacpp --stdio 首版开放的仅这些命令；其余必须明确提示不支持，不能转成 prompt。 */
export const GAIACPP_COMMANDS: readonly string[] = [
  "help",
  "new",
  "abort",
  "model",
  "models",
  "key",
  "reload",
  "core",
  "clear",
  "quit",
  "doctor",
  "provider",
  "thinking",
  "steer",
  "follow",
  "voice",
  "approval",
  "proxy",
];

export function commandSupportedByCore(name: string, core: CoreName): boolean {
  if (core !== "gaiacpp") return true;
  return GAIACPP_COMMANDS.includes(name.toLowerCase());
}

export function unsupportedCoreMessage(name: string, core: CoreName): string {
  if (core === "gaiacpp") {
    return `/${name}：gaiacpp 内核不支持该命令。请切换到 Pi 内核后使用。`;
  }
  return `/${name} 尚未实现。`;
}

export function allCommands(): CommandSpec[] {
  return [...appCommands, ...phase1Commands, ...piBuiltinCommands];
}

export function availableCommands(core: CoreName): CommandSpec[] {
  const commands = allCommands();
  if (core !== "gaiacpp") return commands;
  return commands.filter((c) => commandSupportedByCore(c.name, core));
}

export function findCommand(name: string): CommandSpec | undefined {
  return allCommands().find((c) => c.name === name.toLowerCase());
}

export function filterCommands(query: string, core: CoreName = "pi"): CommandSpec[] {
  const q = query.trim().toLowerCase();
  const commands = availableCommands(core);
  if (!q) return commands;
  return commands
    .map((c) => {
      const name = c.name.toLowerCase();
      let score = 0;
      if (name === q) score = 100;
      else if (name.startsWith(q)) score = 80;
      else if (name.includes(q)) score = 60;
      else if (c.summary.toLowerCase().includes(q)) score = 30;
      return { c, score };
    })
    .filter((x) => x.score > 0)
    .sort((a, b) => b.score - a.score)
    .map((x) => x.c);
}
