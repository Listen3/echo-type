import assert from "node:assert/strict";
import test from "node:test";
import { lineUnits, wrapLines } from "../src/screenshot/wrap.ts";

const length = s => [...s].length;
const wrap = (text, widths) => wrapLines(lineUnits(text), widths, length);

test("prefer clause boundaries without leaving orphaned words", () => {
  const text = "请在设置中选择目标语言，然后重新打开应用以使更改生效。";
  assert.deepEqual(wrap(text, [15, 15]), ["请在设置中选择目标语言，", "然后重新打开应用以使更改生效。"]);
  assert.deepEqual(wrap("one two three four", [14, 14]), ["one two", "three four"]);
});

test("keep keyboard shortcuts, versions, IDs and amounts together", () => {
  const text = "先按 Ctrl+Shift+Y 打开 Blender 5.2，选中（ACC 001），每月 19.99 美元。";
  for (let width = 13; width <= 33; width++) {
    const lines = wrap(text, Array(8).fill(width));
    assert.ok(lines.every(line => length(line) <= width));
    assert.equal(lines.join("").replaceAll(" ", ""), text.replaceAll(" ", ""));
    for (const token of ["Ctrl+Shift+Y", "Blender 5.2", "（ACC 001）", "19.99 美元"]) {
      assert.ok(lines.some(line => line.includes(token)), token);
    }
    assert.ok(lines.every(line => !/^[。！？、，）]/u.test(line) && !/[（「]$/u.test(line)));
  }
});

test("reserve a short word for a row narrowed by a control", () => {
  assert.deepEqual(wrap("first I continue", [10, 1, 10]), ["first", "I", "continue"]);
  assert.equal(wrap("first I continue", [10, 1]), null);
});

test("a list marker cannot occupy its own row", () => {
  const lines = wrap("1. 选择文件，点击打开。", [6, 6, 6]);
  assert.ok(lines[0].startsWith("1. 选择"));
});

test("keep short UI labels and spaced shortcuts intact", () => {
  assert.ok(lineUnits("请在“文档”文件夹中查看。").includes("“文档”"));
  assert.ok(lineUnits("按 Ctrl + Alt + D 截图").includes("Ctrl + Alt + D "));
});

test("only split words as a last resort and preserve graphemes", () => {
  const full = "完成设置之后重新启动应用程序";
  assert.equal(wrapLines(lineUnits(full), [7, 7], length, true).join(""), full);
  const url = "Use https://example.com/abc";
  assert.equal(wrapLines(lineUnits(url), [23, 14], length, true).join(""), url);
  const word = "超长 https://example.com/abc";
  const widths = Array(10).fill(8);
  assert.equal(wrap(word, widths), null);
  const split = s => wrapLines(lineUnits(s), widths, length, true);
  assert.equal(split(word).join("").replaceAll(" ", ""), word.replaceAll(" ", ""));
  assert.ok(split("testABC👩‍💻def").some(line => line.includes("👩‍💻")));
});
