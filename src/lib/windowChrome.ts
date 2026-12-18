import { isTauri } from "./env";

/**
 * Windows 版のメインウィンドウは OS のタイトルバーを消し、ツールバーをタイトルバーとして使う
 * (`desktop_mode.rs` の `create_main_window` で `decorations(false)`)。
 * フロントは同じ条件で、ウィンドウボタン (最小化 / 最大化 / 閉じる) とドラッグ領域を出す。
 *
 * 判定は起動時に同期で決める (描画後に切り替えるとツールバーの高さ・余白がちらつくため)。
 * `@tauri-apps/plugin-os` は入っていないので、WebView2 の User-Agent (`Windows NT ...`) で見る。
 */
export interface WindowChromeEnv {
  /** Tauri の WebView 内か (ブラウザ表示・テストでは false)。 */
  isTauri: boolean;
  /** `navigator.userAgent`。 */
  userAgent: string;
  /** このウィンドウの label (メインは `main`、DJ アシストは `assist`)。 */
  windowLabel: string | null;
}

/** User-Agent が Windows か。 */
export function isWindowsUserAgent(userAgent: string): boolean {
  return /\bWindows\b/.test(userAgent);
}

/**
 * 自前のタイトルバー (ウィンドウボタン・ドラッグ領域) を使うか。
 * Windows のデスクトップ版のメインウィンドウだけ。ブラウザ表示 (vite dev・Web クライアント) と
 * macOS / Linux (OS の枠のまま) と DJ アシスト (独自のヘッダーを持つ) では使わない。
 */
export function usesCustomTitlebar(env: WindowChromeEnv): boolean {
  return env.isTauri && env.windowLabel === "main" && isWindowsUserAgent(env.userAgent);
}

function currentWindowLabel(): string | null {
  if (!isTauri) return null;
  // `getCurrentWindow()` と同じ情報。import の副作用を避けて直接読む。
  const internals = (window as unknown as {
    __TAURI_INTERNALS__?: { metadata?: { currentWindow?: { label?: string } } };
  }).__TAURI_INTERNALS__;
  return internals?.metadata?.currentWindow?.label ?? null;
}

/** このウィンドウで自前のタイトルバーを使うか (起動時に確定)。 */
export const customTitlebar: boolean = usesCustomTitlebar({
  isTauri,
  userAgent: typeof navigator !== "undefined" ? navigator.userAgent : "",
  windowLabel: currentWindowLabel(),
});

/**
 * ドラッグ領域にする要素へ付ける属性。自前のタイトルバーのときだけ付ける
 * (macOS / Linux では OS のタイトルバーがあるので、ツールバーでウィンドウを動かさない)。
 *
 * Tauri v2 (2.11) の `data-tauri-drag-region`:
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
