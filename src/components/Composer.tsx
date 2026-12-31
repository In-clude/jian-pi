import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import {
  availableCommands,
  filterCommands,
  findCommand,
  type CommandSpec,
} from "../commands/registry";
import { parseSlashCommand } from "../commands/parse";
import { activeCore, dictation, voiceEnabled, voiceListening } from "../store";
import type { ImageAttachment } from "../types";
import { SlashMenu } from "./SlashMenu";

let attachmentSeq = 0;

function readImageFile(file: File): Promise<ImageAttachment> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error("读取图片失败"));
    reader.onload = () => {
      const dataUrl = String(reader.result ?? "");
      const comma = dataUrl.indexOf(",");
      if (!dataUrl.startsWith("data:") || comma < 0) {
        reject(new Error("读取图片失败"));
        return;
      }
      attachmentSeq += 1;
      const mimeType = file.type || dataUrl.slice(5, dataUrl.indexOf(";")) || "image/png";
      const ext = mimeType.split("/")[1]?.replace("jpeg", "jpg") || "png";
      resolve({
        name: `粘贴图片-${attachmentSeq}.${ext}`,
        mimeType,
        data: dataUrl.slice(comma + 1),
        dataUrl,
      });
    };
    reader.readAsDataURL(file);
  });
}

export function Composer({
  onSubmit,
  onMic,
}: {
  onSubmit: (text: string, images?: ImageAttachment[]) => void;
  onMic: () => void;
}) {
  const [text, setText] = useState("");
  const [attachments, setAttachments] = useState<ImageAttachment[]>([]);
  const [active, setActive] = useState(0);
  const [menuDismissed, setMenuDismissed] = useState(false);
  const areaRef = useRef<HTMLTextAreaElement>(null);

  const query = text.startsWith("/") ? text.slice(1) : "";
  const core = activeCore.value;
  const list = useMemo(() => filterCommands(query, core), [query, core]);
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

  function submit(value: string, images: ImageAttachment[] = attachments) {
    const v = value.trim();
    if (!v && images.length === 0) return;
    onSubmit(v, images.length > 0 ? images : undefined);
    setText("");
    setAttachments([]);
    setMenuDismissed(false);
  }

  async function onPaste(e: ClipboardEvent) {
    const data = e.clipboardData;
    if (!data) return;
    const files: File[] = [];
    for (const item of Array.from(data.items ?? [])) {
      if (item.kind === "file" && item.type.startsWith("image/")) {
        const file = item.getAsFile();
        if (file) files.push(file);
      }
    }
    if (files.length === 0) return;
    e.preventDefault();
    for (const file of files) {
      try {
        const image = await readImageFile(file);
        setAttachments((prev) => [...prev, image]);
      } catch {
        // 读不出来的图片直接忽略
      }
    }
  }

  function removeAttachment(index: number) {
    setAttachments((prev) => prev.filter((_, i) => i !== index));
    requestAnimationFrame(() => areaRef.current?.focus());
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
          commands={list}
          active={active}
          onHover={setActive}
          onPick={(cmd) => {
            if (cmd.args) pick(cmd);
            else submit(`/${cmd.name}`);
          }}
        />
      )}
      <div class="composer-box">
        {attachments.length > 0 && (
          <div class="composer-attachments">
            {attachments.map((image, index) => (
              <div class="composer-attachment" key={image.name + index}>
                <img src={image.dataUrl} alt={image.name} />
                <button
                  class="composer-attachment-remove"
                  title="移除图片"
                  onClick={() => removeAttachment(index)}
                >
                  ×
                </button>
              </div>
            ))}
          </div>
        )}
        <textarea
          ref={areaRef}
          value={text}
          rows={1}
          placeholder="输入消息，或 / 使用命令（可直接粘贴图片）"
          onInput={(e) => onInput((e.target as HTMLTextAreaElement).value)}
          onKeyDown={onKeyDown}
          onPaste={(e) => void onPaste(e as unknown as ClipboardEvent)}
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
            disabled={!text.trim() && attachments.length === 0}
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
