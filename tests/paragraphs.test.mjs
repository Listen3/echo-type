import assert from "node:assert/strict";
import test from "node:test";
import { groupWrappedLines } from "../src/screenshot/paragraphs.ts";

function line(text, y, width, x = 20, height = 20) {
  return { text, rect: { x, y, width, height }, words: [], glyphs: [] };
}

test("a clause can return to its margin after wrapping around an icon", () => {
  const rows = [
    line("更新会议日期和时间之后，", 0, 240),
    line("请检查日程是否正确，", 28, 200, 60),
    line("再给所有人发送通知。", 56, 200),
  ];
  const blocks = groupWrappedLines(rows);
  assert.equal(blocks.length, 1);
  assert.deepEqual(blocks[0].lines, rows);
});

test("short Chinese continuations keep English names, versions and prices", () => {
  const lines = [
    line("为了让更多用户能够", 10, 180),
    line("顺利完成设置，请先", 42, 181),
    line("确认设备权限。", 74, 132),
    line("编辑完成后，使用", 127, 160),
    line("Blender 5.2 导出。", 159, 155),
    line("每月订阅费用为", 213, 140),
    line("19.99 美元，随时可取消。", 245, 241),
  ];
  assert.deepEqual(groupWrappedLines(lines).map(g => g.text), [
    "为了让更多用户能够顺利完成设置，请先确认设备权限。",
    "编辑完成后，使用 Blender 5.2 导出。",
    "每月订阅费用为 19.99 美元，随时可取消。",
  ]);
});

test("an indented lead and short tail keep the exact original boxes", () => {
  const first = line("调整字号时需要保留", 0, 180, 60);
  const tail = line("图标的位置。", 28, 120);
  const groups = groupWrappedLines([tail, first]);
  assert.equal(groups.length, 1);
  assert.deepEqual(groups[0].rect, { x: 20, y: 0, width: 220, height: 48 });
  assert.deepEqual(groups[0].lines, [first, tail]);
});

test("fractional line spacing can round up by one pixel on a small font", () => {
  const first = line("查看完整报告，然后保存到个人", 20, 224, 13, 16);
  const tail = line("文件夹中。", 55, 70, 14, 15);
  assert.equal(groupWrappedLines([first, tail]).length, 1);
  assert.equal(groupWrappedLines([first, line("新的段落。", 70, 70, 14, 15)]).length, 2);
});

test("interleaved columns stay independent below a spanning heading", () => {
  const lines = [
    line("The two account types are listed below,", 0, 770),
    line("the new version requires", 31, 254),
    line("Your files are stored in", 29, 245, 470),
    line("Windows 11 or later.", 60, 200),
    line("Documents after export.", 61, 255, 471),
  ];
  assert.deepEqual(groupWrappedLines(lines).map(g => g.text), [
    lines[0].text,
    "Your files are stored in Documents after export.",
    "the new version requires Windows 11 or later.",
  ]);
});

test("hanging indents belong to a single item, including stripped bullets", () => {
  const lines = [
    line("1. Open the document and select", 10, 303),
    line("the desired export format.", 40, 256, 44),
    line("2. Check the permissions and restart", 70, 332),
    { ...line("the next application in the list", 100, 280), startsList: true },
  ];
  assert.deepEqual(groupWrappedLines(lines).map(g => g.text), [
    "1. Open the document and select the desired export format.",
    lines[2].text, lines[3].text,
  ]);
});

test("settings labels, code, URLs, and new paragraphs retain their boundaries", () => {
  const lines = [
    line("Enable automatic application updates", 10, 357),
    line("show notifications when updates are available", 41, 438),
    line("自动更新功能的使用说明", 72, 220),
    line("账号设置与隐私保护说明", 103, 220),
    line("Launch the settings panel and", 165, 300),
    line("https://example.org/a", 196, 200),
    line("const timeout = 10", 227, 180),
    line("This is the last sentence.", 258, 230),
    line("the new paragraph starts here", 289, 243),
  ];
  assert.deepEqual(groupWrappedLines(lines), lines);
});

test("unpunctuated Chinese prose joins, short sign-in controls stay separate", () => {
  const lines = [
    line("请在提交申请之前确认您的", 0, 240),
    line("电子邮件地址和手机号码", 32, 220),
    line("Keep me signed in", 90, 169),
    line("Forgot password?", 122, 162),
  ];
  assert.deepEqual(groupWrappedLines(lines).map(g => g.text), [
    lines[0].text + lines[1].text, lines[2].text, lines[3].text,
  ]);
});

test("the actual width of a long word explains a short penultimate line", () => {
  const lines = [
    line("Automatically create a backup copy of all", 0, 345),
    line("your files right before you enable", 30, 260),
    line("synchronization.", 60, 136),
  ];
  lines[2].words = [lines[2].rect];
  assert.deepEqual(groupWrappedLines(lines).map(g => g.text), [lines.map(l => l.text).join(" ")]);
  assert.equal(groupWrappedLines([...lines.slice(0, 2), line("new project", 60, 98)]).length, 2);
});

