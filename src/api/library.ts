import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  Track,
  AlbumRow,
  ArtistRow,
  ImportResult,
  ExportResult,
  ImportFileResult,
  ImportSummary,
  ImportPlanItem,
  ImportActionItem,
  ImportActionsSummary,
  PreparedDrop,
  DropArtwork,
  ArtworkEmbedSummary,
  ImportActionResult,
  LibraryStats,
  TrackEdit,
  GenreTagCount,
  Tag,
  TagCount,
  SortField,
  SortOrder,
  TechMetaRefreshSummary,
  FileCheckSummary,
} from "../types";

export async function importLibrary(xmlPath: string): Promise<ImportResult> {
  return invoke("import_library", { xmlPath });
}

export async function exportLibrary(outputPath: string): Promise<ExportResult> {
  return invoke("export_library", { outputPath });
}

export async function importFiles(paths: string[]): Promise<ImportFileResult> {
  return invoke("import_files", { paths });
}

/**
 * フォルダ (とファイル) をまとめて取り込む。フォルダは Rust 側で再帰的に走査され、
 * 対応拡張子のファイルだけが取り込まれる。既存パスはスキップされる。
 */
export async function importFolders(paths: string[]): Promise<ImportSummary> {
  return invoke("import_folders", { paths });
}

/**
 * 取り込み前の計画。フォルダを展開してタグを読み、ライブラリの既存曲と照合する
 * (取り込み済み検出)。進捗は `import-plan-progress`。
 */
export async function planImport(paths: string[]): Promise<ImportPlanItem[]> {
  return invoke("plan_import", { paths });
}

/** 計画に対する指示 (取り込む / スキップ / 置き換え) どおりに取り込む。進捗は `import-progress`。 */
export async function importWithActions(items: ImportActionItem[]): Promise<ImportActionsSummary> {
  return invoke("import_with_actions", { items });
}

/**
 * ドラッグ＆ドロップされたパスのうち zip を展開し、展開先フォルダに置き換える
 * (zip 以外はそのまま)。整理 ON なら一時フォルダへ、OFF なら zip の隣へ展開する。
 */
export async function prepareDropPaths(paths: string[]): Promise<PreparedDrop> {
  return invoke("prepare_drop_paths", { paths });
}

/** `prepareDropPaths` が作った一時フォルダを消す (取り込み完了 / キャンセル後)。 */
export async function cleanupImportStaging(staging: string): Promise<void> {
  return invoke("cleanup_import_staging", { staging });
}

/**
 * zip から取り込んだ曲にアートワークを埋め込む。`results` は `importWithActions` の結果。
 * 取り込み / 置き換えに成功し、まだ埋め込みアートワークが無い曲だけが対象。
 */
export async function embedDropArtwork(
  results: ImportActionResult[],
  artwork: DropArtwork[],
): Promise<ArtworkEmbedSummary> {
  return invoke("embed_drop_artwork", { results, artwork });
}

/** 取り込み計画 (タグ読み・照合) の進捗を購読する。 */
export async function onImportPlanProgress(
  handler: (p: ImportProgress) => void,
): Promise<UnlistenFn> {
  return listen<ImportProgress>("import-plan-progress", (e) => handler(e.payload));
}

/** フォルダ取り込みの進捗 (`import_folders` 実行中に随時飛んでくる)。 */
export interface ImportProgress {
  done: number;
  total: number;
}

/** フォルダ取り込みの進捗を購読する。戻り値を呼ぶと購読解除。 */
export async function onImportProgress(
  handler: (p: ImportProgress) => void,
): Promise<UnlistenFn> {
  return listen<ImportProgress>("import-progress", (e) => handler(e.payload));
}

/**
 * 技術メタデータ (bitrate / sample rate / size / codec 等, #171) が未取得の曲と、
 * 実ファイルのサイズが記録と違う曲 (#291) をファイルから読み直す。タグ由来のユーザー編集列には触れない。
 * Rust 側はワーカースレッドで実行し、進捗を `tech-meta-progress` で通知する。
 */
export async function refreshTechMetadata(): Promise<TechMetaRefreshSummary> {
  return invoke("refresh_tech_metadata");
}

