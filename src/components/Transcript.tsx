import { useEffect, useRef, useState } from "preact/hooks";
import type { ApprovalBlock, ApprovalDecision, ChatMessage } from "../types";
import { Markdown } from "./Markdown";

export function ThinkingView({
  text,
  startedAt,
  endedAt,
  collapsed,
  onToggle,
}: {
  text: string;
  startedAt: number;
  endedAt?: number;
  collapsed: boolean;
  onToggle: () => void;
}) {
  const seconds = Math.max(0, Math.round(((endedAt ?? Date.now()) - startedAt) / 1000));
  return (
    <div class={`thinking ${collapsed ? "collapsed" : ""}`}>
      <button class="thinking-head" aria-expanded={!collapsed} onClick={onToggle}>
        <span class="chevron">{collapsed ? "▸" : "▾"}</span>
        <span>{endedAt ? `思考了 ${seconds} 秒` : `思考中… ${seconds}s`}</span>
        <span class="muted">{text.length} 字</span>
      </button>
      {!collapsed && <div class="thinking-body">{text}</div>}
    </div>
  );
}

export function MessageView({
  message,
  onToggleThinking,
  onApprovalDecision,
}: {
  message: ChatMessage;
  onToggleThinking: (messageId: string, index: number) => void;
  onApprovalDecision: (confirmId: string, decision: ApprovalDecision) => void;
}) {
  const [expandedTool, setExpandedTool] = useState<Record<string, boolean>>({});
  const roleLabel =
    message.role === "user" ? "你" : message.role === "assistant" ? "简 Pi" : "系统";

  return (
    <article class={`msg msg-${message.role}`}>
      <div class="msg-role">{roleLabel}</div>
      <div class="msg-body">
        {message.blocks.map((block, i) => {
          if (block.kind === "text") {
            if (message.role === "assistant") {
              return <Markdown key={i} text={block.text} />;
            }
            return (
              <div key={i} class="text-block">
                {block.text}
              </div>
            );
          }
          if (block.kind === "thinking") {
            return (
              <ThinkingView
                key={i}
                text={block.text}
                startedAt={block.startedAt}
                endedAt={block.endedAt}
                collapsed={block.collapsed}
                onToggle={() => onToggleThinking(message.id, i)}
              />
            );
          }
          if (block.kind === "approval") {
            return (
              <ApprovalView
                key={`approval-${block.id}`}
                block={block}
                onDecision={onApprovalDecision}
              />
            );
          }
          const open = expandedTool[block.id] ?? false;
          return (
            <div key={block.id} class={`tool ${block.state}`}>
              <button
                class="tool-head"
                aria-expanded={open}
                onClick={() => setExpandedTool((s) => ({ ...s, [block.id]: !open }))}
              >
                <span class="tool-name">{block.name}</span>
                <span class="tool-state">
                  {block.state === "running" ? "运行中" : block.state === "ok" ? "完成" : "失败"}
                </span>
              </button>
              {open && (
                <pre class="tool-body">
                  {block.args ? JSON.stringify(block.args, null, 2) : ""}
                  {block.result ? `\n${block.result}` : ""}
                </pre>
              )}
            </div>
          );
        })}
      </div>
    </article>
  );
}

function riskLabel(risk: string | undefined): string {
  switch (risk) {
    case "read":
      return "读取";
    case "write":
      return "写入";
    case "execute":
      return "执行";
    default:
      return risk ?? "";
  }
}

function approvalResolvedLabel(block: ApprovalBlock): string {
  switch (block.state) {
    case "allow":
      return block.reason === "auto" ? "已自动允许（自动模式）" : "已允许一次";
    case "always":
      return "本次会话始终允许";
    case "deny":
      return "已拒绝";
    case "timeout":
      if (block.reason === "timeout") return "等待超时，已自动拒绝";
      return "审批已取消（不会执行）";
    default:
      return "";
  }
}

function ApprovalView({
  block,
  onDecision,
}: {
  block: ApprovalBlock;
  onDecision: (confirmId: string, decision: ApprovalDecision) => void;
}) {
  const pending = block.state === "pending";
  return (
    <div class={`approval state-${block.state}`} role="group" aria-label="操作审批">
      <div class="approval-head">
        <span class="approval-title">
          {block.reason === "auto" ? "自动允许" : "需要确认"} · {block.action}
        </span>
        {block.risk && <span class="approval-risk">{riskLabel(block.risk)}</span>}
      </div>
      <div class="approval-summary">{block.summary || "（无摘要）"}</div>
      {pending ? (
        <div class="approval-actions">
          <button
            type="button"
            class="btn approval-allow"
            onClick={() => onDecision(block.id, "allow")}
          >
            允许一次
          </button>
          <button
            type="button"
            class="btn approval-deny"
            onClick={() => onDecision(block.id, "deny")}
          >
            拒绝
          </button>
          <button
            type="button"
            class="btn approval-always"
            disabled={!block.alwaysScope}
            title={
              block.alwaysScope
                ? `本会话始终允许（范围：${block.alwaysScope}）`
                : "gaiacpp 未提供“始终允许”范围"
            }
            onClick={() => onDecision(block.id, "always")}
          >
            本次会话始终允许
          </button>
        </div>
      ) : (
        <div class="approval-resolved">{approvalResolvedLabel(block)}</div>
      )}
    </div>
  );
}

export function Transcript({
  messages,
  onToggleThinking,
  onApprovalDecision,
}: {
  messages: ChatMessage[];
  onToggleThinking: (messageId: string, index: number) => void;
  onApprovalDecision: (confirmId: string, decision: ApprovalDecision) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const lastLen = useRef(0);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const nearBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 120;
    const gainedMessage = messages.length !== lastLen.current;
    lastLen.current = messages.length;
    // 工具卡片、审批卡片和流式正文都在同一条消息里增长；只要用户贴近底部就跟随。
    if (gainedMessage || nearBottom) {
      el.scrollTop = el.scrollHeight;
    }
  }, [messages]);

  return (
    <div class="transcript" ref={ref}>
      {messages.length === 0 && (
        <div class="empty">
          <p>直接输入，或输入 <code>/</code> 使用命令。</p>
        </div>
      )}
      {messages.map((m) => (
        <MessageView
          key={m.id}
          message={m}
          onToggleThinking={onToggleThinking}
          onApprovalDecision={onApprovalDecision}
        />
      ))}
    </div>
  );
}
