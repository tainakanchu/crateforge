import { isTauri } from "./env";

/**
 * メインウィンドウは、Windows と macOS ではツールバーをタイトルバーとして使う
 * (`desktop_mode.rs` の `create_main_window`)。
 * - Windows: `decorations(false)`。ウィンドウボタン (最小化 / 最大化 / 閉じる) もフロントが出す。
 * - macOS: タイトルバーを透明にして重ねる (Overlay)。左上の信号機ボタンは OS のものなので、
 *   フロントはその場所を空けるだけ (ボタンは出さない)。
 * どちらもドラッグ領域はフロントが付ける。
 *
 * 判定は起動時に同期で決める (描画後に切り替えるとツールバーの高さ・余白がちらつくため)。
 * `@tauri-apps/plugin-os` は入っていないので、WebView の User-Agent で見る
 * (WebView2 は `Windows NT ...`、WKWebView は `Macintosh; Intel Mac OS X ...`)。
 */
export interface WindowChromeEnv {
  /** Tauri の WebView 内か (ブラウザ表示・テストでは false)。 */
  isTauri: boolean;
  /** `navigator.userAgent`。 */
  userAgent: string;
  /** `navigator.maxTouchPoints`。iPad はデスクトップ用の User-Agent だと Mac と同じ文字列になるので、これで見分ける。 */
  maxTouchPoints: number;
  /** このウィンドウの label (メインは `main`、DJ アシストは `assist`)。 */
  windowLabel: string | null;
}

/** ツールバーが兼ねるタイトルバーの種類。`null` は OS の枠のまま。 */
export type TitlebarKind = "windows" | "macos";

/** User-Agent が Windows か。 */
export function isWindowsUserAgent(userAgent: string): boolean {
  return /\bWindows\b/.test(userAgent);
}

/** User-Agent が Mac か (iPhone / iPad の `like Mac OS X` は含めない)。 */
export function isMacUserAgent(userAgent: string, maxTouchPoints = 0): boolean {
  return /\bMacintosh\b/.test(userAgent) && maxTouchPoints === 0;
}

/**
 * ツールバーがタイトルバーを兼ねるか。兼ねるならその種類。
 * Windows / macOS のデスクトップ版のメインウィンドウだけ。ブラウザ表示 (vite dev・Web クライアント) と
 * Linux (OS の枠のまま) と DJ アシスト (独自のヘッダーを持つ) では使わない。
 */
export function detectTitlebar(env: WindowChromeEnv): TitlebarKind | null {
  if (!env.isTauri || env.windowLabel !== "main") return null;
  if (isWindowsUserAgent(env.userAgent)) return "windows";
  if (isMacUserAgent(env.userAgent, env.maxTouchPoints)) return "macos";
  return null;
}

function currentWindowLabel(): string | null {
  if (!isTauri) return null;
  // `getCurrentWindow()` と同じ情報。import の副作用を避けて直接読む。
  const internals = (window as unknown as {
    __TAURI_INTERNALS__?: { metadata?: { currentWindow?: { label?: string } } };
  }).__TAURI_INTERNALS__;
  return internals?.metadata?.currentWindow?.label ?? null;
}

/** このウィンドウのタイトルバーの種類 (起動時に確定)。 */
export const titlebarKind: TitlebarKind | null = detectTitlebar({
  isTauri,
  userAgent: typeof navigator !== "undefined" ? navigator.userAgent : "",
  maxTouchPoints: typeof navigator !== "undefined" ? (navigator.maxTouchPoints ?? 0) : 0,
  windowLabel: currentWindowLabel(),
});

/** このウィンドウでツールバーがタイトルバーを兼ねるか (起動時に確定)。 */
export const customTitlebar: boolean = titlebarKind !== null;

/**
 * `.app` に付けるクラス。`titlebar-band` は上端の帯 (高さ・そろえ) で両方に共通、
 * `win-chrome` / `mac-chrome` はボタンの場所の空け方。
 * macOS のフルスクリーンでは信号機ボタンが隠れるので `mac-fullscreen` で余白を外す。
 */
export function titlebarClass(kind: TitlebarKind | null, fullscreen: boolean): string {
  if (kind === "windows") return " titlebar-band win-chrome";
  if (kind === "macos") return " titlebar-band mac-chrome" + (fullscreen ? " mac-fullscreen" : "");
  return "";
}

/**
 * ドラッグ領域にする要素へ付ける属性。ツールバーがタイトルバーを兼ねるときだけ付ける
 * (Linux では OS のタイトルバーがあるので、ツールバーでウィンドウを動かさない)。
 *
 * Tauri v2 (2.13) の `data-tauri-drag-region`:
 * - 値なし (`self`): その要素自体を押したときだけドラッグ (子要素は対象外)。
 * - `deep`: 子孫のどこを押してもドラッグ (ボタン・入力欄・role=button などは除く)。
 * ボタンなどの操作できる要素は、どちらでも押してもドラッグにならない。
 * ツールバーはポップオーバー (fixed 配置の div) を子に持つので `self` を使う。
 */
export function dragRegion(
  mode: "self" | "deep" = "self",
  enabled: boolean = customTitlebar,
): { "data-tauri-drag-region"?: "" | "deep" } {
  if (!enabled) return {};
  return { "data-tauri-drag-region": mode === "deep" ? "deep" : "" };
}