/** 技術情報再読み取りの進捗を購読する。戻り値を呼ぶと購読解除。 */
export async function onTechMetaProgress(
  handler: (p: ImportProgress) => void,
): Promise<UnlistenFn> {
  return listen<ImportProgress>("tech-meta-progress", (e) => handler(e.payload));
}

/**
 * ライブラリ全曲の実ファイル有無を確認し直し、`fileExists` を更新する (リンク切れ再チェック)。
 * Rust 側はワーカースレッドで実行し、進捗を `file-check-progress` で通知する。
 * 状態が変わった曲があれば `library-changed` が飛んで一覧が再読み込みされる。
 */
export async function rescanFileExistence(): Promise<FileCheckSummary> {
  return invoke("rescan_file_existence");
}

/** リンク切れ再チェックの進捗を購読する。戻り値を呼ぶと購読解除。 */
export async function onFileCheckProgress(
  handler: (p: ImportProgress) => void,
): Promise<UnlistenFn> {
  return listen<ImportProgress>("file-check-progress", (e) => handler(e.payload));
}

/**
 * 曲の実ファイルの場所を手動で指定し直す (「ファイルの場所を指定…」)。
 * Rust 側で実在するファイルか検証し、location を書き換えて `fileExists` を true にする。
 * 更新後の Track を返す (`library-changed` も飛ぶ)。
 */
/**
 * 更新後の Track。`recorded` が false (同じパスを指定し直した = 変更なし) なら操作履歴に記録しておらず、
 * 記録のトーストも出ない。
 */
export async function relocateTrackFile(
  trackId: number,
  path: string,
): Promise<Track & { recorded: boolean }> {
  return invoke("relocate_track_file", { trackId, path });
}

/** パスの付け替えの 1 曲 (付け替え例・衝突例)。衝突例の `to` は既に別の曲が使っているパス。 */
export interface RelocatePair {
  trackId: number;
  from: string;
  to: string;
  /** 付け替え先にファイルがあるか (衝突例では常に false)。 */
  exists: boolean;
}

/** パスの一括付け替え (#88) のプレビュー / 適用の結果。 */
export interface RelocateReport {
  /** 正規化した付け替え元 / 先 (末尾の区切りを除いたもの)。 */
  from: string;
  to: string;
  dryRun: boolean;
  /** 付け替え元に一致した曲 (衝突を含む)。 */
  matched: number;
  /** 付け替え先にファイルがある / 無い曲 (衝突を除く)。 */
  exists: number;
  missing: number;
  /** 付け替え先を別の曲が使っているので飛ばす曲。 */
  conflicts: number;
  /** 書き換えた曲 (プレビューでは 0)。 */
  updated: number;
  samples: RelocatePair[];
  conflictSamples: RelocatePair[];
  /** 整理先フォルダも付け替え元の下にあり、一緒に書き換える (書き換えた) とき。 */
  libraryRoot: { from: string; to: string } | null;
}

/** 付け替え元の候補 (リンク切れの曲に多いフォルダ)。 */
export interface RelocateSuggestion {
  prefix: string;
  count: number;
}

/** パスの一括付け替えのプレビュー (DB は書き換えない)。 */
export async function previewRelocatePaths(from: string, to: string): Promise<RelocateReport> {
  return invoke("preview_relocate_paths", { from, to });
}

/** パスの一括付け替えを適用する (ファイルは動かさない。操作履歴に 1 件残る)。 */
export async function relocatePaths(from: string, to: string): Promise<RelocateReport> {
  return invoke("relocate_paths", { from, to });
}

export async function relocatePathSuggestions(): Promise<RelocateSuggestion[]> {
  return invoke("relocate_path_suggestions");
}

export async function getTracks(
  limit?: number,
  offset?: number,
  sortField?: SortField,
  sortOrder?: SortOrder,
): Promise<Track[]> {
  return invoke("get_tracks", { limit, offset, sortField, sortOrder });
}

export async function searchTracks(
  query: string,
  limit?: number,
  offset?: number,
  sortField?: SortField,
  sortOrder?: SortOrder,
): Promise<Track[]> {
  return invoke("search_tracks", {
    query,
    limit,
    offset,
    sortField,
    sortOrder,
  });
}

/// ライブラリ / 検索の一覧の件数 (getTracks / searchTracks の全ページぶん)。query 省略で全曲数。
export async function countTracks(query?: string): Promise<number> {
  return invoke("count_tracks", { query: query || null });
}

