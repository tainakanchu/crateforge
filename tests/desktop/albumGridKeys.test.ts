import { test } from "vitest";
import { covers } from "behoove";
import assert from "node:assert/strict";
import { acceptsAlbumKey, moveAlbumFocus, moveGridIndex, sliceRange } from "../../src/lib/albumGridKeys.ts";
import type { AlbumGridContext, AlbumKeyTarget } from "../../src/lib/albumGridKeys.ts";
import { albumsGrid } from "./albumsGrid.test-stories.ts";

test("グリッド: ← → は 1 枚、↑ ↓ は 1 行、Home / End、端では動かない", () => {
  covers(albumsGrid.stories.cardFocusMoves);
  // 10 枚・4 列: 行 0 = 0..3, 行 1 = 4..7, 行 2 = 8..9
  assert.equal(moveGridIndex("ArrowRight", 0, 10, 4), 1);
  assert.equal(moveGridIndex("ArrowLeft", 0, 10, 4), 0);
  assert.equal(moveGridIndex("ArrowRight", 9, 10, 4), 9);
  assert.equal(moveGridIndex("ArrowDown", 1, 10, 4), 5);
  assert.equal(moveGridIndex("ArrowUp", 5, 10, 4), 1);
  assert.equal(moveGridIndex("ArrowUp", 2, 10, 4), 2);
  assert.equal(moveGridIndex("Home", 7, 10, 4), 0);
  assert.equal(moveGridIndex("End", 0, 10, 4), 9);
});

test("グリッド: 最後の行が短いときの ↓ は末尾へ、最後の行では動かない", () => {
  covers(albumsGrid.stories.cardFocusMoves);
  assert.equal(moveGridIndex("ArrowDown", 6, 10, 4), 9);
  assert.equal(moveGridIndex("ArrowDown", 9, 10, 4), 9);
  assert.equal(moveGridIndex("ArrowDown", 8, 10, 4), 8);
});

test("グリッド: フォーカスなしは先頭から (End は末尾)、0 件は null", () => {
  assert.equal(moveGridIndex("ArrowDown", null, 10, 4), 0);
  assert.equal(moveGridIndex("End", null, 10, 4), 9);
  assert.equal(moveGridIndex("ArrowDown", null, 0, 4), null);
});

const ctx = (over: Partial<AlbumGridContext> = {}): AlbumGridContext => ({
  count: 10,
  cols: 4,
  expandedIndex: 5, // 行 1 を展開中 (展開行は行 1 と行 2 の間)
  expandedTrackCount: 3,
  ...over,
});

test("展開中の行のカードから ↓ で曲一覧の先頭へ、次の行のカードから ↑ で曲一覧の末尾へ", () => {
  covers(albumsGrid.stories.arrowsEnterAndLeaveTrackList);
  assert.deepEqual(moveAlbumFocus({ kind: "card", index: 4 }, "ArrowDown", ctx()), { kind: "track", index: 0 });
  assert.deepEqual(moveAlbumFocus({ kind: "card", index: 9 }, "ArrowUp", ctx()), { kind: "track", index: 2 });
  // 展開行と関係ない行はグリッドどおり
  assert.deepEqual(moveAlbumFocus({ kind: "card", index: 1 }, "ArrowDown", ctx()), { kind: "card", index: 5 });
  assert.deepEqual(moveAlbumFocus({ kind: "card", index: 5 }, "ArrowUp", ctx()), { kind: "card", index: 1 });
  // 曲が未取得 (0 曲) なら曲一覧へは入らない
  assert.deepEqual(
    moveAlbumFocus({ kind: "card", index: 4 }, "ArrowDown", ctx({ expandedTrackCount: 0 })),
    { kind: "card", index: 8 },
  );
});

