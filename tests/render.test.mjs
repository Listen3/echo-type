import assert from "node:assert/strict";
import test from "node:test";
import { createTranslationRenderer } from "../src/screenshot/render.ts";

// Fixed font metrics isolate layout and sampled colors from system fonts.
function render({ background = 40, ink = [230, 230, 230], column = 240, gap = 5, icon } = {}) {
  const width = 360, height = 124;
  const pixels = new Uint8ClampedArray(width * height * 4).fill(background);
  function paint(rect, rgb) {
    for (let y = rect.y; y < rect.y + rect.height; y++) {
      for (let x = rect.x; x < rect.x + rect.width; x++) pixels.set(rgb, (y * width + x) * 4);
    }
  }
  const ctx = {
    getImageData(x, y, w, h) {
      const data = new Uint8ClampedArray(w * h * 4);
      for (let i = 0; i < h; i++) {
        const at = ((y + i) * width + x) * 4;
        data.set(pixels.subarray(at, at + 4 * w), i * w * 4);
      }
      return { data, width: w, height: h };
    },
    putImageData(img, x, y, left = 0, top = 0, w = img.width, h = img.height) {
      for (let i = top; i < top + h; i++) {
        const at = (i * img.width + left) * 4;
        pixels.set(img.data.subarray(at, at + w * 4), ((y + i) * width + x + left) * 4);
      }
    },
    fillRect(x, y, width, height) {
      paint({ x, y, width, height }, [background, background, background]);
    },
    measureText(text) {
      const px = Number(this.font.match(/([\d.]+)px/)[1]);
      const width = text.length * px / 2;
      return { width, actualBoundingBoxLeft: 0, actualBoundingBoxRight: width,
        actualBoundingBoxAscent: px * 0.75, actualBoundingBoxDescent: px * 0.25 };
    },
  };
  function line(text, x, y) {
    const rect = { x, y, width: text.length * 8, height: 16 };
    paint(rect, ink);
    return { text, rect, words: [rect], glyphs: [{ text, rect }] };
  }
  const main = line("Transfer status", 36, 54);
  if (icon) {
    main.icon = icon;
    paint(icon, [68, 68, 68]);
  }
  const rows = [main, line("Settings", column, 38 - gap), line("Backups", column, 70 + gap)];
  const renderer = createTranslationRenderer({ width, height, getContext: () => ctx }, rows);
  const target = {
    drawImage() {}, save() {}, restore() {}, beginPath() {}, rect() {}, clip() {},
    fillText(text) { this.text = text; },
  };
  renderer.update(0, "传输完成");
  renderer.draw({ getContext: () => target });
  assert.equal(target.text, "传输完成");
  return { font: target.font, color: target.fillStyle, pixels, width };
}

test("only controls that overlap the text column limit vertical growth", () => {
  const far = render({ gap: 32 });
  assert.equal(render().font, far.font);
  assert.notEqual(render({ column: 36 }).font, far.font);
});

test("faint text remains readable on dark and light backgrounds without recoloring links", () => {
  assert.equal(render({ ink: [70, 70, 70] }).color, "rgb(150 150 150)");
  assert.equal(render({ background: 255, ink: [225, 225, 225] }).color, "rgb(117 117 117)");
  assert.equal(render({ ink: [82, 146, 237] }).color, "rgb(82 146 237)");
});

test("background repair preserves a faint icon touching the original text", () => {
  const icon = { x: 20, y: 54, width: 16, height: 16 };
  const { pixels, width } = render({ icon });
  for (let y = 54; y < 70; y++) {
    assert.equal(pixels[(y * width + 35) * 4], 68);
    assert.equal(pixels[(y * width + 36) * 4], 40);
  }
});