/// ライブラリ / 検索の一覧の trackId を表示順で全件取得する (曲の情報は返さない)。
/// only を渡すと、そのうち一覧に入っている ID だけを表示順で返す (選択中の曲の確認・並べ直し用)。
export async function getTrackIds(
  query?: string,
  sortField?: SortField,
  sortOrder?: SortOrder,
  only?: readonly number[],
): Promise<number[]> {
  return invoke("get_track_ids", { query: query || null, sortField, sortOrder, only: only ?? null });
}

export async function getLibraryStats(): Promise<LibraryStats> {
  return invoke("get_library_stats");
}

/// 指定 ID のトラックを入力順を保って取得（欠損 ID はスキップ）。
export async function getTracksByIds(trackIds: number[]): Promise<Track[]> {
  return invoke("get_tracks_by_ids", { trackIds });
}

// 書き込み系の末尾の `activityGroup` (#126): 同じ値を渡したコマンド群は操作履歴で 1 件にまとまる
// (`api/activity.ts` の newActivityGroup)。省略すると 1 呼び出し = 1 件。
export async function updateTrack(
  trackId: number,
  edits: TrackEdit,
  activityGroup?: string,
): Promise<void> {
  return invoke("update_track", { trackId, edits, activityGroup });
}

/// trackIds の全曲に同じ編集を当てる (Get Info の保存)。操作履歴は 1 件で、曲ごとに書き直さない。
export async function updateTracks(
  trackIds: number[],
  edits: TrackEdit,
  activityGroup?: string,
): Promise<void> {
  return invoke("update_tracks", { trackIds, edits, activityGroup });
}

/// trackIds の全曲に同じ rating を付ける (1 トランザクション。失敗したらどの曲も変わらない)。
export async function setTracksRating(
  trackIds: number[],
  rating: number,
  activityGroup?: string,
): Promise<void> {
  return invoke("set_tracks_rating", { trackIds, rating, activityGroup });
}

export async function setTrackRating(
  trackId: number,
  rating: number,
  activityGroup?: string,
): Promise<void> {
  return invoke("set_track_rating", { trackId, rating, activityGroup });
}

/** ジャンルタグの追加・削除の結果。DB とファイルのタグの両方を更新する。 */
export interface GenreTagResult {
  /** ジャンルが実際に変わった曲数 (既に付いていた / もともと無かった曲は数えない) */
  updated: number;
  /** ファイルのタグへの書き込みを試みて失敗した曲数 (ファイルが無い曲は数えない) */
  fileWriteFailed: number;
}

export async function addGenreTag(
  trackIds: number[],
  tag: string,
  activityGroup?: string,
): Promise<GenreTagResult> {
  return invoke("add_genre_tag", { trackIds, tag, activityGroup });
}

export async function removeGenreTag(
  trackIds: number[],
  tag: string,
  activityGroup?: string,
): Promise<GenreTagResult> {
  return invoke("remove_genre_tag", { trackIds, tag, activityGroup });
}

/**
 * 複数のジャンルタグの追加・削除をまとめて適用する (Get Info の複数曲編集)。
 * 1 曲につき DB の更新とファイルの書き込みは 1 回ずつ。
 */
export async function editGenreTags(
  trackIds: number[],
  add: string[],
  remove: string[],
  activityGroup?: string,
): Promise<GenreTagResult> {
  return invoke("edit_genre_tags", { trackIds, add, remove, activityGroup });
}

export async function getAllGenreTags(): Promise<GenreTagCount[]> {
  return invoke("get_all_genre_tags");
}

/// first-class Tags を頻度つきで返す。
export async function getAllTags(): Promise<TagCount[]> {
  return invoke("get_all_tags");
}

/// 1 曲に付いている first-class Tags。
export async function getTrackTags(trackId: number): Promise<Tag[]> {
  return invoke("get_track_tags", { trackId });
}

/// 複数曲に同じ first-class Tag を付与 (`mood:dreamy` / free は `bridge`)。
export async function addTrackTags(
  trackIds: number[],
  tag: string,
  activityGroup?: string,
): Promise<void> {
  return invoke("add_track_tags", { trackIds, tag, activityGroup });
}

/// 複数曲から同じ first-class Tag を除去。
export async function removeTrackTags(
  trackIds: number[],
  tag: string,
  activityGroup?: string,
): Promise<void> {
  return invoke("remove_track_tags", { trackIds, tag, activityGroup });
}

