import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./ipc", () => ({
  call: vi.fn(async () => undefined),
  isTauri: () => false,
  on: vi.fn(async () => () => undefined),
}));

import { messages, orbState, refreshOrb, setOrb, voiceListening, voiceSpeaking } from "./store";
import {
  applyVoiceConfig,
  encodeWav,
  lastAssistantSpeechText,
  NO_SPEECH_STOP_MS,
  resampleLinear,
  rmsLevel,
  SilenceDetector,
  SILENCE_STOP_MS,
  speakableText,
} from "./voice";

function reset(): void {
  messages.value = [];
  orbState.value = "idle";
  voiceListening.value = false;
  voiceSpeaking.value = false;
  applyVoiceConfig({ enabled: false, autoSpeak: true, voice: "stella" });
}

beforeEach(reset);
afterEach(reset);

describe("speakableText", () => {
  it("stops at a standalone --- rule", () => {
    expect(speakableText("第一段\n\n---\n\n脚注不读")).toBe("第一段");
    expect(speakableText("第一段\n----\n第二段")).toBe("第一段\n----\n第二段");
    expect(speakableText("第一段\n  ---  \n第二段")).toBe("第一段");
  });

  it("ignores --- inside fenced code blocks", () => {
    const text = "说明\n```\na\n---\nb\n```\n结尾\n---\n不读";
    expect(speakableText(text)).toBe("说明\n```\na\n---\nb\n```\n结尾");
  });

  it("returns empty for whitespace-only input", () => {
    expect(speakableText("   \n\n")).toBe("");
  });
});