test("曲一覧の中: ↑ ↓ で 1 曲ずつ、先頭で ↑ はカードへ、末尾で ↓ は次の行の同じ列のカードへ", () => {
  covers(albumsGrid.stories.arrowsEnterAndLeaveTrackList);
  assert.deepEqual(moveAlbumFocus({ kind: "track", index: 0 }, "ArrowDown", ctx()), { kind: "track", index: 1 });
  assert.deepEqual(moveAlbumFocus({ kind: "track", index: 0 }, "ArrowUp", ctx()), { kind: "card", index: 5 });
  assert.deepEqual(moveAlbumFocus({ kind: "track", index: 2 }, "ArrowDown", ctx()), { kind: "card", index: 9 });
  // 同じ列が空 (最後の行が短い) なら末尾のカード
  assert.deepEqual(
    moveAlbumFocus({ kind: "track", index: 2 }, "ArrowDown", ctx({ expandedIndex: 7 })),
    { kind: "card", index: 9 },
  );
  // 展開中が最後の行なら動かない
  assert.deepEqual(
    moveAlbumFocus({ kind: "track", index: 2 }, "ArrowDown", ctx({ expandedIndex: 8 })),
    { kind: "track", index: 2 },
  );
  assert.deepEqual(moveAlbumFocus({ kind: "track", index: 1 }, "Home", ctx()), { kind: "track", index: 0 });
  assert.deepEqual(moveAlbumFocus({ kind: "track", index: 0 }, "End", ctx()), { kind: "track", index: 2 });
  assert.deepEqual(moveAlbumFocus({ kind: "track", index: 1 }, "ArrowLeft", ctx()), { kind: "track", index: 1 });
});

test("展開が閉じていれば曲のフォーカスはカードへ戻す", () => {
  assert.equal(moveAlbumFocus({ kind: "track", index: 1 }, "ArrowDown", ctx({ expandedIndex: null })), null);
  assert.deepEqual(
    moveAlbumFocus({ kind: "track", index: 1 }, "ArrowDown", ctx({ expandedTrackCount: 0 })),
    { kind: "card", index: 5 },
  );
});

test("sliceRange: 順不同・両端を含む・配列に収める", () => {
  const xs = ["a", "b", "c", "d"];
  assert.deepEqual(sliceRange(xs, 2, 0), ["a", "b", "c"]);
  assert.deepEqual(sliceRange(xs, 1, 9), ["b", "c", "d"]);
  assert.deepEqual(sliceRange([], 0, 1), []);
});

test("acceptsAlbumKey: メニューが開いているあいだ・ビューの外の要素のキーは奪わない", () => {
  covers(albumsGrid.stories.yieldsKeysToOtherControls);
  const at = (over: Partial<AlbumKeyTarget> = {}): AlbumKeyTarget => ({
    popupOpen: false,
    inView: false,
    unfocused: false,
    interactive: false,
    ...over,
  });
  const keys = ["ArrowDown", "Home", "Enter", "Escape", "Delete", "F2", "c", "ContextMenu"];
  // メニュー・ポップオーバーが開いていれば、どのキーも扱わない (ビューの中でも)。
  for (const k of keys) {
    assert.equal(acceptsAlbumKey(k, at({ popupOpen: true, inView: true })), false, k);
    assert.equal(acceptsAlbumKey(k, at({ popupOpen: true, unfocused: true })), false, k);
  }
  // ビューの中 / フォーカスなし: どのキーも扱う。
  for (const k of keys) {
    assert.equal(acceptsAlbumKey(k, at({ inView: true })), true, k);
    assert.equal(acceptsAlbumKey(k, at({ unfocused: true })), true, k);
  }
  // ビューの中でも、ボタンの上の Enter はそのボタンに任せる (ほかのキーは扱う)。
  assert.equal(acceptsAlbumKey("Enter", at({ inView: true, interactive: true })), false);
  assert.equal(acceptsAlbumKey("ArrowDown", at({ inView: true, interactive: true })), true);
  assert.equal(acceptsAlbumKey("Delete", at({ inView: true, interactive: true })), true);
  // ビューの外の要素 (サイドバー・ツールバーのボタンなど): カーソル移動のキーだけ。
  for (const k of ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"]) {
    assert.equal(acceptsAlbumKey(k, at({ interactive: true })), true, k);
  }
  for (const k of ["Enter", "Escape", "Delete", "F2", "c", "a", "ContextMenu", "F10"]) {
    assert.equal(acceptsAlbumKey(k, at({ interactive: true })), false, k);
    assert.equal(acceptsAlbumKey(k, at()), false, k);
  }
});
