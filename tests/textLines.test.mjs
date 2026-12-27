import assert from "node:assert/strict";
import test from "node:test";
import { textLines } from "../src/screenshot/textLines.ts";

// Each interval is a stroke cluster on a white background. Include a few
// pixels from adjacent rows, as happens with padded detector boxes.
function screen(...strokes) {
  const canvas = { width: 500, height: 80 };
  const ctx = {
    canvas,
    getImageData(x, y, width, height) {
      const data = new Uint8ClampedArray(4 * width * height).fill(255);
      for (const [left, top, right, bottom] of strokes) {
        for (let j = Math.max(y, top); j < Math.min(y + height, bottom); j++) {
          for (let i = Math.max(x, left); i < Math.min(x + width, right); i++) {
            const p = ((j - y) * width + i - x) * 4;
            data.fill(0, p, p + 3);
          }
        }
      }
      return { data, width, height };
    },
  };
  return { ...canvas, getContext: () => ctx };
}

function label(text, centers = Array.from(text, (_, i) => 10 + i * 12)) {
  return { text, rect: { x: 4, y: 10, width: centers.at(-1) + 4, height: 24 }, centers, confidence: 0.95 };
}

test("crop to the current line, retain mixed content and measure the first word", () => {
  const image = screen([5, 10, 145, 12], [8, 14, 139, 31], [4, 33, 111, 34]);
  const [line] = textLines(image, [label("review一下试试效果")]);
  assert.equal(line.text, "review一下试试效果");
  assert.deepEqual(line.rect, { x: 8, y: 14, width: 131, height: 17 });
  assert.ok(line.words[0].width < line.rect.width);
});

test("a glyph in the icon gutter must not be erased with a menu label", () => {
  const image = screen([6, 14, 21, 31], [42, 14, 140, 31]);
  for (const name of ["□ File > Open", "凶 File > Save", "← Account"]) {
    const centers = Array.from(name, (_, i) => i === 0 ? 13 : 30 + 9 * i);
    const [line] = textLines(image, [label(name, centers)]);
    assert.equal(line.text, name.slice(2));
    assert.equal(line.rect.x, 42);
  }
});

test("wide monospaced spaces do not detach a real first character", () => {
  const image = screen([6, 14, 16, 30], [28, 14, 110, 30]);
  for (const name of ["不 支持手动备份", "用 Python 编写", "C language", "# save settings"]) {
    assert.equal(textLines(image, [label(name)])[0].text, name);
  }
});

test("keep list numbers on the bitmap and avoid treating prices as list markers", () => {
  const img = screen([6, 15, 22, 30], [42, 15, 140, 30]);
  const [line] = textLines(img, [label("1. Use settings")]);
  assert.equal(line.text, "Use settings");
  assert.equal(line.startsList, true);
  assert.equal(line.rect.x, 42);
  for (const name of ["19.99 USD", "8043012206)."]) {
    assert.equal(textLines(img, [label(name)])[0].text, name);
  }
});

test("keep Chinese single-character labels but ignore isolated toolbar symbols", () => {
  const img = screen([6, 15, 16, 30]);
  assert.deepEqual(textLines(img, ["开", "关", "→", "□"].map(s => label(s))).map(l => l.text), ["开", "关"]);
  const labels = ["品", "Dashboard", "Usage", "Settings"];
  assert.deepEqual(textLines(img, labels.map(s => label(s))).map(l => l.text), labels.slice(1));
});

test("a menu icon fused with Han text is excluded without requiring a space", () => {
  const img = screen([6, 15, 20, 30], [36, 13, 155, 31]);
  for (const [icon, text] of [["Q", "搜索操作"], ["凶", "文件>另存为"], ["器", "视图>布局"]]) {
    const centers = [13, ...Array.from(text, (_, i) => 46 + i * 20)];
    const [line] = textLines(img, [label(icon + text, centers)]);
    assert.equal(line.text, text);
    assert.equal(line.rect.x, 36);
    assert.equal(line.icon.x, 6);
    assert.equal(line.icon.width, 14);
  }
});

test("a separate OCR box over the icon is not sent as another menu item", () => {
  const img = screen([6, 15, 20, 30], [36, 13, 155, 31]);
  const icon = label("品", [13]);
  const entry = label("编辑>复制", [45, 65, 91, 118, 138]);
  entry.rect.x = 31;
  entry.rect.width = 125;
  const lines = textLines(img, [entry, icon]);
  assert.deepEqual(lines.map(l => l.text), ["编辑>复制"]);
  assert.equal(lines[0].rect.x, 36);
});

test("a repeated icon column supports a compact item with a narrower gap", () => {
  const image = screen([6, 15, 20, 30], [27, 13, 117, 31], [6, 45, 20, 60], [27, 43, 117, 61]);
  const a = label("打开文件", [37, 58, 80, 100]);
  const b = label("山下载文件", [13, 37, 58, 80, 100]);
  b.rect.y += 30;
  const rows = textLines(image, [a, b]);
  assert.deepEqual(rows.map(r => r.text), ["打开文件", "下载文件"]);
  assert.deepEqual(rows.map(r => r.rect.x), [27, 27]);
});

test("an on/off column is preserved in an otherwise English menu", () => {
  const image = screen([6, 15, 100, 30], [6, 45, 100, 60], [180, 15, 199, 30], [180, 45, 199, 60]);
  const rows = ["Wireless", "Backup", "Settings"].map(s => label(s));
  const status = ["开", "关"].map((s, i) => ({ ...label(s, [190]),
    rect: { x: 176, y: 10 + 30 * i, width: 26, height: 24 } }));
  assert.deepEqual(textLines(image, [...rows, ...status]).slice(-2).map(l => l.text), ["开", "关"]);
});
