import { test } from "vitest";
import { covers } from "behoove";
import assert from "node:assert/strict";
import {
  compareWithSort,
  foldForSort,
  naturalCompare,
  sortKeyOf,
} from "../../src/lib/sortKey.ts";
import { trackList } from "./trackList.test-stories.ts";

// サーバーの natural_sort.rs (sort_key / natural_cmp) と同じ規則 (#156)。

test("かな・全角半角・大文字小文字を畳む", () => {
  assert.equal(foldForSort("サクラ"), "さくら");
  assert.equal(foldForSort("ｻｸﾗ"), "さくら");
  assert.equal(foldForSort("ｶﾞｷﾞ"), "がぎ");
  assert.equal(foldForSort("ＡＢＣ"), "abc");
  assert.equal(foldForSort("Song"), "Song"); // ASCII はそのまま (比較が大文字小文字を無視する)
});

test("読み (Sort 項目) が表示値より優先、空白のみは無いのと同じ", () => {
  assert.equal(sortKeyOf("うみ", "海"), "うみ");
  assert.equal(sortKeyOf("アイ", "愛"), "あい");
  assert.equal(sortKeyOf("  ", "Beta"), "Beta");
  assert.equal(sortKeyOf(null, "  "), null);
  assert.equal(sortKeyOf(undefined, undefined), null);
});

test("自然順: 数字は数値として、文字は大文字小文字を無視", () => {
  const sorted = ["Bulk Song 10", "bulk song 2", "Bulk Song 1"].sort(naturalCompare);
  assert.deepEqual(sorted, ["Bulk Song 1", "bulk song 2", "Bulk Song 10"]);
  assert.equal(naturalCompare("01", "1"), 1);
  assert.equal(naturalCompare("abc", "ABC"), 0);
  assert.equal(naturalCompare("2 Unlimited", "ABBA"), -1);
});

test("日本語の曲名はかな順に近く、漢字は読みを付けるとその位置に", () => {
  covers(trackList.stories.nameSortOrder);
  const rows: [string | null, string][] = [
    [null, "さくら"],
    [null, "アイ"],
    ["うみ", "海"],
    [null, "ｶｾﾞ"],
    [null, "Zebra"],
    [null, "apple"],
    [null, "空"],
    [null, "東京"],
  ];
  const order = [...rows]
    .sort((a, b) => compareWithSort(a[0], a[1], b[0], b[1]))
    .map((r) => r[1]);
  // サーバーの japanese_titles_sort_by_folded_key_and_sort_name と同じ並び。
  assert.deepEqual(order, ["apple", "Zebra", "アイ", "海", "ｶｾﾞ", "さくら", "東京", "空"]);
});
