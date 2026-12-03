import { test } from "vitest";
import assert from "node:assert/strict";
import {
  AUTO_SCROLL_EDGE_PX,
  acceptsDrop,
  autoScrollStep,
  detectDragPlatform,
  dragPointToClient,
  dragTrackIds,
  exceedsDragThreshold,
  insertionIndex,
  moveItem,
  resolveDropTarget,
} from "../../src/lib/dragGeometry.ts";
import type { DropContext } from "../../src/lib/dragGeometry.ts";

// docs/drag-out/design.md §7.3 / §11.1

test("OS の見分け (userAgent)", () => {
  assert.equal(detectDragPlatform("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Edg/120"), "windows");
  assert.equal(detectDragPlatform("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)"), "macos");
  assert.equal(detectDragPlatform("Mozilla/5.0 (X11; Linux x86_64)"), "linux");
});

test("座標の換算: Windows だけ物理ピクセル → devicePixelRatio で割る。macOS / Linux はそのまま", () => {
  for (const dpr of [1, 1.25, 1.5, 2]) {
    assert.deepEqual(dragPointToClient({ x: 300, y: 150 }, "windows", dpr), { x: 300 / dpr, y: 150 / dpr });
    assert.deepEqual(dragPointToClient({ x: 300, y: 150 }, "macos", dpr), { x: 300, y: 150 });
    assert.deepEqual(dragPointToClient({ x: 300, y: 150 }, "linux", dpr), { x: 300, y: 150 });
  }
  // 不正な倍率は 1 とみなす。
  assert.deepEqual(dragPointToClient({ x: 10, y: 20 }, "windows", 0), { x: 10, y: 20 });
  assert.deepEqual(dragPointToClient({ x: 10, y: 20 }, "windows", Number.NaN), { x: 10, y: 20 });
});

test("ドラッグのしきい値: 4px は始めない、5px (斜めの距離) で始める", () => {
  assert.equal(exceedsDragThreshold(4, 0), false);
  assert.equal(exceedsDragThreshold(0, -4), false);
  assert.equal(exceedsDragThreshold(3, 3), false); // √18 ≈ 4.24
  assert.equal(exceedsDragThreshold(5, 0), true);
  assert.equal(exceedsDragThreshold(0, -5), true);
  assert.equal(exceedsDragThreshold(3, 4), true); // 斜めで 5
  assert.equal(exceedsDragThreshold(4, 4), true);
});

test("挿入位置: 行の上半分なら手前、下半分なら後ろ (HTML5 DnD のときと同じ規則)", () => {
  // 行 7 が top=100, 高さ 28
  assert.equal(insertionIndex(100, 100, 28, 7), 7);
  assert.equal(insertionIndex(113.9, 100, 28, 7), 7);
  assert.equal(insertionIndex(114, 100, 28, 7), 8);
  assert.equal(insertionIndex(127, 100, 28, 7), 8);
});

test("resolveDropTarget: data 属性からドロップ先を引く", () => {
  assert.deepEqual(resolveDropTarget({ dropKind: "playlist", playlistId: "12" }), { kind: "playlist", playlistId: 12 });
  assert.equal(resolveDropTarget({ dropKind: "playlist" }), null);
  assert.equal(resolveDropTarget({ dropKind: "playlist", playlistId: "x" }), null);
  assert.deepEqual(resolveDropTarget({ dropKind: "crate" }), { kind: "crate" });
  assert.deepEqual(resolveDropTarget({ dropKind: "crate-row", index: "3" }), { kind: "crate-row", index: 3 });
  assert.equal(resolveDropTarget({ dropKind: "crate-row", index: "-1" }), null);
  assert.deepEqual(resolveDropTarget({ dropKind: "track-row", rowIndex: "40" }), { kind: "track-row", rowIndex: 40 });
  assert.equal(resolveDropTarget({ dropKind: "track-row", rowIndex: "" }), null);
  assert.deepEqual(resolveDropTarget({ dropKind: "track-list" }), { kind: "track-list" });
  assert.deepEqual(resolveDropTarget({ dropKind: "queue-row", index: "0" }), { kind: "queue-row", index: 0 });
  assert.equal(resolveDropTarget({ dropKind: "unknown" }), null);
  assert.equal(resolveDropTarget({}), null);
});

const playlists: Record<number, { isFolder: boolean; isSmart: boolean; isViewing: boolean }> = {
  1: { isFolder: false, isSmart: false, isViewing: false },
  2: { isFolder: false, isSmart: true, isViewing: false },
  3: { isFolder: true, isSmart: false, isViewing: false },
  4: { isFolder: false, isSmart: false, isViewing: true },
};
const ctx = (over: Partial<DropContext> = {}): DropContext => ({
  source: "tracks",
  manualReorder: false,
  playlist: (id) => playlists[id],
  ...over,
});