test("narrow columns join short English lines, including a two-word middle line", () => {
  const lines = [
    line("When you log in as", 0, 170),
    line("an administrator,", 30, 150),
    line("you can edit the", 60, 147),
    line("workspace settings.", 90, 176),
  ];
  assert.deepEqual(groupWrappedLines(lines).map(g => g.text), [lines.map(l => l.text).join(" ")]);
});

test("short columns use the next row as context without joining isolated labels", () => {
  const first = line("Enter your", 0, 99);
  const middle = line("registration", 30, 110);
  const tail = line("number here.", 60, 123);
  assert.deepEqual(groupWrappedLines([first, middle, tail]).map(g => g.text), [
    "Enter your registration number here.",
  ]);
  const otherColumn = line("number here.", 60, 123, 250);
  assert.deepEqual(groupWrappedLines([first, middle, otherColumn]), [first, middle, otherColumn]);
});

test("menu paths, adjacent controls, amounts and bilingual labels stay independent", () => {
  const lines = [
    line("File > Open", 0, 102),
    line("File > Save", 30, 94),
    line("Edit > Undo", 60, 110),
    line("Allow other users to sign in", 120, 240),
    line("Enable automatic updates", 150, 228),
    line("Total amount due today", 210, 226),
    line("$1,299.00 USD", 240, 141),
    line("After you accept the terms of service,", 300, 340),
    line("请仔细阅读服务条款后继续。", 330, 260),
    line("登录后，", 390, 80),
    line("After signing in,", 420, 146),
    line("View your account information", 480, 260),
    line("API access", 510, 105),
    line("Your current monthly invoice", 570, 236),
    line("$49.99 per month", 600, 155),
  ];
  assert.deepEqual(groupWrappedLines(lines), lines);
});

test("closed examples containing numbers override sentence and list punctuation", () => {
  const lines = [
    line("Enter your registration number (e.g.", 0, 329),
    line("8043012206).", 31, 125),
    line("请填写公司编号（例如", 90, 200),
    line("2135678）。", 120, 105),
    line("1) Review the details", 150, 189),
    line("2) Confirm the amount", 180, 201),
    line("1234567890", 210, 106),
  ];
  assert.deepEqual(groupWrappedLines(lines).map(g => g.text), [
    "Enter your registration number (e.g. 8043012206).",
    "请填写公司编号（例如 2135678）。",
    ...lines.slice(4).map(l => l.text),
  ]);
});

test("prices and product names in a sentence still belong to the paragraph", () => {
  const lines = [
    line("The subscription is available for", 0, 267),
    line("$19.99 per month.", 30, 154),
    line("可继续使用", 90, 100),
    line("Blender 5.2。", 120, 127),
    line("Astra 用 Python 在", 180, 140, 20, 17),
    line("Blender 5.2 里重建", 204, 155, 20, 14),
    line("了爱丁堡老城区。", 228, 112, 20, 15),
  ];
  assert.deepEqual(groupWrappedLines(lines).map(g => g.text), [
    "The subscription is available for $19.99 per month.", "可继续使用 Blender 5.2。",
    "Astra 用 Python 在 Blender 5.2 里重建了爱丁堡老城区。",
  ]);
});

test("Chinese settings headings stay separate from smaller help text", () => {
  const title = line("仅在无线网络下同步", 0, 154, 48, 18);
  const help = line("使用移动网络时暂停上传。", 33, 170, 49, 14);
  const start = line("导出时请检查设置", 80, 154, 48, 18);
  const tail = line("是否生效。", 113, 67, 49, 14);
  assert.deepEqual(groupWrappedLines([title, help, start, tail]).map(g => g.text), [
    title.text, help.text, start.text + tail.text,
  ]);
});

test("navigation paths stay independent unless part of a wrapped instruction", () => {
  const lines = [
    line("项目管理>历史版本", 0, 180),
    line("查看上次保存的内容。", 32, 200),
    line("To check project permissions, go to Settings > Team > Access", 90, 590),
    line("Control >Roles", 125, 130),
  ];
  assert.deepEqual(groupWrappedLines(lines).map(g => g.text), [
    lines[0].text, lines[1].text, lines[2].text + " " + lines[3].text,
  ]);
});

test("wide multi-paragraph articles wrap within each section", () => {
  const lines = [
    line("A small group of volunteers spent 18 weekends recording the sounds of workshops, markets and parks to create a living", 0, 1209, 95, 22),
    line("archive for their neighbors.", 36, 275, 96, 22),
    line("From recordings to routes", 106, 392, 96, 28),
    line("Every recording has a short written description, and the map lets visitors filter the collection by location, time of day and the", 172, 1203, 96, 22),
    line("kinds of sounds they want to explore.", 209, 361, 95, 22),
  ];
  assert.deepEqual(groupWrappedLines(lines).map(g => g.lines ?? [g]), [
    lines.slice(0, 2), [lines[2]], lines.slice(3),
  ]);
});
