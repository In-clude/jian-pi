import { call, isTauri } from "./ipc";
import {
  appendSystem,
  dictation,
  messages,
  refreshOrb,
  voiceAutoSpeak,
  voiceBusy,
  voiceEnabled,
  voiceListening,
  voiceName,
  voiceSpeaking,
} from "./store";
import type { TextBlock } from "./types";

export const MAX_RECORD_SECONDS = 120;
export const TARGET_SAMPLE_RATE = 16000;
export const NO_SPEECH_STOP_MS = 8000;
export const SPEECH_START_MS = 120;
export const SILENCE_STOP_MS = 1500;
export const SPEECH_RMS_THRESHOLD = 0.015;
export const SILENCE_RMS_THRESHOLD = 0.008;

export function rmsLevel(samples: Float32Array): number {
  if (samples.length === 0) return 0;
  let sum = 0;
  for (let i = 0; i < samples.length; i += 1) {
    const value = samples[i] ?? 0;
    sum += value * value;
  }
  return Math.sqrt(sum / samples.length);
}

/**
 * 语音输入自动收尾：先确认检测到语音，再在持续安静后触发停止；
 * 一开始就没说话时也有独立的等待上限，避免一直占用麦克风。
 */
export class SilenceDetector {
  private heardSpeech = false;
  private speechMs = 0;
  private quietMs = 0;
  private elapsedMs = 0;
  private triggered = false;

  feed(rms: number, durationMs: number): boolean {
    if (this.triggered) return true;
    const duration = Number.isFinite(durationMs) ? Math.max(0, durationMs) : 0;
    const level = Number.isFinite(rms) ? Math.max(0, rms) : 0;
    this.elapsedMs += duration;
    if (!this.heardSpeech) {
      if (level >= SPEECH_RMS_THRESHOLD) {
        this.speechMs += duration;
      } else {
        this.speechMs = Math.max(0, this.speechMs - duration * 0.5);
      }
      if (this.speechMs >= SPEECH_START_MS) {
        this.heardSpeech = true;
        this.quietMs = 0;
      } else if (this.elapsedMs >= NO_SPEECH_STOP_MS) {
        this.triggered = true;
        return true;
      }
      return false;
    }
    if (level < SILENCE_RMS_THRESHOLD) {
      this.quietMs += duration;
    } else {
      this.quietMs = 0;
    }
    if (this.quietMs >= SILENCE_STOP_MS) {
      this.triggered = true;
      return true;
    }
    return false;
  }
}

/** 只朗读正文：跳过思考块（调用方只取 text 块），在独立 `---` 行处截断。 */
export function speakableText(text: string): string {
  const lines = text.split(/\r?\n/);
  const out: string[] = [];
  let fence: string | null = null;
  for (const line of lines) {
    const trimmed = line.trim();
    const fenceMatch = /^(`{3,}|~{3,})/.exec(trimmed);
    if (fenceMatch) {
      const marker = fenceMatch[1] ?? "```";
      if (fence === null) fence = marker[0] ?? "`";
      else if (trimmed.startsWith(fence.repeat(3))) fence = null;
      out.push(line);
      continue;
    }
    if (fence === null && trimmed === "---") break;
    out.push(line);
  }
  return out.join("\n").trim();
}

export function resampleLinear(
  samples: Float32Array,
  fromRate: number,
  toRate: number,
): Float32Array {
  if (fromRate <= 0 || toRate <= 0 || samples.length === 0) return new Float32Array(0);
  if (fromRate === toRate) return samples.slice();
  const ratio = fromRate / toRate;
  const length = Math.max(1, Math.round(samples.length / ratio));
  const out = new Float32Array(length);
  for (let i = 0; i < length; i += 1) {
    const pos = i * ratio;
    const idx = Math.floor(pos);
    const frac = pos - idx;
    const a = samples[Math.min(idx, samples.length - 1)] ?? 0;
    const b = samples[Math.min(idx + 1, samples.length - 1)] ?? 0;
    out[i] = a + (b - a) * frac;
  }
  return out;
}

function writeAscii(view: DataView, offset: number, text: string): void {
  for (let i = 0; i < text.length; i += 1) {
    view.setUint8(offset + i, text.charCodeAt(i));
  }
}