test("acceptsDrop: プレイリストは通常のものだけ (スマート / フォルダ / 表示中は受けない)。どこから運んだ曲でも", () => {
  for (const source of ["tracks", "albums", "artists", "similar", "crate", "queue"] as const) {
    assert.equal(acceptsDrop({ kind: "playlist", playlistId: 1 }, ctx({ source })), true, source);
  }
  assert.equal(acceptsDrop({ kind: "playlist", playlistId: 2 }, ctx()), false);
  assert.equal(acceptsDrop({ kind: "playlist", playlistId: 3 }, ctx()), false);
  assert.equal(acceptsDrop({ kind: "playlist", playlistId: 4 }, ctx()), false);
  assert.equal(acceptsDrop({ kind: "playlist", playlistId: 99 }, ctx()), false);
});

test("acceptsDrop: Crate は他所からの追加、Crate の行は Crate 内の並べ替えだけ", () => {
  assert.equal(acceptsDrop({ kind: "crate" }, ctx({ source: "tracks" })), true);
  assert.equal(acceptsDrop({ kind: "crate" }, ctx({ source: "similar" })), true);
  assert.equal(acceptsDrop({ kind: "crate" }, ctx({ source: "crate" })), false);
  assert.equal(acceptsDrop({ kind: "crate-row", index: 0 }, ctx({ source: "crate" })), true);
  assert.equal(acceptsDrop({ kind: "crate-row", index: 0 }, ctx({ source: "tracks" })), false);
});

test("acceptsDrop: 一覧の行は手動並べ替えできる一覧で、その一覧から運んだときだけ", () => {
  assert.equal(acceptsDrop({ kind: "track-row", rowIndex: 0 }, ctx({ manualReorder: true })), true);
  assert.equal(acceptsDrop({ kind: "track-list" }, ctx({ manualReorder: true })), true);
  assert.equal(acceptsDrop({ kind: "track-row", rowIndex: 0 }, ctx({ manualReorder: false })), false);
  assert.equal(acceptsDrop({ kind: "track-row", rowIndex: 0 }, ctx({ manualReorder: true, source: "similar" })), false);
  assert.equal(acceptsDrop({ kind: "track-list" }, ctx({ manualReorder: true, source: "albums" })), false);
});

test("acceptsDrop: Up Next の行は Up Next 内の並べ替えだけ", () => {
  assert.equal(acceptsDrop({ kind: "queue-row", index: 1 }, ctx({ source: "queue" })), true);
  assert.equal(acceptsDrop({ kind: "queue-row", index: 1 }, ctx({ source: "tracks" })), false);
});

test("自動スクロール: 上下端 40px で、端に近いほど速い。端から外れたら 0", () => {
  const top = 100;
  const bottom = 700;
  assert.equal(autoScrollStep(400, top, bottom), 0);
  assert.equal(autoScrollStep(top + AUTO_SCROLL_EDGE_PX, top, bottom), 0);
  assert.ok(autoScrollStep(top + 30, top, bottom) < 0);
  assert.ok(autoScrollStep(top + 1, top, bottom) < autoScrollStep(top + 30, top, bottom));
  assert.ok(autoScrollStep(bottom - 30, top, bottom) > 0);
  assert.ok(autoScrollStep(bottom - 1, top, bottom) > autoScrollStep(bottom - 30, top, bottom));
  // 端からはみ出しても (ウィンドウの端に寄せたまま) 端と同じ速さで続ける。
  assert.equal(autoScrollStep(top - 50, top, bottom), autoScrollStep(top, top, bottom));
});

test("自動スクロール: 時間には依存しない (over が来なくても同じ位置なら同じ速さで続く)", () => {
  // 純粋関数なので、同じ位置なら何度呼んでも同じ量 (止めるのは leave / drop / 終了 / 端から外れたときだけ)。
  const a = autoScrollStep(110, 100, 700);
  for (let i = 0; i < 100; i++) assert.equal(autoScrollStep(110, 100, 700), a);
  assert.notEqual(a, 0);
});

test("moveItem: 表示だけのプレビュー (Crate / Up Next の並べ替え)", () => {
  assert.deepEqual(moveItem(["a", "b", "c", "d"], 0, 2), ["b", "c", "a", "d"]);
  assert.deepEqual(moveItem(["a", "b", "c", "d"], 3, 0), ["d", "a", "b", "c"]);
  assert.deepEqual(moveItem(["a", "b"], 1, 1), ["a", "b"]);
  assert.deepEqual(moveItem(["a", "b"], 5, 0), ["a", "b"]);
});

test("運ぶ曲: 選択中の行なら選択 (表示順)、未選択ならその行だけ。件数の上限は無い", () => {
  const big = Array.from({ length: 1500 }, (_, i) => i + 1);
  assert.deepEqual(dragTrackIds(7, false, () => big), [7]);
  const got = dragTrackIds(7, true, () => big);
  assert.equal(got.length, 1500);
  assert.deepEqual(got.slice(0, 3), [1, 2, 3]);
  // 重複は除く (同じ曲を複数回含むプレイリスト)。
  assert.deepEqual(dragTrackIds(2, true, () => [3, 2, 3, 1]), [3, 2, 1]);
  // 選択が読めなければ掴んだ行。
  assert.deepEqual(dragTrackIds(2, true, () => []), [2]);
});
