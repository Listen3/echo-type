import type { TextBlock, TextLine } from "./render";

const han = /\p{Script=Han}/u;
const listOrCode = /^(?:[-*•·▪]|\d+[.)、]|https?:\/\/)|[{}=]|\s\|\s/u;

function continues(previous: TextLine, next: TextLine) {
  const a = previous.rect, b = next.rect;
  const gap = b.y - a.y - a.height;
  const height = Math.max(a.height, b.height);
  if (gap < 0 || gap > height * 0.85 || Math.abs(a.x - b.x) > height * 0.45 ||
      Math.abs(a.height - b.height) > height * 0.3 || b.width > a.width + height * 1.5) return false;
  if (/[.!?。！？：:;；]$/u.test(previous.text) || listOrCode.test(previous.text) || listOrCode.test(next.text)) {
    return false;
  }
  if (han.test(previous.text)) {
    const wraps = /[，、]$/u.test(previous.text) || (previous.text.match(/\p{Script=Han}/gu)?.length ?? 0) >= 12;
    return wraps && han.test(next.text);
  }
  const linked = /\b(?:and|or|for|of|the|to)$/i.test(previous.text) ||
    (previous.text.includes(" > ") && next.text.includes(" > "));
  return previous.text.split(/\s+/).length >= 5 && (/^\p{Ll}/u.test(next.text) ||
    (linked && /^\p{Lu}/u.test(next.text)));
}

// Join wrapped prose for translation while keeping the original line boxes for painting.
export function groupWrappedLines(lines: TextLine[]): TextBlock[] {
  const groups: TextBlock[] = [];
  for (const line of lines) {
    let index = -1;
    for (let i = groups.length - 1; i >= 0; i--) {
      const group = groups[i];
      const previous = group.lines ? group.lines[group.lines.length - 1] : group;
      if (previous.rect.x + previous.rect.width <= line.rect.x ||
          line.rect.x + line.rect.width <= previous.rect.x) continue;
      if (continues(previous, line) && group.text.length + line.text.length < 1500) index = i;
      break;
    }
    if (index < 0) {
      groups.push(line);
      continue;
    }
    const match = groups[index];
    const separator = /[\p{Script=Han}，、-]$/u.test(match.text) ? "" : " ";
    const a = match.rect, b = line.rect;
    const x = Math.min(a.x, b.x);
    groups[index] = {
      ...match,
      text: match.text + separator + line.text,
      lines: [...(match.lines ?? [match]), line],
      rect: { x, y: a.y, width: Math.max(a.x + a.width, b.x + b.width) - x, height: b.y + b.height - a.y },
    };
  }
  return groups;
}
