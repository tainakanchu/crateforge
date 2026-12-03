// 曲の右クリックメニュー (TrackContextMenu) のアクセラレータキー (1 文字で項目を実行する)。
// メニューの表示・キー操作・ショートカット一覧 (ShortcutHelp)・テストがこの表を共有する。
// tests/desktop/contextMenuKeys.test.ts で固定。
//
// - 数字 (0〜5 / Shift+1〜5) はレーティングに使っているので割り当てない。
// - 大文字小文字は区別しない。Ctrl / Cmd / Alt を押しているときは扱わない。
// - プレイリスト追加のサブメニュー (絞り込み入力) を開いているあいだは扱わない (文字は絞り込みへ)。

/** アクセラレータを持つメニュー項目の ID (TrackContextMenu の項目 ID と同じ)。 */
export type MenuAcceleratorId =
  | "play"
  | "crate"
  | "playlist"
  | "playnext"
  | "queue"
  | "analyze"
  | "similar"
  | "convert"
  | "info"
  | "editTitle"
  | "copyTitle"
  | "reveal"
  | "remove"
  | "delete"
  | "addtag";

export interface MenuAccelerator {
  id: MenuAcceleratorId;
  /** `KeyboardEvent.key` と比べる値。1 文字は大文字で書く (比較は大文字小文字を区別しない)。 */
  key: string;
  /** メニューの項目に添える表記。 */
  hint: string;
  /** ショートカット一覧に出す説明 (メニューの項目名)。 */
  label: string;
}

/** メニューの上からの並び順。キーは重複させない。 */
export const MENU_ACCELERATORS: readonly MenuAccelerator[] = [
  { id: "play", key: "P", hint: "P", label: "再生" },
  { id: "crate", key: "C", hint: "C", label: "Crate に追加" },
  { id: "playlist", key: "L", hint: "L", label: "プレイリストに追加…（サブメニューを開く）" },
  { id: "playnext", key: "N", hint: "N", label: "次に再生" },
  { id: "queue", key: "Q", hint: "Q", label: "キューに追加" },
  { id: "analyze", key: "A", hint: "A", label: "解析 (BPM / Key / Energy)" },
  { id: "similar", key: "S", hint: "S", label: "似た曲を探す" },
  { id: "convert", key: "V", hint: "V", label: "形式を変換…" },
  { id: "info", key: "I", hint: "I", label: "情報を見る / 編集" },
  { id: "editTitle", key: "E", hint: "E", label: "曲名を編集（1 曲のとき）" },
  { id: "copyTitle", key: "Y", hint: "Y", label: "曲名をコピー" },
  { id: "reveal", key: "F", hint: "F", label: "Finder / エクスプローラー / ファイルマネージャで表示" },
  { id: "remove", key: "R", hint: "R", label: "このプレイリストから外す（プレイリスト表示中）" },
  { id: "delete", key: "Delete", hint: "Del", label: "ライブラリから削除…" },
  { id: "addtag", key: "T", hint: "T", label: "ジャンルタグを追加…" },
];

const BY_ID = new Map(MENU_ACCELERATORS.map((a) => [a.id, a]));

/** 項目 ID のアクセラレータ (無ければ undefined)。 */
export function menuAcceleratorOf(id: string): MenuAccelerator | undefined {
  return BY_ID.get(id as MenuAcceleratorId);
}

/** resolveMenuAccelerator が読むキーイベントの部分。 */
export interface MenuKeyEvent {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
}

/**
 * キーに対応するメニュー項目の ID。メニューに今出ている (操作できる) 項目 available に
 * 含まれないものは返さない (例: プレイリスト表示中でなければ R は何もしない)。
 * 修飾キー (Ctrl / Cmd / Alt) 付きは扱わない。Shift は見ない (大文字小文字を区別しない)。
 */
export function resolveMenuAccelerator(
  e: MenuKeyEvent,
  available: readonly string[],
): MenuAcceleratorId | null {
  if (e.ctrlKey || e.metaKey || e.altKey) return null;
  const key = e.key.length === 1 ? e.key.toUpperCase() : e.key;
  const hit = MENU_ACCELERATORS.find((a) => a.key === key);
  if (!hit || !available.includes(hit.id)) return null;
  return hit.id;
}
