// Windows 版の自前タイトルバーを出す条件 (docs/ui-spec.md §2.3.2)。
// 実行: pnpm test
import { test } from "vitest";
import assert from "node:assert/strict";
import {
  customTitlebar,
  dragRegion,
  isWindowsUserAgent,
  usesCustomTitlebar,
} from "../../src/lib/windowChrome.ts";

const WIN_UA =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
const MAC_UA =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";
const LINUX_UA = "Mozilla/5.0 (X11; Ubuntu; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko)";

test("User-Agent で Windows を見分ける (WebView2 は Windows NT)", () => {
  assert.equal(isWindowsUserAgent(WIN_UA), true);
  assert.equal(isWindowsUserAgent(MAC_UA), false);
  assert.equal(isWindowsUserAgent(LINUX_UA), false);
  assert.equal(isWindowsUserAgent(""), false);
});

test("自前のタイトルバーは Windows のデスクトップ版のメインウィンドウだけ", () => {
  assert.equal(usesCustomTitlebar({ isTauri: true, userAgent: WIN_UA, windowLabel: "main" }), true);
  // macOS / Linux は OS の枠のまま
  assert.equal(usesCustomTitlebar({ isTauri: true, userAgent: MAC_UA, windowLabel: "main" }), false);
  assert.equal(usesCustomTitlebar({ isTauri: true, userAgent: LINUX_UA, windowLabel: "main" }), false);
  // DJ アシストは独自のヘッダー
  assert.equal(usesCustomTitlebar({ isTauri: true, userAgent: WIN_UA, windowLabel: "assist" }), false);
  // ブラウザ表示 (Windows のブラウザでも) はウィンドウボタンを出さない
  assert.equal(usesCustomTitlebar({ isTauri: false, userAgent: WIN_UA, windowLabel: null }), false);
});

test("テスト環境 (Tauri の外) では自前のタイトルバーを使わない", () => {
  assert.equal(customTitlebar, false);
});

test("ドラッグ領域の属性は自前のタイトルバーのときだけ付ける", () => {
  assert.deepEqual(dragRegion("self", false), {});
  assert.deepEqual(dragRegion("deep", false), {});
  assert.deepEqual(dragRegion("self", true), { "data-tauri-drag-region": "" });
  assert.deepEqual(dragRegion("deep", true), { "data-tauri-drag-region": "deep" });
  // 既定はこの環境の判定 (テストでは false)
  assert.deepEqual(dragRegion(), {});
});
