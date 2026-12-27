import type { TextBlock, TextLine } from "./render";

const cjk = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]/u;
const list = /^(?:[•●▪·*]|[-–—]\s|\d+[.．](?!\d)|[（(]?[\d一二三四五六七八九十]+[、)）]|[A-Za-z]\)\s)/u;
const code = /^(?:https?:\/\/|[\x60#>])|[{}=]|\s\|\s/iu;
const sentenceEnd = /[.．!?。！？：:;；][”’」』"']?$/u;
const lowerWord = /^(?:\(|\p{Sc}?\d[\d,.]*\s)?\p{Ll}/u;
const pathSeparator = /[>＞›]/u;

function lastLine(group: TextBlock) {
  return group.lines ? group.lines[group.lines.length - 1] : group;
}

function continues(group: TextBlock, next: TextLine, lines: TextLine[]) {
  const previous = lastLine(group);
  const a = previous.rect, b = next.rect;
  const h = Math.max(a.height, b.height);
  const gap = b.y - a.y - a.height;
  // OCR boxes can overlap slightly around descenders and full-width punctuation.
  const clause = /[,，、]/u.test(previous.text);
  const connector = /\b(?:and|or|for|of|the|to|with|from|by|on|in|as|using)$/iu.test(previous.text);
  const maxGap = clause || (connector && lowerWord.test(next.text)) ? Math.ceil(h * 1.15) : h;
  if (gap < -h * 0.2 || gap > maxGap || Math.min(a.height, b.height) < h * 0.7) return false;
  // A wrapped example such as "(e.g." + "123456)." is neither a full stop nor a new list item.
  const closesParen = /[(（][^()（）]*$/u.test(previous.text) && /^[^()（）]*[)）]/u.test(next.text);
  if (next.icon || next.startsList || code.test(previous.text) || code.test(next.text)) return false;
  if (!closesParen && (list.test(next.text) || sentenceEnd.test(previous.text))) return false;

  const dx = b.x - a.x;
  const hasCjk = cjk.test(previous.text);
  // A row pushed aside by an icon can return to the original margin.
  const returning = group.lines && /[,，、]$/u.test(previous.text) && Math.abs(b.x - group.rect.x) <= 0.6 * h;
  const firstIndent = (!group.lines || returning) && hasCjk && dx < -0.6 * h && dx >= -2.6 * h;
  const item = previous.startsList || list.test(previous.text);
  const hanging = (item || /[,，、]$/u.test(previous.text)) && dx > 0 && dx <= 2.6 * h;
  if (Math.abs(dx) > h * 0.6 && !firstIndent && !hanging) return false;
  if (group.lines) {
    const pitch = (a.y - group.rect.y) / (group.lines.length - 1);
    if (b.y - a.y > pitch + 0.45 * h) return false;
  }
  // Don't attach a full-width line above/below two columns to just one of them.
  if (lines.some(({ rect }) => {
    if (rect === a || rect === b || rect.width < 4 * h) return false;
    const middle = rect.y + rect.height / 2;
    return (middle > a.y && middle < a.y + a.height && rect.x < b.x + b.width && rect.x + rect.width > b.x) ||
      (middle > b.y && middle < b.y + b.height && rect.x < a.x + a.width && rect.x + rect.width > a.x);
  })) return false;

  if (closesParen) return true;
  // Short menu paths are labels. A long instruction containing a path
  // can wrap in the middle of a multi-word menu item.
  if (pathSeparator.test(previous.text)) {
    const lead = previous.text.split(pathSeparator, 1)[0].trim();
    if (lead.split(/\s+/).length < 4) return false;
    if (pathSeparator.test(next.text)) return b.width < a.width * 0.7;
  }
  const nextCjk = cjk.test(next.text);
  const identifier = /^[A-Z](?:\w*\s+v?\d|\w*[a-z][A-Z])/u.test(next.text);
  const number = /^\p{Sc}?\d+\b/u.test(next.text);
  // A comma alone doesn't connect parallel translations in different scripts.
  if (!hasCjk && cjk.test(next.text[0])) return false;
  if (hasCjk && !nextCjk && !identifier && !number) return false;
  if (/[,，、（(「“]$|\p{L}[-\u00ad]$/u.test(previous.text) ||
      (clause && hasCjk && /^[A-Za-z]/.test(next.text) && nextCjk) ||
      (/[为至达约]$/u.test(previous.text) && number)) return true;

  // Compare the actual first word to the space left in this column. A long
  // English word can force a wrap even when the preceding line looks short.
  const spare = Math.max(group.rect.x + group.rect.width, b.x + b.width) - (a.x + a.width);
  const wordWidth = next.words[0]?.width ?? 0;
  if (!hanging && spare > Math.max(h * 2.25, wordWidth + h * 0.3)) return false;

  if (hasCjk) {
    // Unlike English descenders, CJK ink height stays similar across a
    // full line. A smaller explanatory line usually follows a heading.
    if (!group.lines && b.height < a.height * 0.85 && b.width >= 5 * h &&
        !/[a-z]/i.test(previous.text + next.text)) return false;
    if (identifier && sentenceEnd.test(next.text)) return true;
    if (!nextCjk || previous.text.length < (item || group.lines ? 5 : 7)) return false;
    return firstIndent || clause || /[，。、！？]/u.test(next.text) || a.width >= 13 * h ||
      (/[A-Za-z]/.test(previous.text) && (!!group.lines || /[A-Za-z]|^\d+\.\d/u.test(next.text))) ||
      (previous.text.match(/\p{Script=Han}/gu)?.length ?? 0) >= 12;
  }
  // Very narrow columns can fit only two words. Another aligned line at
  // the same pitch gives stronger evidence of prose than the word count.
  const words = previous.text.split(/\s+/).length;
  if (words < 2 && !group.lines) return false;
  const paragraph = !!group.lines || lines.some(line =>
    Math.abs(line.rect.y - b.y - (b.y - a.y)) < h * 0.35 && Math.abs(line.rect.x - b.x) < h * 0.5 &&
    !line.startsList && lowerWord.test(line.text) && (words >= 4 || /[,.]/u.test(next.text + line.text)));
  const prose = item || paragraph || words >= 5 || (words >= 4 && a.width >= 9 * h) ||
    (words >= 3 && /[,.]/u.test(next.text));
  if (!prose && !connector) return false;
  if (number) return connector || (lowerWord.test(next.text) && (paragraph || /\.$/.test(next.text)));
  if (identifier || lowerWord.test(next.text)) return true;
  return (connector && (/\.$/u.test(next.text) || /^[A-Z]\w+\s[A-Z]/u.test(next.text))) ||
    (paragraph && /\b[A-Z]\w+$/u.test(previous.text) && /^[A-Z]/u.test(next.text));
}

function joinLines(text: string, next: string) {
  const tight = /[-\u00ad（(「“]$/u.test(text) || /^[，。、！？；：)）」”]/u.test(next) ||
    ((cjk.test(text.slice(-1)) || /[，、]$/u.test(text)) && cjk.test(next[0]));
  return text.replace(/\u00ad$/u, "") + (tight ? "" : " ") + next;
}

// Match the nearest overlapping row in the same column, even when OCR
// interleaves columns. Preserve each source line for erasure and layout.
export function groupWrappedLines(lines: TextLine[]): TextBlock[] {
  const groups: TextBlock[] = [];
  for (const line of [...lines].sort((a, b) => a.rect.y - b.rect.y || a.rect.x - b.rect.x)) {
    const b = line.rect;
    let index = -1;
    for (let i = 0; i < groups.length; i++) {
      const a = lastLine(groups[i]).rect;
      if (a.x + a.width <= b.x || b.x + b.width <= a.x) continue;
      if (index < 0 || a.y > lastLine(groups[index]).rect.y) index = i;
    }
    const match = groups[index];
    if (!match || match.text.length + line.text.length >= 1500 || !continues(match, line, lines)) {
      groups.push(line);
      continue;
    }
    const a = match.rect;
    const x = Math.min(a.x, b.x);
    groups[index] = {
      ...match,
      lines: [...(match.lines ?? [match]), line],
      text: joinLines(match.text, line.text),
      rect: { x, y: a.y, width: Math.max(a.x + a.width, b.x + b.width) - x, height: b.y + b.height - a.y },
    };
  }
  return groups;
}