/// 整理先 (ライブラリルート) を取得。未設定なら null。
export async function getLibraryRoot(): Promise<string | null> {
  return invoke("get_library_root");
}

/// 整理先 (ライブラリルート) を設定。空文字で整理を無効化。
export async function setLibraryRoot(path: string): Promise<void> {
  return invoke("set_library_root", { path });
}

/// 既存トラックのパスから整理先を自動推定。推定不可なら null。
export async function detectLibraryRoot(): Promise<string | null> {
  return invoke("detect_library_root");
}

/// 検索・スマートプレイリストの CJK 字体ゆれ吸収レベルを取得。未設定時は "standard"。
export async function getSearchFoldLevel(): Promise<string> {
  return invoke("get_search_fold_level");
}

/// 検索・スマートプレイリストの CJK 字体ゆれ吸収レベルを設定。受理値: off / light / standard。
export async function setSearchFoldLevel(level: string): Promise<void> {
  return invoke("set_search_fold_level", { level });
}

/// base64 画像データ (クリップボード等) を指定トラックのカバーアートに設定。成功件数を返す。
export async function setArtworkFromData(
  trackIds: number[],
  dataBase64: string,
  activityGroup?: string,
): Promise<number> {
  return invoke("set_artwork_from_data", { trackIds, dataBase64, activityGroup });
}

/// 画像ファイルを指定トラックのカバーアートに設定。成功件数を返す。
export async function setArtworkFromFile(
  trackIds: number[],
  path: string,
  activityGroup?: string,
): Promise<number> {
  return invoke("set_artwork_from_file", { trackIds, path, activityGroup });
}

/// 指定トラックのカバーアートを削除。成功件数を返す。
export async function removeArtwork(trackIds: number[], activityGroup?: string): Promise<number> {
  return invoke("remove_artwork", { trackIds, activityGroup });
}

/// organize (自動整理) が有効かどうかを返す。
export async function getOrganizeActive(): Promise<boolean> {
  return invoke("organize_active");
}

/** アルバム表示の対象範囲。どちらも省略するとライブラリ全体。 */
export interface AlbumScopeArgs {
  /** 検索クエリ (検索ボックス + フィルタタグ)。一致する曲だけでアルバムを束ねる。 */
  query?: string;
  /** このプレイリスト (スマート含む) の曲だけでアルバムを束ねる。 */
  playlistId?: number | null;
}

const albumScopeArgs = (scope?: AlbumScopeArgs) => ({
  query: scope?.query || null,
  playlistId: scope?.playlistId ?? null,
});

/// アルバム単位に集約して取得 (コンピは1枚に束ね済み)。scope があればその範囲の曲だけで束ねる。
export async function getAlbums(
  sortField?: SortField,
  sortOrder?: SortOrder,
  limit?: number,
  offset?: number,
  scope?: AlbumScopeArgs,
): Promise<AlbumRow[]> {
  return invoke("get_albums", { sortField, sortOrder, limit, offset, ...albumScopeArgs(scope) });
}

/// getAlbums と同じ範囲のアルバム数 (全ページぶん)。
export async function countAlbums(scope?: AlbumScopeArgs): Promise<number> {
  return invoke("count_albums", albumScopeArgs(scope));
}

/// 指定アルバムの曲を disc→track 順で取得。scope があればその範囲の曲だけ
/// (getAlbums が数えた曲数と一致する)。
export async function getAlbumTracks(albumKey: string, scope?: AlbumScopeArgs): Promise<Track[]> {
  return invoke("get_album_tracks", { albumKey, ...albumScopeArgs(scope) });
}

/// ライブラリ全体をアーティスト単位に集約して取得 (コンピは Various Artists に巻き上げ)。
/// sortField は name / trackCount / albumCount のみ有効 (他はサーバ側で name に倒れる)。
export async function getArtists(
  sortField?: SortField,
  sortOrder?: SortOrder,
  limit?: number,
  offset?: number,
  /** 検索クエリ (検索ボックス + フィルタタグ)。指定時は一致する曲を持つアーティストだけ。 */
  query?: string,
): Promise<ArtistRow[]> {
  return invoke("get_artists", { sortField, sortOrder, limit, offset, query: query || null });
}

