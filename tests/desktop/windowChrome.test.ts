// Windows / macOS でツールバーがタイトルバーを兼ねる条件 (docs/ui-spec.md §2.3.2)。
// 実行: pnpm test
import { test } from "vitest";
import assert from "node:assert/strict";
import {
  customTitlebar,
  detectTitlebar,
  dragRegion,
  isMacUserAgent,
  isWindowsUserAgent,
  titlebarClass,
  titlebarKind,
} from "../../src/lib/windowChrome.ts";

const WIN_UA =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
const MAC_UA =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";
const LINUX_UA = "Mozilla/5.0 (X11; Ubuntu; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko)";
const IPHONE_UA =
  "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148";
const IPAD_UA =
  "Mozilla/5.0 (iPad; CPU OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148";

const env = (over: Partial<Parameters<typeof detectTitlebar>[0]>) => ({
  isTauri: true,
  userAgent: LINUX_UA,
  maxTouchPoints: 0,
  windowLabel: "main",
  ...over,
});

test("User-Agent で Windows を見分ける (WebView2 は Windows NT)", () => {
  assert.equal(isWindowsUserAgent(WIN_UA), true);
  assert.equal(isWindowsUserAgent(MAC_UA), false);
  assert.equal(isWindowsUserAgent(LINUX_UA), false);
  assert.equal(isWindowsUserAgent(""), false);
});

test("User-Agent で Mac を見分ける (WKWebView は Macintosh。iPhone / iPad は含めない)", () => {
  assert.equal(isMacUserAgent(MAC_UA), true);
  assert.equal(isMacUserAgent(WIN_UA), false);
  assert.equal(isMacUserAgent(LINUX_UA), false);
  assert.equal(isMacUserAgent(IPHONE_UA, 5), false);
  assert.equal(isMacUserAgent(IPAD_UA, 5), false);
  // iPad のデスクトップ用 User-Agent は Mac と同じ文字列。タッチの点数で見分ける
  assert.equal(isMacUserAgent(MAC_UA, 5), false);
  assert.equal(isMacUserAgent(""), false);
});

test("ツールバーがタイトルバーを兼ねるのは Windows / macOS のデスクトップ版のメインウィンドウだけ", () => {
  assert.equal(detectTitlebar(env({ userAgent: WIN_UA })), "windows");
  // タッチ対応の Windows 機でも変わらない
  assert.equal(detectTitlebar(env({ userAgent: WIN_UA, maxTouchPoints: 10 })), "windows");
  assert.equal(detectTitlebar(env({ userAgent: MAC_UA })), "macos");
  // Linux は OS の枠のまま
  assert.equal(detectTitlebar(env({ userAgent: LINUX_UA })), null);
  for (const userAgent of [WIN_UA, MAC_UA]) {
    // DJ アシストは独自のヘッダー
    assert.equal(detectTitlebar(env({ userAgent, windowLabel: "assist" })), null);
    // ブラウザ表示 (Windows / Mac のブラウザでも) は兼ねない
    assert.equal(detectTitlebar(env({ userAgent, isTauri: false, windowLabel: null })), null);
  }
});

test("帯のクラス: macOS のフルスクリーンだけ信号機ボタンの余白を外す", () => {
  assert.equal(titlebarClass("windows", false), " titlebar-band win-chrome");
  assert.equal(titlebarClass("macos", false), " titlebar-band mac-chrome");
  assert.equal(titlebarClass("macos", true), " titlebar-band mac-chrome mac-fullscreen");
  assert.equal(titlebarClass(null, false), "");
});

test("テスト環境 (Tauri の外) ではツールバーがタイトルバーを兼ねない", () => {
  assert.equal(titlebarKind, null);
  assert.equal(customTitlebar, false);
});

test("ドラッグ領域の属性はタイトルバーを兼ねるときだけ付ける", () => {
  assert.deepEqual(dragRegion("self", false), {});
  assert.deepEqual(dragRegion("deep", false), {});
  assert.deepEqual(dragRegion("self", true), { "data-tauri-drag-region": "" });
  assert.deepEqual(dragRegion("deep", true), { "data-tauri-drag-region": "deep" });
  // 既定はこの環境の判定 (テストでは false)
  assert.deepEqual(dragRegion(), {});
});