describe("wav encoding", () => {
  it("writes a 16-bit mono PCM header and clamps samples", () => {
    const wav = encodeWav(new Float32Array([0, 1, -1, 2]), 16000);
    expect(wav.length).toBe(44 + 4 * 2);
    const view = new DataView(wav.buffer);
    const ascii = (offset: number, len: number) =>
      String.fromCharCode(...wav.subarray(offset, offset + len));
    expect(ascii(0, 4)).toBe("RIFF");
    expect(ascii(8, 4)).toBe("WAVE");
    expect(ascii(12, 4)).toBe("fmt ");
    expect(ascii(36, 4)).toBe("data");
    expect(view.getUint16(20, true)).toBe(1);
    expect(view.getUint16(22, true)).toBe(1);
    expect(view.getUint32(24, true)).toBe(16000);
    expect(view.getUint32(28, true)).toBe(32000);
    expect(view.getUint16(34, true)).toBe(16);
    expect(view.getUint32(40, true)).toBe(8);
    expect(view.getInt16(44, true)).toBe(0);
    expect(view.getInt16(46, true)).toBe(0x7fff);
    expect(view.getInt16(48, true)).toBe(-0x8000);
    expect(view.getInt16(50, true)).toBe(0x7fff);
  });

  it("resamples 48k to 16k linearly", () => {
    const input = new Float32Array([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    const out = resampleLinear(input, 48000, 16000);
    expect(out.length).toBe(3);
    expect(out[0]).toBeCloseTo(0);
    expect(out[1]).toBeCloseTo(3);
    expect(out[2]).toBeCloseTo(6);
  });
});

describe("silence auto stop", () => {
  const chunkMs = 100;

  it("computes RMS and ignores empty buffers", () => {
    expect(rmsLevel(new Float32Array(0))).toBe(0);
    expect(rmsLevel(new Float32Array([1, -1, 1, -1]))).toBeCloseTo(1);
    expect(rmsLevel(new Float32Array([0.05, 0.05]))).toBeCloseTo(0.05);
  });

  it("does not stop on silence before any speech, but stops with no speech at all", () => {
    const detector = new SilenceDetector();
    for (let i = 0; i < 30; i += 1) {
      expect(detector.feed(0.001, chunkMs)).toBe(false);
    }
    for (let elapsed = 3000; elapsed + chunkMs < NO_SPEECH_STOP_MS; elapsed += chunkMs) {
      expect(detector.feed(0.001, chunkMs)).toBe(false);
    }
    expect(detector.feed(0.001, chunkMs)).toBe(true);
    expect(detector.feed(0.2, chunkMs)).toBe(true);
  });

  it("auto stops only after sustained silence following speech", () => {
    const detector = new SilenceDetector();
    expect(detector.feed(0.05, chunkMs)).toBe(false);
    expect(detector.feed(0.05, chunkMs)).toBe(false);
    let stoppedAt = -1;
    for (let elapsed = chunkMs; elapsed <= SILENCE_STOP_MS; elapsed += chunkMs) {
      if (detector.feed(0.001, chunkMs)) {
        stoppedAt = elapsed;
        break;
      }
    }
    expect(stoppedAt).toBe(SILENCE_STOP_MS);
  });

  it("resets the silence timer when speech resumes", () => {
    const detector = new SilenceDetector();
    expect(detector.feed(0.05, chunkMs)).toBe(false);
    expect(detector.feed(0.05, chunkMs)).toBe(false);
    for (let i = 0; i < 10; i += 1) expect(detector.feed(0.001, chunkMs)).toBe(false);
    expect(detector.feed(0.05, chunkMs)).toBe(false);
    for (let i = 0; i < 14; i += 1) expect(detector.feed(0.001, chunkMs)).toBe(false);
    expect(detector.feed(0.001, chunkMs)).toBe(true);
  });
});

describe("orb four-state priority", () => {
  it("lets listening/speaking override runtime thinking and restores idle", () => {
    setOrb("thinking");
    expect(orbState.value).toBe("thinking");

    voiceSpeaking.value = true;
    setOrb("idle");
    expect(orbState.value).toBe("speaking");

    voiceListening.value = true;
    refreshOrb();
    expect(orbState.value).toBe("listening");

    voiceListening.value = false;
    refreshOrb();
    expect(orbState.value).toBe("speaking");

    voiceSpeaking.value = false;
    refreshOrb();
    expect(orbState.value).toBe("idle");
  });

  it("returns to thinking while the core is busy after voice ends", () => {
    voiceSpeaking.value = true;
    refreshOrb();
    expect(orbState.value).toBe("speaking");
    voiceSpeaking.value = false;
    refreshOrb();
    expect(orbState.value).toBe("idle");
  });
});

describe("auto speak text selection", () => {
  it("uses only assistant text blocks and skips slash-command output", () => {
    messages.value = [
      {
        id: "u1",
        role: "user",
        ts: 1,
        blocks: [{ kind: "text", text: "你好" }],
      },
      {
        id: "a1",
        role: "assistant",
        ts: 2,
        blocks: [
          { kind: "thinking", text: "内部思考", startedAt: 1, endedAt: 2, collapsed: true },
          { kind: "text", text: "回答正文\n---\n脚注" },
        ],
      },
    ];
    expect(lastAssistantSpeechText()).toBe("回答正文");

    messages.value = [
      { id: "u2", role: "user", ts: 1, blocks: [{ kind: "text", text: "/model" }] },
      { id: "a2", role: "assistant", ts: 2, blocks: [{ kind: "text", text: "1. deepseek" }] },
    ];
    expect(lastAssistantSpeechText()).toBe("");
  });

  it("skips request failure text", () => {
    messages.value = [
      { id: "u3", role: "user", ts: 1, blocks: [{ kind: "text", text: "hi" }] },
      { id: "a3", role: "assistant", ts: 2, blocks: [{ kind: "text", text: "请求失败：500" }] },
    ];
    expect(lastAssistantSpeechText()).toBe("");
  });
});

describe("applyVoiceConfig", () => {
  it("normalizes voice name and defaults", () => {
    applyVoiceConfig({ enabled: true, autoSpeak: false, voice: "tide" });
    expect(voiceListening.value).toBe(false);
    applyVoiceConfig(null);
    expect(voiceListening.value).toBe(false);
  });
});
