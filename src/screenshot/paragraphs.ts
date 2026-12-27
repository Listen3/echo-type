import type { TextBlock, TextLine } from "./render";

const cjk = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]/u;
const list = /^(?:[•●▪·*]|[-–—]\s|\d+[.．](?!\d)|[（(]?[\d一二三四五六七八九十]+[、)）]|[A-Za-z]\)\s)/u;
const code = /^(?:https?:\/\/|[\x60#>])|[{}=]|\s\|\s/iu;
const sentenceEnd = /[.．!?。！？：:;；][”’」』"']?$/u;
const lowerWord = /^(?:\(|\p{Sc}?\d[\d,.]*\s)?\p{Ll}/u;
const pathSeparator = /[>＞›]/u;
const priceEnd = /\p{Sc}\s*\d[\d,.]*$/u;

function lastLine(group: TextBlock) {
  return group.lines ? group.lines[group.lines.length - 1] : group;
}

// Evaluate narrow columns as a whole. A line like "on this" or a short
// final word has very little evidence on its own, even at a regular pitch.
function sentenceLinks(lines: TextLine[]) {
  const links = new Map<TextLine, TextLine>();
  const label = (l: TextLine) => l.icon || l.startsList || list.test(l.text) ||
    pathSeparator.test(l.text) || code.test(l.text) || priceEnd.test(l.text);
  for (const [i, first] of lines.entries()) {
    if (links.has(first) || label(first) || sentenceEnd.test(first.text)) continue;
    const isCjk = cjk.test(first.text);
    if (isCjk ? first.text.length < 6 : !/^\p{Lu}/u.test(first.text)) continue;
    const run = [first];
    const a = first.rect;
    let pitch = 0, height = a.height;
    for (let j = i + 1; j < lines.length; j++) {
      const line = lines[j], b = line.rect;
      const dy = b.y - run[run.length - 1].rect.y;
      if (dy > Math.max(height, b.height) * 2.2) break;
      if (b.x >= a.x + a.width || b.x + b.width <= a.x) continue;
      if (line.separatorBefore || label(line) || Math.abs(b.x - a.x) > height * 0.45) break;
      if (isCjk ? !cjk.test(line.text) : !lowerWord.test(line.text)) break;
      height = Math.max(height, b.height);
      pitch ||= dy;
      if (pitch < height || Math.abs(dy - pitch) > height * 0.4) break;
      run.push(line);
      if (sentenceEnd.test(line.text)) break;
    }
    if (run.length < 3) continue;
    // Short status labels can be equally spaced and end in a period. Look
    // for a filled column, a clause, or a word long enough to force wrapping.
    const body = run.slice(0, -1);
    if (body.some(l => l.rect.height < height * 0.7)) continue;
    const tail = run[run.length - 1];
    const clipped = !isCjk && first.text.split(/\s+/).length >= 4 && body.some(l => l.nearRightEdge);
    if (!clipped && !/[.!?。！？][”’」』"']?$/u.test(tail.text)) continue;
    const clause = body.some(l => /[,，、]/u.test(l.text)) || /^[,，、]/u.test(tail.text);
    const prose = !isCjk && body.some(l => l.text.split(/\s+/).length >= 4 ||
      (!/\s/.test(l.text) && l.rect.width >= 4 * height));
    const width = Math.max(...run.map(l => l.rect.width));
    if (!clause && !prose) {
      // In a multi-column crop the page edge is often far away. Full CJK
      // rows sharing both margins can still establish a local column.
      const filled = isCjk && width >= 8 * height && body.every(l => width - l.rect.width < height * 0.5) &&
        lines.some(({ rect }) => Math.abs(rect.y - a.y) < height * 0.5 && rect.width >= 4 * height &&
          (rect.x >= a.x + a.width || rect.x + rect.width <= a.x));
      if ((!filled && !body.some(l => l.nearRightEdge)) || tail.rect.width >= width * 0.9) continue;
    }
    if (body.some((l, k) => width - l.rect.width >
        Math.max(1.5 * height, (run[k + 1].words[0]?.width ?? 0) + height * 0.4))) continue;
    for (let k = 1; k < run.length; k++) links.set(run[k], run[k - 1]);
  }
  return links;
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
  if (next.separatorBefore || next.icon || next.startsList || code.test(previous.text) || code.test(next.text)) return false;
  if (priceEnd.test(previous.text) && priceEnd.test(next.text)) return false;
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
  // A menu command may start the next line of a Chinese instruction.
  // Keep standalone paths and headings separate.
  if (hasCjk && /(?:点击|选择|打开|进入|使用|按下)$/u.test(previous.text) &&
      /^[A-Za-z][^>＞›]*[>＞›].*\p{Script=Han}.*[。！？]$/u.test(next.text)) return true;
  // A comma alone doesn't connect parallel translations in different scripts.
  if (!hasCjk && cjk.test(next.text[0])) return false;
  if (hasCjk && !nextCjk && !identifier && !number) return false;
  if (/[,，、（(「“]$|\p{L}[-\u00ad]$/u.test(previous.text) ||
      (clause && hasCjk && /^[A-Za-z]/.test(next.text) && nextCjk) ||
      (/[为至达约]$/u.test(previous.text) && number)) return true;

  // Don't glue just the last two items of a short, evenly spaced list
  // because only the final status has punctuation.
  if (!group.lines && !item && !connector && a.width < 10 * h &&
      lines.some(l => !sentenceEnd.test(l.text) && Math.abs(l.rect.x - a.x) < h * 0.5 &&
        Math.abs(a.y - l.rect.y - (b.y - a.y)) < h * 0.35 && Math.abs(l.rect.width - a.width) < h * 2)) return false;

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
  const words = previous.text.split(/\s+/).length;
  if (words < 2 && !group.lines) return false;
  const paragraph = !!group.lines;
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
  const ordered = [...lines].sort((a, b) => a.rect.y - b.rect.y || a.rect.x - b.rect.x);
  const links = sentenceLinks(ordered);
  for (const line of ordered) {
    const b = line.rect;
    let index = -1;
    for (let i = 0; i < groups.length; i++) {
      const a = lastLine(groups[i]).rect;
      if (a.x + a.width <= b.x || b.x + b.width <= a.x) continue;
      if (index < 0 || a.y > lastLine(groups[index]).rect.y) index = i;
    }
    const match = groups[index];
    if (!match || match.text.length + line.text.length >= 1500 ||
        (links.get(line) !== lastLine(match) && !continues(match, line, lines))) {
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
