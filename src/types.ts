export type Role = "user" | "assistant" | "system";

export interface TextBlock {
  kind: "text";
  text: string;
}

export interface ThinkingBlockData {
  kind: "thinking";
  text: string;
  startedAt: number;
  endedAt?: number;
  collapsed: boolean;
}

/** gaiacpp 只报告思考词数；这是瞬时进度，不是可展开的思考正文。 */
export interface ThinkingProgressBlock {
  kind: "thinking-progress";
  words: number;
}

export interface ToolBlock {
  kind: "tool";
  id: string;
  name: string;
  args?: unknown;
  state: "running" | "ok" | "error";
  result?: string;
  startedAt: number;
  endedAt?: number;
}

export type ApprovalDecision = "allow" | "deny" | "always";
export type ApprovalMode = "manual" | "auto";

export interface ApprovalBlock {
  kind: "approval";
  id: string;
  action: string;
  summary: string;
  risk?: string;
  alwaysScope?: string;
  state: "pending" | ApprovalDecision | "timeout";
  startedAt: number;
  endedAt?: number;
  reason?: string;
}

export type Block = TextBlock | ThinkingBlockData | ThinkingProgressBlock | ToolBlock | ApprovalBlock | ImageBlock;

/** 用户消息里的一张图片（粘贴或拖入）；data 为 base64（不含 data: 前缀）。 */
export interface ImageAttachment {
  name: string;
  mimeType: string;
  data: string;
  dataUrl: string;
}

export interface ImageBlock {
  kind: "image";
  name: string;
  mimeType: string;
  dataUrl: string;
}

export type CoreName = "pi" | "gaiacpp";

export interface ChatMessage {
  id: string;
  role: Role;
  blocks: Block[];
  ts: number;
  streaming?: boolean;
}

export type RuntimeState =
  | "stopped"
  | "starting"
  | "ready"
  | "busy"
  | "restarting"
  | "failed";

export type OrbState = "idle" | "listening" | "thinking" | "speaking";

export interface CommandContext {
  input: string;
  appendSystem: (text: string) => void;
  appendCard: (title: string, body: string) => void;
  clear: () => void;
  quit: () => void;
}
