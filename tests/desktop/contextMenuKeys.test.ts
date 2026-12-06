import { test } from "vitest";
import assert from "node:assert/strict";
import {
  MENU_ACCELERATORS,
  menuAcceleratorOf,
  resolveMenuAccelerator,
} from "../../src/lib/contextMenuKeys.ts";

const ALL = MENU_ACCELERATORS.map((a) => a.id);
const key = (k: string, mods: Partial<{ ctrlKey: boolean; metaKey: boolean; altKey: boolean }> = {}) => ({
  key: k,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  ...mods,
});

test("キーは重複せず、数字 (レーティング用) を使わない", () => {
  const keys = MENU_ACCELERATORS.map((a) => a.key.toUpperCase());
  assert.equal(new Set(keys).size, keys.length);
  for (const k of keys) assert.doesNotMatch(k, /^[0-9]$/);
  assert.equal(new Set(ALL).size, ALL.length);
});

test("決めた割り当て", () => {
  const map = Object.fromEntries(MENU_ACCELERATORS.map((a) => [a.id, a.key]));
  assert.deepEqual(map, {
    play: "P",
    crate: "C",
    playlist: "L",
    playnext: "N",
    queue: "Q",
    analyze: "A",
    similar: "S",
    convert: "V",
    info: "I",
    editTitle: "E",
    copyTitle: "Y",
    reveal: "F",
    remove: "R",
    delete: "Delete",
    addtag: "T",
  });
});

test("大文字小文字を区別しない", () => {
  assert.equal(resolveMenuAccelerator(key("p"), ALL), "play");
  assert.equal(resolveMenuAccelerator(key("P"), ALL), "play");
  assert.equal(resolveMenuAccelerator(key("y"), ALL), "copyTitle");
  assert.equal(resolveMenuAccelerator(key("Delete"), ALL), "delete");
});

test("Ctrl / Cmd / Alt 付きは扱わない", () => {
  assert.equal(resolveMenuAccelerator(key("p", { ctrlKey: true }), ALL), null);
  assert.equal(resolveMenuAccelerator(key("p", { metaKey: true }), ALL), null);
  assert.equal(resolveMenuAccelerator(key("p", { altKey: true }), ALL), null);
});

test("メニューに出ていない項目のキーは何もしない", () => {
  const shown = ["play", "queue"];
  assert.equal(resolveMenuAccelerator(key("r"), shown), null); // プレイリスト表示中でない
  assert.equal(resolveMenuAccelerator(key("Delete"), shown), null);
  assert.equal(resolveMenuAccelerator(key("q"), shown), "queue");
});

test("割り当ての無いキー・数字は null", () => {
  assert.equal(resolveMenuAccelerator(key("z"), ALL), null);
  assert.equal(resolveMenuAccelerator(key("3"), ALL), null);
  assert.equal(resolveMenuAccelerator(key("Enter"), ALL), null);
});

test("menuAcceleratorOf は表示用の表記を返す", () => {
  assert.equal(menuAcceleratorOf("delete")?.hint, "Del");
  assert.equal(menuAcceleratorOf("convertReplace"), undefined);
});
