// M3U / M3U8 の取り込み・書き出し (#290) の表示まわりの純粋な処理。
// React / Tauri を読まない (node 環境のテストから読むため)。

import type { M3uExportReport, M3uImportReport } from "../types";

/** ファイル選択ダイアログの拡張子。 */
export const M3U_EXTENSIONS = ["m3u8", "m3u"] as const;

/** 書き出し対象のプレイリスト (サイドバー・コマンドの判定に使う最小限の形)。 */
export interface M3uExportable {
  playlistId: number;
  name: string;
  isFolder: boolean;
}

/** 書き出せるか。フォルダは書き出せない (理由を返す)。 */
export function m3uExportBlockedReason(pl: M3uExportable | null | undefined): string | null {
  if (!pl) return "プレイリストを表示してください";
  if (pl.isFolder) return "フォルダは書き出せません";
  return null;
}

/** 表示中のプレイリスト (無ければ null)。 */
export function currentM3uTarget<P extends M3uExportable>(
  viewMode: string,
  selectedPlaylistId: number | null,
  playlists: readonly P[],
): P | null {
  if (viewMode !== "playlist" || selectedPlaylistId == null) return null;
  return playlists.find((p) => p.playlistId === selectedPlaylistId) ?? null;
}

// Windows / macOS / Linux のどれでもファイル名に使えない文字と制御文字。
const UNSAFE_FILE_CHARS = /[\\/:*?"<>|\u0000-\u001f]/g;

/** 保存ダイアログの初期ファイル名 (`<プレイリスト名>.m3u8`)。使えない文字は `_` にする。 */
export function m3uFileName(playlistName: string): string {
  const base = playlistName
    .replace(UNSAFE_FILE_CHARS, "_")
    .trim()
    // Windows は末尾のピリオド・空白を落とすので付けない。
    .replace(/[. ]+$/, "");
  return `${base || "playlist"}.m3u8`;
}

/** 取り込み結果に、一覧で見せたい問題 (見つからない・取り込めない・URL) があるか。 */
export function m3uImportHasIssues(r: M3uImportReport): boolean {
  return r.missing.length > 0 || r.failed.length > 0 || r.skippedUrls.length > 0;
}

/** 取り込み結果の 1 行の要約 (ステータス行・トースト用)。 */
export function summarizeM3uImport(r: M3uImportReport): string {
  const parts: string[] = [];
  if (r.matched > 0) parts.push(`ライブラリの曲 ${r.matched}`);
  if (r.imported > 0) parts.push(`新たに取り込み ${r.imported}`);
  if (r.missing.length > 0) parts.push(`見つからない ${r.missing.length}`);
  if (r.failed.length > 0) parts.push(`取り込めない ${r.failed.length}`);
  if (r.skippedUrls.length > 0) parts.push(`URL ${r.skippedUrls.length} (対象外)`);
  const detail = parts.length > 0 ? `（${parts.join(" / ")}）` : "";
  if (!r.playlist) return `取り込める曲がありませんでした${detail}`;
  const count = r.matched + r.imported;
  return `プレイリスト「${r.playlist.name}」を作成しました: ${count} 曲${detail}`;
}

/** 書き出し結果の 1 行の要約。 */
export function summarizeM3uExport(r: M3uExportReport): string {
  const notes: string[] = [];
  if (r.missingFiles > 0) notes.push(`リンク切れ ${r.missingFiles} 曲を含む`);
  if (r.skipped > 0) notes.push(`場所が不明な ${r.skipped} 曲は除外`);
  if (r.absoluteFallbacks > 0) notes.push(`別ドライブの ${r.absoluteFallbacks} 曲は絶対パス`);
  const tail = notes.length > 0 ? `（${notes.join(" / ")}）` : "";
  return `${r.trackCount} 曲を書き出しました${tail} → ${r.outputPath}`;
}
