import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  Playlist,
  Track,
  SortField,
  SortOrder,
  SmartCriteria,
  SearchToSmart,
  SmartRestoreReport,
  M3uImportReport,
  M3uExportReport,
} from "../types";

export async function getPlaylists(): Promise<Playlist[]> {
  return invoke("get_playlists");
}

/// プレイリストの曲を取得する。`query` を渡すとライブラリ検索と同じ DSL
/// （フリーテキスト / `artist:` `year:` `key:compat:` …）でプレイリスト内を絞り込む。
export async function getPlaylistTracks(
  playlistId: number,
  limit?: number,
  offset?: number,
  sortField?: SortField,
  sortOrder?: SortOrder,
  query?: string,
): Promise<Track[]> {
  return invoke("get_playlist_tracks", {
    playlistId,
    limit,
    offset,
    sortField,
    sortOrder,
    query,
  });
}

// 書き込み系の末尾の `activityGroup` (#126): 同じ値を渡したコマンド群は操作履歴で 1 件にまとまる。
export async function createPlaylist(
  name: string,
  parentPersistentId?: string | null,
  isFolder?: boolean,
  activityGroup?: string,
): Promise<Playlist> {
  return invoke("create_playlist", {
    name,
    parentPersistentId: parentPersistentId ?? null,
    isFolder: isFolder ?? false,
    activityGroup,
  });
}

export async function renamePlaylist(
  playlistId: number,
  name: string,
  activityGroup?: string,
): Promise<void> {
  return invoke("rename_playlist", { playlistId, name, activityGroup });
}

/**
 * プレイリストを削除する。フォルダで `withContents` が true なら中身 (子孫) ごと削除、
 * false / 省略なら中身は残してフォルダの親へ繰り上げる。
 */
export async function deletePlaylist(
  playlistId: number,
  withContents = false,
  activityGroup?: string,
): Promise<void> {
  return invoke("delete_playlist", { playlistId, withContents, activityGroup });
}

/** プレイリストの実際の曲数 (スマートはライブ評価、フォルダは子孫の和集合)。 */
export async function getPlaylistTrackCount(playlistId: number): Promise<number> {
  return invoke("get_playlist_track_count", { playlistId });
}

/** 全スマートプレイリストのライブ評価件数 (playlistId → 件数)。 */
export async function getSmartPlaylistCounts(): Promise<Record<number, number>> {
  return invoke("get_smart_playlist_counts");
}

export async function addTracksToPlaylist(
  playlistId: number,
  trackIds: number[],
  activityGroup?: string,
): Promise<number> {
  return invoke("add_tracks_to_playlist", { playlistId, trackIds, activityGroup });
}

export async function removeTrackFromPlaylist(
  playlistId: number,
  trackId: number,
  activityGroup?: string,
): Promise<void> {
  return invoke("remove_track_from_playlist", { playlistId, trackId, activityGroup });
}

/// 複数曲をまとめてプレイリストから外す (1 トランザクション)。各 ID につき最初の
/// 出現 1 つだけを外す (単曲版と同じ意味)。外した行数を返す。
export async function removeTracksFromPlaylist(
  playlistId: number,
  trackIds: number[],
  activityGroup?: string,
): Promise<number> {
  return invoke("remove_tracks_from_playlist", { playlistId, trackIds, activityGroup });
}

/// プレイリストの曲順を orderedTrackIds で全置換する (手動並べ替え)。
/// baseTrackIds は並べ替えを始めたときの全曲順で、DB の曲順がそれと同じときだけ書き込む
/// (照合と書き込みは 1 トランザクション)。違っていたら何も書かず "changed" を返す。
export async function reorderPlaylistTracks(
  playlistId: number,
  baseTrackIds: readonly number[],
  orderedTrackIds: readonly number[],
  activityGroup?: string,
): Promise<"reordered" | "changed"> {
  return invoke("reorder_playlist_tracks", {
    playlistId,
    baseTrackIds,
    orderedTrackIds,
    activityGroup,
  });
}

// ===== Smart playlists =====

export async function createSmartPlaylist(
  name: string,
  criteria: SmartCriteria,
  activityGroup?: string,
): Promise<Playlist> {
  return invoke("create_smart_playlist", { name, criteria, activityGroup });
}

