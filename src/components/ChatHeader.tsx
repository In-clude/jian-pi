import { runtimeDetail, runtimeState, trayAvailable, trayDetail } from "../store";
import { call } from "../ipc";
import type { OrbState } from "../types";
import { Orb } from "./Orb";

const STATE_LABEL: Record<string, string> = {
  stopped: "未启动",
  starting: "启动中",
  ready: "就绪",
  busy: "工作中",
  restarting: "重启中",
  failed: "出错",
};

export function ChatHeader({ orb }: { orb: OrbState }) {
  return (
    <header class="header" data-tauri-drag-region>
      <div class="header-orb">
        <Orb state={orb} />
      </div>
      <div class="header-text" data-tauri-drag-region>
        <div class="title" data-tauri-drag-region>
          简 Pi
        </div>
        <div class="status" data-tauri-drag-region>
          <span class={`dot state-${runtimeState.value}`} />
          <span>{STATE_LABEL[runtimeState.value] ?? runtimeState.value}</span>
          <span class="status-detail" title={runtimeDetail.value}>
            {runtimeDetail.value}
          </span>
        </div>
      </div>
      <button
        class="icon-btn"
        title="最小化"
        onClick={() => {
          void call("app_minimize").catch(() => undefined);
        }}
      >
        –
      </button>
      <button
        class="icon-btn close"
        title={trayAvailable.value ? "隐藏到托盘" : `最小化（${trayDetail.value || "托盘不可用"}）`}
        onClick={() => {
          void call("app_hide").catch(() => undefined);
        }}
      >
        ×
      </button>
    </header>
  );
}
