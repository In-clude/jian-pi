import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import {
  availableCommands,
  filterCommands,
  findCommand,
  type CommandSpec,
} from "../commands/registry";
import { parseSlashCommand } from "../commands/parse";
import { activeCore, dictation, voiceEnabled, voiceListening } from "../store";
import { SlashMenu } from "./SlashMenu";

export function Composer({
  onSubmit,
  onMic,
}: {
  onSubmit: (text: string) => void;
  onMic: () => void;
}) {
  const [text, setText] = useState("");
  const [active, setActive] = useState(0);
  const [menuDismissed, setMenuDismissed] = useState(false);
  const areaRef = useRef<HTMLTextAreaElement>(null);

  const query = text.startsWith("/") ? text.slice(1) : "";
  const core = activeCore.value;
  const list = useMemo(() => filterCommands(query, core).slice(0, 12), [query, core]);
  const menuOpen =
    text.startsWith("/") &&
    !menuDismissed &&
    !query.includes(" ") &&
    list.length > 0;

  useEffect(() => {
    setActive(0);
  }, [query, core]);

  useEffect(() => {
    const d = dictation.value;
    if (!d) return;
    dictation.value = null;
    setText((prev) => {
      if (!prev.trim()) return d.text;
      return prev.endsWith(" ") || prev.endsWith("\n") ? `${prev}${d.text}` : `${prev} ${d.text}`;
    });
    requestAnimationFrame(() => areaRef.current?.focus());
  }, [dictation.value]);

  useEffect(() => {
    const el = areaRef.current;
    if (!el) return;
    el.style.height = "0px";
    el.style.height = `${Math.min(el.scrollHeight, 180)}px`;
  }, [text]);

  function submit(value: string) {
    const v = value.trim();
    if (!v) return;
    onSubmit(v);
    setText("");
    setMenuDismissed(false);
  }

  function pick(cmd: CommandSpec) {
    const next = `/${cmd.name} `;
    setText(next);
    setMenuDismissed(true);
    requestAnimationFrame(() => areaRef.current?.focus());
  }

  function onKeyDown(e: KeyboardEvent) {
    if (menuOpen) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setActive((i) => (i + 1) % list.length);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setActive((i) => (i - 1 + list.length) % list.length);
        return;
      }
      if (e.key === "Tab" || e.key === "Enter") {
        e.preventDefault();
        const cmd = list[active];
        if (cmd) {
          if (cmd.args) pick(cmd);
          else submit(`/${cmd.name}`);
        }
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        setMenuDismissed(true);
        return;
      }
    }

    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      submit(text);
    }
  }

  function onInput(value: string) {
    setText(value);
    if (!value.startsWith("/")) setMenuDismissed(false);
  }

  return (
    <div class="composer">
      {menuOpen && (
        <SlashMenu
          query={query}
          core={core}
          active={active}
          onHover={setActive}
          onPick={(cmd) => {
            if (cmd.args) pick(cmd);
            else submit(`/${cmd.name}`);
          }}
        />
      )}
      <div class="composer-box">
        <textarea
          ref={areaRef}
          value={text}
          rows={1}
          placeholder="输入消息，或 / 使用命令"
          onInput={(e) => onInput((e.target as HTMLTextAreaElement).value)}
          onKeyDown={onKeyDown}
        />
        <div class="composer-actions">
          <button
            class={`icon-btn mic ${voiceListening.value ? "on" : ""}`}
            title={
              voiceListening.value
                ? "录音中：安静后自动停止，点击可提前结束"
                : voiceEnabled.value
                  ? "开始语音输入"
                  : "语音已关闭（/voice on 开启）"
            }
            onClick={onMic}
          >
            {voiceListening.value ? "■" : "◉"}
          </button>
          <button
            class="icon-btn send"
            title="发送"
            disabled={!text.trim()}
            onClick={() => submit(text)}
          >
            ↑
          </button>
        </div>
      </div>
      <div class="composer-hint">
        <span>
          <kbd>/</kbd> 命令
        </span>
        <span>
          <kbd>Enter</kbd> 发送 · <kbd>Shift+Enter</kbd> 换行
        </span>
        {text.startsWith("/") && !menuOpen && query.length > 0 && (
          <span class="muted">{findCommand(parseSlashCommand(text)?.name ?? "") ? "" : "未知命令"}</span>
        )}
        <span class="muted">{availableCommands(core).length} 个命令</span>
      </div>
    </div>
  );
}