/** 16-bit PCM 单声道 WAV（DeepSeek ASR 只接受 WAV / Ogg Opus）。 */
export function encodeWav(samples: Float32Array, sampleRate: number): Uint8Array {
  const bytes = new Uint8Array(44 + samples.length * 2);
  const view = new DataView(bytes.buffer);
  writeAscii(view, 0, "RIFF");
  view.setUint32(4, 36 + samples.length * 2, true);
  writeAscii(view, 8, "WAVE");
  writeAscii(view, 12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  writeAscii(view, 36, "data");
  view.setUint32(40, samples.length * 2, true);
  for (let i = 0; i < samples.length; i += 1) {
    const clamped = Math.max(-1, Math.min(1, samples[i] ?? 0));
    const value =
      clamped < 0 ? Math.round(clamped * 0x8000) : Math.round(clamped * 0x7fff);
    view.setInt16(44 + i * 2, value, true);
  }
  return bytes;
}

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x4000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

interface ActiveRecorder {
  ctx: AudioContext;
  stream: MediaStream;
  source: MediaStreamAudioSourceNode;
  processor: ScriptProcessorNode;
  sink: GainNode;
  chunks: Float32Array[];
  sampleRate: number;
  timer: ReturnType<typeof setTimeout> | null;
}

let activeRecorder: ActiveRecorder | null = null;
let dictationSeq = 0;

export async function startRecording(onAutoStop: () => void): Promise<void> {
  if (activeRecorder) return;
  if (typeof navigator === "undefined" || !navigator.mediaDevices?.getUserMedia) {
    throw new Error("当前环境不支持麦克风录音");
  }
  const stream = await navigator.mediaDevices.getUserMedia({
    audio: {
      channelCount: 1,
      echoCancellation: true,
      noiseSuppression: true,
      autoGainControl: true,
    },
  });
  const win = window as unknown as {
    AudioContext?: typeof AudioContext;
    webkitAudioContext?: typeof AudioContext;
  };
  const AudioCtor = win.AudioContext ?? win.webkitAudioContext;
  if (!AudioCtor) {
    stream.getTracks().forEach((track) => track.stop());
    throw new Error("当前环境不支持 Web Audio");
  }
  const ctx = new AudioCtor();
  const source = ctx.createMediaStreamSource(stream);
  const processor = ctx.createScriptProcessor(4096, 1, 1);
  const sink = ctx.createGain();
  sink.gain.value = 0;
  const rec: ActiveRecorder = {
    ctx,
    stream,
    source,
    processor,
    sink,
    chunks: [],
    sampleRate: ctx.sampleRate,
    timer: null,
  };
  const detector = new SilenceDetector();
  let autoStopRequested = false;
  const requestAutoStop = () => {
    if (autoStopRequested) return;
    autoStopRequested = true;
    onAutoStop();
  };
  processor.onaudioprocess = (event) => {
    const data = event.inputBuffer.getChannelData(0);
    rec.chunks.push(new Float32Array(data));
    const durationMs = (data.length / rec.sampleRate) * 1000;
    if (detector.feed(rmsLevel(data), durationMs)) requestAutoStop();
  };
  source.connect(processor);
  processor.connect(sink);
  sink.connect(ctx.destination);
  rec.timer = setTimeout(requestAutoStop, MAX_RECORD_SECONDS * 1000);
  activeRecorder = rec;
}

export async function stopRecording(): Promise<Uint8Array | null> {
  const rec = activeRecorder;
  activeRecorder = null;
  if (!rec) return null;
  if (rec.timer !== null) clearTimeout(rec.timer);
  rec.processor.onaudioprocess = null;
  try {
    rec.source.disconnect();
  } catch {
    // 已断开时忽略
  }
  try {
    rec.processor.disconnect();
  } catch {
    // 已断开时忽略
  }
  try {
    rec.sink.disconnect();
  } catch {
    // 已断开时忽略
  }
  rec.stream.getTracks().forEach((track) => track.stop());
  try {
    await rec.ctx.close();
  } catch {
    // 已关闭时忽略
  }
  let total = 0;
  for (const chunk of rec.chunks) total += chunk.length;
  if (total === 0 || total / rec.sampleRate < 0.3) return null;
  const merged = new Float32Array(total);
  let offset = 0;
  for (const chunk of rec.chunks) {
    merged.set(chunk, offset);
    offset += chunk.length;
  }
  const pcm = resampleLinear(merged, rec.sampleRate, TARGET_SAMPLE_RATE);
  return encodeWav(pcm, TARGET_SAMPLE_RATE);
}

export async function transcribeWav(
  wav: Uint8Array,
): Promise<{ text: string; durationMs: number }> {
  const data = await call<unknown>("voice_transcribe", { audioBase64: bytesToBase64(wav) });
  const rec = data !== null && typeof data === "object" ? (data as Record<string, unknown>) : null;
  return {
    text: typeof rec?.text === "string" ? rec.text : "",
    durationMs: typeof rec?.durationMs === "number" ? rec.durationMs : 0,
  };
}

/** 停止录音并把识别结果放进输入框（不自动发送，留给用户确认/编辑）。 */
export async function finishVoiceInput(): Promise<void> {
  if (!voiceListening.value) return;
  voiceListening.value = false;
  refreshOrb();
  let wav: Uint8Array | null = null;
  try {
    wav = await stopRecording();
  } catch (e) {
    appendSystem(`停止录音失败：${String(e)}`, "语音");
    return;
  }
  if (!wav) {
    appendSystem("录音太短或没有采集到声音。", "语音");
    return;
  }
  if (!isTauri()) {
    appendSystem("浏览器预览模式：DeepSeek 语音识别不可用。", "语音");
    return;
  }
  voiceBusy.value = true;
  try {
    const result = await transcribeWav(wav);
    const text = result.text.trim();
    if (!text) {
      appendSystem("没有识别到语音内容。", "语音");
      return;
    }
    dictationSeq += 1;
    dictation.value = { text, seq: dictationSeq };
  } catch (e) {
    appendSystem(`语音识别失败：${String(e)}`, "语音");
  } finally {
    voiceBusy.value = false;
  }
}

let currentAudio: HTMLAudioElement | null = null;
let currentAudioUrl: string | null = null;
let cancelCurrentPlayback: (() => void) | null = null;
let speakToken = 0;

function cleanupAudio(): void {
  if (currentAudio) {
    currentAudio.onended = null;
    currentAudio.onerror = null;
    currentAudio.pause();
    currentAudio.src = "";
    currentAudio = null;
  }
  if (currentAudioUrl) {
    URL.revokeObjectURL(currentAudioUrl);
    currentAudioUrl = null;
  }
}

export function stopSpeaking(): void {
  speakToken += 1;
  const cancel = cancelCurrentPlayback;
  cancelCurrentPlayback = null;
  cancel?.();
  cleanupAudio();
  if (voiceSpeaking.value) {
    voiceSpeaking.value = false;
    refreshOrb();
  }
}

/**
 * 只调用 DeepSeek 在线 TTS；失败直接抛错，不回退本地/系统 TTS。
 * 返回的 Promise 在播放结束、被 stopSpeaking 打断或失败时结束。
 */
export async function speakText(text: string, voice?: "stella" | "tide"): Promise<void> {
  const speakable = speakableText(text);
  if (!speakable) return;
  if (!isTauri()) throw new Error("浏览器预览模式：DeepSeek 语音合成不可用");
  stopSpeaking();
  const token = speakToken;
  const buffer = await call<ArrayBuffer>("voice_tts", {
    text: speakable,
    voice: voice ?? voiceName.value,
  });
  if (token !== speakToken) return;
  const blob = new Blob([new Uint8Array(buffer)], { type: "audio/wav" });
  const url = URL.createObjectURL(blob);
  const audio = new Audio(url);
  currentAudio = audio;
  currentAudioUrl = url;
  voiceSpeaking.value = true;
  refreshOrb();
  await new Promise<void>((resolve, reject) => {
    let settled = false;
    let cancel: () => void = () => undefined;
    const finish = (error?: unknown) => {
      if (settled) return;
      settled = true;
      if (cancelCurrentPlayback === cancel) cancelCurrentPlayback = null;
      if (currentAudio === audio) cleanupAudio();
      if (voiceSpeaking.value) {
        voiceSpeaking.value = false;
        refreshOrb();
      }
      if (error !== undefined) {
        reject(error instanceof Error ? error : new Error(String(error)));
      } else {
        resolve();
      }
    };
    cancel = () => finish();
    cancelCurrentPlayback = cancel;
    audio.onended = () => finish();
    audio.onerror = () => finish(new Error("音频播放失败"));
    void audio.play().catch((e: unknown) => finish(e));
  });
}

export function lastAssistantSpeechText(): string {
  const list = messages.value;
  for (let i = list.length - 1; i >= 0; i -= 1) {
    const m = list[i];
    if (!m || m.role === "system") continue;
    // 最后一条用户消息之后没有助手正文（例如空的 final）就不朗读，避免重读上一轮。
    if (m.role === "user") return "";
    const prevUser = list
      .slice(0, i)
      .reverse()
      .find((x) => x.role === "user");
    const userText = prevUser
      ? prevUser.blocks
          .filter((b): b is TextBlock => b.kind === "text")
          .map((b) => b.text)
          .join("\n")
          .trim()
      : "";
    // 斜杠命令（如 /model、/help）的输出不朗读。
    if (userText.startsWith("/")) return "";
    const text = m.blocks
      .filter((b): b is TextBlock => b.kind === "text")
      .map((b) => b.text)
      .join("\n");
    if (text.trim().startsWith("请求失败")) return "";
    return speakableText(text);
  }
  return "";
}

export async function maybeSpeakAssistantReply(): Promise<void> {
  if (!voiceEnabled.value || !voiceAutoSpeak.value) return;
  const text = lastAssistantSpeechText();
  if (!text) return;
  try {
    await speakText(text);
  } catch (e) {
    appendSystem(`朗读失败：${String(e)}`, "语音");
  }
}

export function applyVoiceConfig(raw: unknown): void {
  const rec = raw !== null && typeof raw === "object" ? (raw as Record<string, unknown>) : null;
  if (!rec) return;
  voiceEnabled.value = rec.enabled === true;
  voiceAutoSpeak.value = rec.autoSpeak !== false;
  voiceName.value = rec.voice === "tide" ? "tide" : "stella";
}

/** 退出或重启内核前清理：停录音、停朗读。 */
export async function disposeVoice(): Promise<void> {
  stopSpeaking();
  if (activeRecorder) {
    try {
      await stopRecording();
    } catch {
      // 忽略清理错误
    }
  }
  if (voiceListening.value) {
    voiceListening.value = false;
    refreshOrb();
  }
}
