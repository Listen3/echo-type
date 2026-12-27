/// <reference lib="es2022.intl" />

// Segment once per translation, then reuse the same break opportunities while fitting fonts.
const wordBreaker = typeof Intl.Segmenter === "function"
  ? new Intl.Segmenter("zh", { granularity: "word" }) : null;
const cjk = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}、，。！？：；（）《》「」『』【】]/u;
const pairs: Record<string, string> = { "“": "”", "「": "」", "『": "』", "《": "》", "（": "）", "【": "】", "(": ")" };
const opening = /[(“‘（【《「『$¥￥€£]$/u;
const closing = /^[,.;:!?%‰°)。，、；：！？％）】》」』”’]/u;
const clause = /[。！？；：，、.!?;:,][）】》」』”’)]?$/u;
const connector = /^(?:并|而|但|以|或|及|再|然后|and |or |but |with |to )/iu;
const unit = /^(?:美元|欧元|英镑|人民币|元|万|亿|个|台|天|次|项|年|月|日|小时|分钟|秒|像素|(?:[KMGT]B|px|ms|USD|CNY)\b)/iu;

export function lineUnits(text: string): string[] {
  const parts: string[] = [];
  let start = 0, keepUntil = 0;
  const spans = wordBreaker?.segment(text) ?? text.matchAll(/\S/gu);
  for (const span of spans) {
    const i = span.index!;
    if (i < keepUntil) continue;
    // Keep short quoted UI labels and parenthesized identifiers intact.
    const close = pairs[text[i]];
    if (close) {
      const end = text.slice(i, i + 18).indexOf(close);
      if (end > 0) keepUntil = i + end + 1;
    }
    if (!i || /\s/u.test(text[i])) continue;
    const left = text.slice(start, i).trimEnd();
    const right = text.slice(i);
    // Never introduce a break inside a Latin word, URL, version or keyboard shortcut.
    if (!/\s/u.test(text[i - 1]) && !cjk.test(text[i - 1]) && !cjk.test(text[i])) continue;
    if (opening.test(left) || closing.test(right) || left.endsWith("+") || right.startsWith("+")) continue;
    if (/\d$/u.test(left) && unit.test(right)) continue;
    if (/^[（(]?[A-Z][a-zA-Z]*$/u.test(left) && /^v?\d/u.test(right)) continue;
    if (!start && /^\d+[.)、]$/u.test(left)) continue;
    parts.push(text.slice(start, i));
    start = i;
  }
  parts.push(text.slice(start));
  return parts;
}

// Find the fewest rows, then balance the unused space across them. Widths can
// vary with a hanging indent or an obstacle beside the final line.
export function wrapLines(parts: string[], widths: number[], measure: (value: string) => number, allowSplit = false): string[] | null {
  // A narrow last row can force a mid-word break even if every word fits the first row.
  if (allowSplit) {
    const intact = wrapLines(parts, widths, measure);
    if (intact) return intact;
    const breaker = typeof Intl.Segmenter === "function" ? new Intl.Segmenter() : null;
    parts = parts.flatMap(part => {
      const chunks: string[] = [];
      const chars = breaker ? Array.from(breaker.segment(part), s => s.segment) : Array.from(part);
      for (const char of chars) {
        const last = chunks.length - 1;
        if (last >= 0 && (opening.test(chunks[last]) || closing.test(char) || char === " ")) chunks[last] += char;
        else chunks.push(char);
      }
      return chunks;
    });
  }
  const n = parts.length;
  const prefix = [0], ends: number[] = [0];
  const space = measure(" ");
  for (const part of parts) {
    const end = prefix[prefix.length - 1] + measure(part.trimEnd());
    ends.push(end);
    prefix.push(end + (part.endsWith(" ") ? space : 0));
  }
  // Bound the reachable prefixes. A narrow row can still fit a word held
  // back from the row before it, even when the next word won't fit.
  let reach = 0;
  const limits: number[] = [];
  for (const width of widths) {
    const start = reach;
    while (reach < n && ends[reach + 1] - prefix[start] <= width) reach++;
    limits.push(reach);
    if (reach === n) break;
  }
  if (reach < n) return null;

  // A break is useful only if the remaining rows can hold the suffix.
  const earliest: number[] = [];
  let suffix = n;
  for (let row = limits.length - 1; row >= 0; row--) {
    earliest[row] = suffix;
    while (suffix && ends[earliest[row]] - prefix[suffix - 1] <= widths[row]) suffix--;
  }

  const breaks: number[][] = [];
  let scores = [0];
  for (let row = 0; row < limits.length; row++) {
    const next: number[] = [], from: number[] = [];
    const width = widths[row];
    const last = row === limits.length - 1;
    for (let j = Math.max(row + 1, earliest[row]); j <= limits[row]; j++) {
      const bonus = last ? 0 : clause.test(parts[j - 1].trimEnd()) ? 0.12 : connector.test(parts[j]) ? 0.05 : 0;
      for (let i = Math.min(j - 1, scores.length - 1); i >= row; i--) {
        const spare = width - (ends[j] - prefix[i]);
        if (spare < 0) break;
        if (scores[i] === undefined) continue;
        const cost = scores[i] + (spare / width) ** 2 - bonus;
        if (next[j] === undefined || cost < next[j]) {
          next[j] = cost;
          from[j] = i;
        }
      }
    }
    scores = next;
    breaks.push(from);
  }
  if (scores[n] === undefined) return null;
  const lines: string[] = [];
  let end = n;
  for (let row = breaks.length - 1; row >= 0; row--) {
    const start = breaks[row][end];
    lines[row] = parts.slice(start, end).join("").trimEnd();
    end = start;
  }
  return lines;
}
