import { useEffect, useRef } from "preact/hooks";
import type { CommandSpec } from "../commands/registry";

export function SlashMenu({
  commands,
  active,
  onPick,
  onHover,
}: {
  commands: CommandSpec[];
  active: number;
  onPick: (cmd: CommandSpec) => void;
  onHover: (index: number) => void;
}) {
  const activeRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    activeRef.current?.scrollIntoView({ block: "nearest" });
  }, [active]);

  if (commands.length === 0) return null;

  return (
    <div class="slash-menu" role="listbox" aria-label="斜杠命令">
      {commands.map((cmd, i) => (
        <button
          key={`${cmd.source}:${cmd.name}`}
          ref={i === active ? activeRef : undefined}
          class={`slash-item ${i === active ? "active" : ""}`}
          role="option"
          aria-selected={i === active}
          onMouseEnter={() => onHover(i)}
          onMouseDown={(e) => {
            e.preventDefault();
            onPick(cmd);
          }}
        >
          <span class="slash-name">/{cmd.name}</span>
          {cmd.args && <span class="slash-args">{cmd.args}</span>}
          <span class={`slash-source src-${cmd.source}`}>{sourceLabel(cmd.source)}</span>
          <span class="slash-summary">{cmd.summary}</span>
        </button>
      ))}
    </div>
  );
}

function sourceLabel(source: CommandSpec["source"]): string {
  switch (source) {
    case "app":
      return "应用";
    case "pi":
      return "Pi";
    case "cli":
      return "CLI";
    case "extension":
      return "扩展";
    case "skill":
      return "技能";
    case "template":
      return "模板";
  }
}
