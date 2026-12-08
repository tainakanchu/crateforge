// 画面 (ビュー) の切り替え手順。サイドバー・Ctrl+L・コマンドパレットが同じ手順を使う。
// ストアの setter は引数で受ける (テストで差し替えるため)。

import type { ViewMode } from "../types/playback.ts";

export interface NavigationStore {
  exitTriage: () => void;
  setViewMode: (mode: ViewMode) => void;
  setSelectedPlaylistId: (id: number | null) => void;
  setSearchQuery: (query: string) => void;
}

/** プレイリスト以外のビューへ移る (Triage を閉じ、検索を解除する)。 */
export function goView(store: NavigationStore, mode: Exclude<ViewMode, "playlist">): void {
  // ナビ切替時は Triage を閉じる（Inbox 再クリックでリストに戻る）
  store.exitTriage();
  store.setViewMode(mode);
  store.setSelectedPlaylistId(null);
  store.setSearchQuery("");
}

/** プレイリストを開く (Triage を閉じ、検索を解除する)。 */
export function openPlaylist(store: NavigationStore, playlistId: number): void {
  store.exitTriage();
  store.setViewMode("playlist");
  store.setSelectedPlaylistId(playlistId);
  store.setSearchQuery("");
}
