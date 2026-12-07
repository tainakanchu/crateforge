import { test } from "vitest";
import assert from "node:assert/strict";
import {
  copiedTitlesMessage,
  editableColumns,
  initialEditValue,
  isImeKeyEvent,
  shouldCommitOnBlur,
  nextEditableColumn,
  parseInlineEdit,
  titlesClipboardText,
} from "../../src/lib/inlineEdit.ts";

test("編集できる列は曲名 + 表示中の単純なタグの列 (表示順)", () => {
  assert.deepEqual(editableColumns(["artist", "bpm", "album", "genre", "rating"]), [
    "name",
    "artist",
    "bpm",
    "album",
  ]);
  // 並べ替えた表示順に従う。評価・ジャンル・時間・再生回数・日付・解析値・技術情報は飛ばす。
  assert.deepEqual(
    editableColumns(["time", "year", "plays", "key", "trackNumber", "dateAdded", "albumArtist", "codec"]),
    ["name", "year", "trackNumber", "albumArtist"],
  );
  assert.deepEqual(editableColumns([]), ["name"]);
});

test("Tab / Shift+Tab の移動先。端では null (留まる・折り返さない)", () => {
  const cols = editableColumns(["artist", "album", "year"]);
  assert.equal(nextEditableColumn(cols, "name", 1), "artist");
  assert.equal(nextEditableColumn(cols, "artist", 1), "album");
  assert.equal(nextEditableColumn(cols, "year", 1), null);
  assert.equal(nextEditableColumn(cols, "album", -1), "artist");
  assert.equal(nextEditableColumn(cols, "name", -1), null);
});

test("編集中の列が隠されたら、向きの端の列から", () => {
  const cols = editableColumns(["artist", "album"]);
  assert.equal(nextEditableColumn(cols, "bpm", 1), "name");
  assert.equal(nextEditableColumn(cols, "bpm", -1), "album");
  assert.equal(nextEditableColumn([], "name", 1), null);
});

test("初期値: null は空、数値は文字列", () => {
  assert.equal(initialEditValue({ name: "Song" }, "name"), "Song");
  assert.equal(initialEditValue({ artist: null }, "artist"), "");
  assert.equal(initialEditValue({ bpm: 128 }, "bpm"), "128");
});

test("曲名: 空 (空白だけ) と変更なしは保存しない", () => {
  assert.deepEqual(parseInlineEdit("name", { name: "A" }, ""), { kind: "skip" });
  assert.deepEqual(parseInlineEdit("name", { name: "A" }, "   "), { kind: "skip" });
  assert.deepEqual(parseInlineEdit("name", { name: "A" }, "A"), { kind: "skip" });
  assert.deepEqual(parseInlineEdit("name", { name: "A" }, "B "), { kind: "save", edit: { name: "B " } });
});

test("文字列の列: 空にすると消える", () => {
  assert.deepEqual(parseInlineEdit("artist", { artist: "X" }, ""), { kind: "save", edit: { artist: "" } });
  assert.deepEqual(parseInlineEdit("artist", { artist: null }, ""), { kind: "skip" });
  assert.deepEqual(parseInlineEdit("album", { album: "X" }, "Y"), { kind: "save", edit: { album: "Y" } });
});

test("数値の列: 空は消す、整数はその値、それ以外は不正", () => {
  assert.deepEqual(parseInlineEdit("year", { year: 2001 }, " 1999 "), { kind: "save", edit: { year: 1999 } });
  assert.deepEqual(parseInlineEdit("year", { year: 2001 }, ""), { kind: "save", edit: { year: null } });
  assert.deepEqual(parseInlineEdit("bpm", { bpm: null }, ""), { kind: "skip" });
  assert.deepEqual(parseInlineEdit("bpm", { bpm: 128 }, "128"), { kind: "skip" });
  assert.equal(parseInlineEdit("trackNumber", { trackNumber: 1 }, "1a").kind, "invalid");
  assert.equal(parseInlineEdit("bpm", { bpm: 1 }, "-3").kind, "invalid");
  assert.equal(parseInlineEdit("bpm", { bpm: 1 }, "12.5").kind, "invalid");
});

test("曲名のコピー: 渡した順に改行区切り、トーストの文言", () => {
  assert.equal(titlesClipboardText([{ name: "A" }, { name: null }, { name: "C" }]), "A\n\nC");
  assert.equal(copiedTitlesMessage(1), "曲名をコピーしました");
  assert.equal(copiedTitlesMessage(3), "3 曲の曲名をコピーしました");
});

test("blur の確定: ウィンドウの中のフォーカス移動だけ (非アクティブになった blur は確定しない)", () => {
  assert.equal(shouldCommitOnBlur(true), true);
  assert.equal(shouldCommitOnBlur(false), false);
});

test("IME の変換に使われているキー (isComposing か keyCode 229)", () => {
  assert.equal(isImeKeyEvent({ isComposing: true, keyCode: 13 }), true);
  // WebKit: 変換を確定する Enter は isComposing = false / keyCode 229 で届く。
  assert.equal(isImeKeyEvent({ isComposing: false, keyCode: 229 }), true);
  assert.equal(isImeKeyEvent({ isComposing: false, keyCode: 13 }), false);
  assert.equal(isImeKeyEvent({}), false);
});