/// 検索クエリ (検索欄 + 絞り込みチップ) を、同じ曲に一致するスマート条件にする (#127)。
/// 表せないトークンがあれば criteria は null で、unsupported にトークンと理由が入る。
export async function searchToSmartCriteria(query: string): Promise<SearchToSmart> {
  return invoke("search_to_smart_criteria", { query });
}

export async function updateSmartCriteria(
  playlistId: number,
  criteria: SmartCriteria,
  activityGroup?: string,
): Promise<void> {
  return invoke("update_smart_criteria", { playlistId, criteria, activityGroup });
}

export async function getSmartCriteria(playlistId: number): Promise<SmartCriteria | null> {
  return invoke("get_smart_criteria", { playlistId });
}

/// 既存ライブラリ向け: iTunes XML (複数可・先頭のファイルを優先) のスマートプレイリスト条件を、
/// Persistent ID が一致するプレイリストへ復元する。曲・プレイリスト自体は取り込まない。
/// `overwrite` が false なら既に条件があるプレイリストは変更しない。
export async function restoreItunesSmartPlaylists(
  paths: string[],
  overwrite: boolean,
): Promise<SmartRestoreReport> {
  return invoke("restore_itunes_smart_playlists", { paths, overwrite });
}

/// M3U / M3U8 から新しいプレイリストを作る (#290)。ライブラリに無い曲はファイルがあれば取り込み、
/// 見つからない曲は報告だけする。入れる曲が無ければプレイリストは作らない (`playlist` が null)。
export async function importM3uPlaylist(
  path: string,
  activityGroup?: string,
): Promise<M3uImportReport> {
  return invoke("import_m3u_playlist", { path, activityGroup });
}

/// プレイリスト (スマートはいまの評価結果) を M3U8 で書き出す (#290)。フォルダは不可。
/// `relativePaths` が true なら書き出し先からの相対パス (別ドライブの曲だけ絶対パス)。
export async function exportPlaylistM3u(
  playlistId: number,
  outputPath: string,
  relativePaths: boolean,
): Promise<M3uExportReport> {
  return invoke("export_playlist_m3u", { playlistId, outputPath, relativePaths });
}

/// スマートプレイリストの曲をライブ評価で取得する。`query` は通常プレイリストと同じく
/// プレイリスト内検索として criteria の結果へ AND で効く。
export async function getSmartPlaylistTracks(
  playlistId: number,
  limit?: number,
  offset?: number,
  sortField?: SortField,
  sortOrder?: SortOrder,
  query?: string,
): Promise<Track[]> {
  return invoke("get_smart_playlist_tracks", {
    playlistId,
    limit,
    offset,
    sortField,
    sortOrder,
    query,
  });
}

/// プレイリスト (スマート含む) の一覧の件数 (getPlaylistTracks / getSmartPlaylistTracks の
/// 全ページぶん)。`query` はプレイリスト内検索。
export async function countPlaylistTracks(playlistId: number, query?: string): Promise<number> {
  return invoke("count_playlist_tracks", { playlistId, query: query || null });
}

/// プレイリスト (スマート含む) の一覧の trackId を表示順で全件取得する。sortField を省くと
/// 通常プレイリストは手動順 (sort_index)、スマートは criteria の並び。
export async function getPlaylistTrackIds(
  playlistId: number,
  query?: string,
  sortField?: SortField,
  sortOrder?: SortOrder,
  /** 渡すと、そのうち一覧に入っている ID だけを表示順で返す。 */
  only?: readonly number[],
): Promise<number[]> {
  return invoke("get_playlist_track_ids", {
    playlistId,
    query: query || null,
    sortField,
    sortOrder,
    only: only ?? null,
  });
}

// ===== ライブラリ変更通知 =====

/// API 経由などライブラリ変更時に発火するイベントを購読する。
/// `library-changed` の付随情報。`artworkChanged` は埋め込みアートワークが
/// 変わりうる書き込み (API の artwork PUT/DELETE・upload repair・同期) のときだけ true。
/// 古いバックエンド / 付与されないイベントでは false 扱い。
export interface LibraryChangedInfo {
  artworkChanged: boolean;
}

export function onLibraryChanged(
  cb: (playlistId: number | null, info: LibraryChangedInfo) => void,
): Promise<UnlistenFn> {
  return listen<{ playlistId?: number | null; artworkChanged?: boolean } | null>(
    "library-changed",
    (e) =>
      cb(e.payload?.playlistId ?? null, {
        artworkChanged: e.payload?.artworkChanged === true,
      }),
  );
}
