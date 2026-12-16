export interface Playlist {
  id: number;
  playlistId: number;
  persistentId: string | null;
  parentPersistentId: string | null;
  name: string;
  isFolder: boolean;
  isSmart: boolean;
  isUserCreated: boolean;
  trackCount: number;
}

/** M3U / M3U8 の取り込みで取り込めなかった曲 (#290)。 */
export interface M3uFailedEntry {
  path: string;
  reason: string;
}

/** `import_m3u_playlist` の結果 (#290)。 */
export interface M3uImportReport {
  /** 作ったプレイリスト。入れる曲が 1 曲も無ければ null (作らない)。 */
  playlist: Playlist | null;
  /** ファイルの曲の行の数 (URL を除く)。 */
  entries: number;
  /** ライブラリにあった曲の数。 */
  matched: number;
  /** 新たにライブラリへ取り込んだ曲の数。 */
  imported: number;
  /** 見つからなかった曲のパス。 */
  missing: string[];
  /** 取り込めなかった曲 (対応していない形式・読めないファイル)。 */
  failed: M3uFailedEntry[];
  /** 取り込まなかった URL (http / https など)。 */
  skippedUrls: string[];
  /** 判定した文字コード (UTF-8 / Shift_JIS / windows-1252 …)。 */
  encoding: string;
}

/** `export_playlist_m3u` の結果 (#290)。 */
export interface M3uExportReport {
  outputPath: string;
  /** 書き出した曲の数。 */
  trackCount: number;
  /** ファイルの場所が記録されておらず書き出せなかった曲の数。 */
  skipped: number;
  /** 書き出したが、ファイルが見つからない (リンク切れの) 曲の数。 */
  missingFiles: number;
  /** 相対パスにできず絶対パスで書いた曲の数。 */
  absoluteFallbacks: number;
}
