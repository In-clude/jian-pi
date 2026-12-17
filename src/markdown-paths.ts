// Markdown 把 \ 当作转义符：Windows 路径里的 \.、\_、\* 会被吃掉。
// 只保护看起来像 Windows 路径（盘符或 UNC 开头）的文本，避免改变正常的 Markdown 转义。
const PATH_START = /(?<![A-Za-z0-9_])(?:[A-Za-z]:\\|\\\\[^\s\\])/;
const FENCE = /^ {0,3}(`{3,}|~{3,})/;

function protectSegment(segment: string): string {
  const match = PATH_START.exec(segment);
  if (!match) return segment;
  // 双写反斜杠后，Marked 会把它们还原成字面的单个反斜杠。
  return segment.slice(0, match.index) + segment.slice(match.index).replace(/\\/g, "\\\\");
}

function protectLine(line: string): string {
  if (!line.includes("`")) return protectSegment(line);
  let out = "";
  let i = 0;
  while (i < line.length) {
    const tick = line.indexOf("`", i);
    if (tick < 0) {
      out += protectSegment(line.slice(i));
      break;
    }
    out += protectSegment(line.slice(i, tick));
    let run = 1;
    while (line[tick + run] === "`") run += 1;
    let close = -1;
    let j = tick + run;
    while (j < line.length) {
      const at = line.indexOf("`", j);
      if (at < 0) break;
      let k = at;
      while (line[k] === "`") k += 1;
      if (k - at === run) {
        close = at;
        break;
      }
      j = k;
    }
    if (close < 0) {
      // 没有配对的 inline code，按普通文本继续处理
      out += protectSegment(line.slice(tick));
      break;
    }
    out += line.slice(tick, close + run);
    i = close + run;
  }
  return out;
}

/** 保护普通文本中 Windows 路径的反斜杠；代码块和行内代码原样保留。 */
export function protectWindowsPaths(text: string): string {
  if (!text.includes("\\")) return text;
  let fence: { char: string; len: number } | null = null;
  const out: string[] = [];
  for (const line of text.split("\n")) {
    const fm = FENCE.exec(line);
    const marker = fm?.[1];
    if (fence) {
      out.push(line);
      if (
        fm &&
        marker &&
        marker.slice(0, 1) === fence.char &&
        marker.length >= fence.len &&
        line.slice(fm[0].length).trim() === ""
      ) {
        fence = null;
      }
      continue;
    }
    if (fm && marker) {
      fence = { char: marker.slice(0, 1), len: marker.length };
      out.push(line);
      continue;
    }
    if (/^(?: {4}|\t)/.test(line)) {
      out.push(line);
      continue;
    }
    out.push(protectLine(line));
  }
  return out.join("\n");
}
