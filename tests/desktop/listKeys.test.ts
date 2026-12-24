import { test } from "vitest";
import { covers } from "behoove";
import assert from "node:assert/strict";
import { isListKeyEvent, listShortcutOf } from "../../src/lib/listKeys.ts";
import type { ListKeyContext } from "../../src/lib/listKeys.ts";
import { trackList } from "./trackList.test-stories.ts";

const base: ListKeyContext = { targetTag: "BODY", targetEditable: false, modalOpen: false };
const on = (over: Partial<ListKeyContext> = {}) => isListKeyEvent({ ...base, ...over });

test("フォーカスが無い・一覧の中・ボタンなど (文字を入力しない部品) では一覧の操作として扱う", () => {
  covers(trackList.stories.listKeysIgnoreInputsAndModals);
  assert.equal(on(), true);
  assert.equal(on({ targetTag: "DIV" }), true);
  // サイドバーやツールバーのボタンにフォーカスが残っていても、↑ ↓ も PageDown も同じように効く。
  assert.equal(on({ targetTag: "BUTTON" }), true);
});

test("入力欄・セレクト・編集中の要素では扱わない (文字入力や選択肢の移動を奪わない)", () => {
  covers(trackList.stories.listKeysIgnoreInputsAndModals);
  for (const targetTag of ["INPUT", "TEXTAREA", "SELECT"]) {
    assert.equal(on({ targetTag }), false, targetTag);
  }
  assert.equal(on({ targetTag: "DIV", targetEditable: true }), false);
});

test("モーダルが開いているときは扱わない", () => {
  covers(trackList.stories.listKeysIgnoreInputsAndModals);
  assert.equal(on({ modalOpen: true }), false);
  assert.equal(on({ modalOpen: true, targetTag: "BUTTON" }), false);
});

test("編集系ショートカット: F2 は編集、Ctrl/Cmd+C はコピー (文字の選択中は通常のコピー)", () => {
  const ev = (key: string, m: Partial<{ ctrlKey: boolean; metaKey: boolean; altKey: boolean; shiftKey: boolean }> = {}) => ({
    key,
    ctrlKey: false,
    metaKey: false,
    altKey: false,
    shiftKey: false,
    ...m,
  });
  assert.equal(listShortcutOf(ev("F2"), false), "edit");
  assert.equal(listShortcutOf(ev("F2", { shiftKey: true }), false), null);
  assert.equal(listShortcutOf(ev("c", { ctrlKey: true }), false), "copy");
  assert.equal(listShortcutOf(ev("C", { metaKey: true }), false), "copy");
  assert.equal(listShortcutOf(ev("c", { ctrlKey: true }), true), null);
  // Ctrl+Shift+C は Crate に追加
  assert.equal(listShortcutOf(ev("C", { ctrlKey: true, shiftKey: true }), false), null);
  assert.equal(listShortcutOf(ev("c"), false), null);
});