/// getArtists と同じ検索条件のアーティスト数 (全ページぶん)。
export async function countArtists(query?: string): Promise<number> {
  return invoke("count_artists", { query: query || null });
}

/// 指定アーティストのアルバム一覧 (年→アルバム名順)。name は getArtists が返した表示名。
export async function getArtistAlbums(name: string): Promise<AlbumRow[]> {
  return invoke("get_artist_albums", { name });
}

// === library.db バックアップ / 復元 / 整合性チェック / VACUUM (#167) ===

/// library.db をバックアップする。`dest` 省略時はアプリのデータフォルダ配下
/// `backups/library-YYYYMMDD-HHMMSS.db` へ書き出し、直近5件だけ残して
/// ローテーションする（直近のバックアップが30分未満ならスキップしてそのパスを返す）。
/// 書き出し先のパスを返す。
export async function backupLibrary(dest?: string): Promise<string> {
  return invoke("backup_library", { dest });
}

/// バックアップファイル (`src`) を検証してから library.db を置き換える。
/// 戻り値 `true` はアプリの再起動が必要であることを示す。
export async function restoreLibrary(src: string): Promise<boolean> {
  return invoke("restore_library", { src });
}

/// 現在の library.db の整合性チェック結果を返す。`["ok"]` なら健全。
export async function checkLibraryIntegrity(): Promise<string[]> {
  return invoke("check_library_integrity");
}

/// 現在の library.db を VACUUM で最適化する。
export async function vacuumLibrary(): Promise<void> {
  return invoke("vacuum_library");
}

// === ライブラリのテキストスナップショット (#274) ===

/// スナップショット書き出し後の同期方法。"none" はフォルダへ書くだけ、
/// "git" は書き出し後に commit し、upstream があれば push する。
export type SnapshotSyncMode = "none" | "git";

export interface SnapshotResult {
  /// 自動実行で前回の試行 (失敗も含む) から30分未満だったため何もしなかった。
  skipped: boolean;
  filesWritten: number;
  filesDeleted: number;
  filesUnchanged: number;
  tracks: number;
  artists: number;
  playlists: number;
  /// コミットした場合の短縮ハッシュ。
  committed: string | null;
  pushed: boolean;
  /// GitHub リポジトリの公開範囲 (gh か GitHub API で判定できたときだけ。例 "PRIVATE")。
  visibility: string | null;
  /// push したが公開範囲を判定できなかった。
  visibilityUnknown: boolean;
}

/// ライブラリをチャンク分割 JSON として `root` へ書き出し、`sync` で同期する
/// (docs/library-snapshot/design.md)。`auto` のときは前回の試行 (失敗も含む) から30分未満ならスキップする。
export async function exportLibrarySnapshot(
  root: string,
  sync: SnapshotSyncMode,
  auto: boolean,
): Promise<SnapshotResult> {
  return invoke("export_library_snapshot", { root, sync, auto });
}

/// 指定トラックをライブラリから削除する。実際に消えた曲数を返す。
/// `deleteFiles` が true のときは実ファイルも削除するが、ゴミ箱へは送れないため
/// ライブラリルート配下のファイルに限られる (ルート外が混ざると何も消さずに失敗する)。
export async function deleteTracks(
  trackIds: number[],
  deleteFiles: boolean,
): Promise<number> {
  return invoke("delete_tracks", { trackIds, deleteFiles });
}

/// OS のファイルマネージャ (Finder / エクスプローラ) でファイルを表示する。
/** 削除の確認に出す内容。 */
export interface DeleteTracksPreview {
  /** ライブラリにある対象曲の数 (重複・存在しない ID を除く)。 */
  count: number;
  /** 先頭の数曲 (曲名の表示用)。 */
  sample: Track[];
  /** 実ファイルがあり、root の外にある曲の数 (root が無ければ 0)。 */
  outsideRoot: number;
}

/// 削除の確認用の集計。対象の曲を全部読み込まずに、件数・先頭の数曲・ルート外の数だけを取る。
export async function previewDeleteTracks(
  trackIds: number[],
  root: string | null,
): Promise<DeleteTracksPreview> {
  return invoke("preview_delete_tracks", { trackIds, root });
}

export async function revealInFileManager(path: string): Promise<void> {
  return invoke("reveal_in_file_manager", { path });
}
