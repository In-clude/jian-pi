import { useEffect, useRef, useState } from "preact/hooks";
import type { ChatMessage } from "../types";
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
}: {
  message: ChatMessage;
  onToggleThinking: (messageId: string, index: number) => void;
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

export function Transcript({
  messages,
  onToggleThinking,
}: {
  messages: ChatMessage[];
  onToggleThinking: (messageId: string, index: number) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const lastLen = useRef(0);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    if (messages.length !== lastLen.current) {
      lastLen.current = messages.length;
      el.scrollTop = el.scrollHeight;
    }
  }, [messages.length]);

  return (
    <div class="transcript" ref={ref}>
      {messages.length === 0 && (
        <div class="empty">
          <p>直接输入，或输入 <code>/</code> 使用命令。</p>
        </div>
      )}
      {messages.map((m) => (
        <MessageView key={m.id} message={m} onToggleThinking={onToggleThinking} />
      ))}
    </div>
  );
}
