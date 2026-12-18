import {
  activeCore,
  approvalMode,
  runtimeDetail,
  runtimeState,
  trayAvailable,
  trayDetail,
} from "../store";
import { call } from "../ipc";
import { setApprovalMode } from "../agent";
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
      {activeCore.value === "gaiacpp" && (
        <button
          type="button"
          class={`approval-mode-btn ${approvalMode.value}`}
          title={
            approvalMode.value === "auto"
              ? "当前自动审批，点击切换到手动确认"
              : "当前手动审批，点击切换到自动允许"
          }
          aria-label="切换审批模式"
          onClick={() => {
            void setApprovalMode(approvalMode.value === "auto" ? "manual" : "auto");
          }}
        >
          审批：{approvalMode.value === "auto" ? "自动" : "手动"}
        </button>
      )}
      <button
        class="icon-btn"
        type="button"
        aria-label="最小化"
        title="最小化"
        onClick={() => {
          void call("app_minimize").catch(() => undefined);
        }}
      >
        –
      </button>
      <button
        class="icon-btn close"
        type="button"
        aria-label={trayAvailable.value ? "隐藏到托盘" : "最小化"}
        title={trayAvailable.value ? "隐藏到托盘" : `最小化（${trayDetail.value || "托盘不可用"}）`}
        onClick={() => {
          void call("app_hide").catch(() => undefined);
        }}
      >
        ×
      </button>
      <button
        class="icon-btn quit"
        type="button"
        aria-label="退出简 Pi"
        title="退出简 Pi（彻底关闭程序）"
        onClick={() => {
          void call("app_quit").catch(() => undefined);
        }}
      >
        <svg
          width="15"
          height="15"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2.2"
          stroke-linecap="round"
          aria-hidden="true"
        >
          <path d="M12 2v10" />
          <path d="M18.36 6.64a9 9 0 1 1-12.73 0" />
        </svg>
      </button>
    </header>
  );
}
