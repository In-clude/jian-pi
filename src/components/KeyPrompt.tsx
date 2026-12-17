import { useEffect, useRef, useState } from "preact/hooks";
import { call } from "../ipc";
import { activeCore, appendSystem, keyPrompt } from "../store";

export function KeyPrompt() {
  const provider = keyPrompt.value;
  const [value, setValue] = useState("");
  const [busy, setBusy] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!provider) return;
    inputRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") keyPrompt.value = null;
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [provider]);

  if (!provider) return null;

  async function save() {
    if (!value.trim() || busy) return;
    setBusy(true);
    try {
      // Pi 对 OpenCode Zen 和 Go 只认 OPENCODE_API_KEY，两个入口存同一份凭据，后设置的覆盖先设置的。
      const secretName = provider === "opencode-go" ? "provider/opencode" : `provider/${provider}`;
      await call("secret_set", { name: secretName, value: value.trim() });
      await call("agent_restart").catch(() => undefined);
      const coreLabel = activeCore.value === "gaiacpp" ? "gaiacpp" : "Pi";
      appendSystem(`已保存 ${provider} 的 API Key（重启 ${coreLabel} 内核后生效）。`, "密钥");
      keyPrompt.value = null;
      setValue("");
    } catch (e) {
      appendSystem(String(e), "密钥保存失败");
    } finally {
      setBusy(false);
    }
  }

  return (
    <div
      class="key-overlay"
      role="dialog"
      aria-modal="true"
      aria-label="设置 API Key"
      onClick={(e) => {
        if (e.target === e.currentTarget) keyPrompt.value = null;
      }}
    >
      <div class="key-card">
        <div class="key-title">设置 {provider} API Key</div>
        <p class="muted">密钥只保存到 Windows 凭据管理器，不会写入对话或日志。</p>
        <input
          ref={inputRef}
          class="key-input"
          type="password"
          placeholder="粘贴 API Key"
          value={value}
          onInput={(e) => setValue((e.target as HTMLInputElement).value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void save();
            if (e.key === "Escape") keyPrompt.value = null;
          }}
        />
        <div class="key-actions">
          <button class="btn" onClick={() => (keyPrompt.value = null)}>
            取消
          </button>
          <button class="btn primary" disabled={!value.trim() || busy} onClick={() => void save()}>
            {busy ? "保存中…" : "保存并重启"}
          </button>
        </div>
      </div>
    </div>
  );
}
