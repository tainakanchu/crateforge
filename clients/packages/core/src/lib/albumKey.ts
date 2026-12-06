// アルバムの束ねキー (オフラインのアルバム一覧・アルバム詳細の絞り込み用)。
// デスクトップの src/lib/albumKey.ts と同じ内容 (どちらも tests/vectors/album-key.json で確かめる)。
// サーバの ALBUM_KEY_EXPR (src-tauri/src/db/tracks.rs) と同じ規則で、
// 共通テストベクタ tests/vectors/album-key.json で一致を確かめる (#281):
//   album 空 + アーティストあり → unka:<アーティスト名>           (アーティストごとの「不明なアルバム」)
//   album 空 + アーティストなし → unkd:<親フォルダ>               (フォルダごと。パスが無ければ unkd:)
//   compilation                 → cmp:<album>                     (アルバムアーティストが違っても album だけで束ねる)
//   それ以外                    → al:<albumArtist|artist>\u001f<album>
// SQLite に合わせ、trim は空白 (U+0020) だけ、小文字化は ASCII だけ。

export const UNKNOWN_ALBUM_OF_ARTIST_PREFIX = "unka:";
export const UNKNOWN_ALBUM_OF_DIR_PREFIX = "unkd:";

/** キーを作るのに使う曲の項目 (Track の部分集合)。 */
export interface AlbumKeySource {
  album?: string | null;
  artist?: string | null;
  albumArtist?: string | null;
  compilation?: boolean | null;
  locationPath?: string | null;
}

/** SQLite の trim() と同じ (前後の空白 U+0020 だけを除く)。 */
function sqlTrim(s: string): string {
  return s.replace(/^ +| +$/g, "");
}

/** SQLite の lower() と同じ (ASCII の A-Z だけを小文字にする)。 */
function asciiLower(s: string): string {
  return s.replace(/[A-Z]/g, (c) => c.toLowerCase());
}

/** 空白だけなら null (SQL の nullif(trim(x),''))。 */
function nonBlank(s: string | null | undefined): string | null {
  if (s == null) return null;
  const t = sqlTrim(s);
  return t ? t : null;
}

/** album が空 (null / 空白だけ) か。サーバの `album IS NULL OR trim(album) = ''`。 */
export function isNoAlbum(t: AlbumKeySource): boolean {
  return nonBlank(t.album) == null;
}

/**
 * アーティスト表示名 (サーバの ARTIST_NAME_EXPR)。コンピは "Various Artists"、
 * それ以外は albumArtist (空白だけは無効) → artist (同) → ""。
 */
export function albumArtistName(t: AlbumKeySource): string {
  if (t.compilation) return "Various Artists";
  return nonBlank(t.albumArtist) ?? nonBlank(t.artist) ?? "";
}

/**
 * 不明なアルバムをフォルダで分けるときのキー (unkd: の後ろ)。親フォルダの `\` を `/` に、
 * ASCII の大文字を小文字にそろえる。パスが無い・区切りが無ければ ""。
 */
export function albumDirKey(locationPath: string | null | undefined): string {
  if (!locationPath) return "";
  const p = asciiLower(locationPath.replace(/\\/g, "/"));
  const i = p.lastIndexOf("/");
  if (i < 0) return "";
  return i === 0 ? "/" : p.slice(0, i);
}

/** 表示用の親フォルダ (パスの表記のまま)。区切りが無ければ null。 */
export function parentDirOf(locationPath: string | null | undefined): string | null {
  if (!locationPath) return null;
  const i = Math.max(locationPath.lastIndexOf("/"), locationPath.lastIndexOf("\\"));
  if (i < 0) return null;
  return i === 0 ? locationPath.slice(0, 1) : locationPath.slice(0, i);
}

/** フォルダのパスの最後の名前 (`C:\\Music\\Rips` → `Rips`)。無ければ ""。 */
export function dirName(dir: string | null | undefined): string {
  if (!dir) return "";
  const parts = dir.split(/[\\/]/).filter(Boolean);
  return parts.length ? parts[parts.length - 1] : dir;
}

/** 曲のパスから親フォルダの名前だけ (見出しのサブタイトル用)。無ければ ""。 */
export function folderNameOf(locationPath: string | null | undefined): string {
  return dirName(parentDirOf(locationPath));
}

/** 曲のアルバム束ねキー (サーバの ALBUM_KEY_EXPR と同じ)。 */
export function albumKeyOf(t: AlbumKeySource): string {
  const album = nonBlank(t.album);
  if (album == null) {
    const artist = albumArtistName(t);
    return artist
      ? UNKNOWN_ALBUM_OF_ARTIST_PREFIX + asciiLower(artist)
      : UNKNOWN_ALBUM_OF_DIR_PREFIX + albumDirKey(t.locationPath);
  }
  if (t.compilation) return `cmp:${asciiLower(album)}`;
  // al: 分岐の artist は trim しない (nullif しない) のはサーバと同じ。最後に全体を trim する。
  const aa = nonBlank(t.albumArtist) ?? t.artist ?? "";
  return `al:${asciiLower(sqlTrim(aa))}\u001f${asciiLower(album)}`;
}

/** フォルダごとの不明なアルバム (unkd:) のキーか。 */
export function isUnknownDirAlbumKey(key: string): boolean {
  return key.startsWith(UNKNOWN_ALBUM_OF_DIR_PREFIX);
}

/** 不明なアルバム (unka: / unkd: / 旧版の unk:) のキーか。 */
export function isUnknownAlbumKey(key: string): boolean {
  return key.startsWith("unk");
}

/**
 * アルバム一覧の行のサブタイトル（/api/albums の行）。アルバムアーティスト、無ければ
 * フォルダごとの不明なアルバムのフォルダ名（#281）。どちらも無ければ ""。
 */
export function albumSubtitle(a: { albumArtist?: string | null; folderPath?: string | null }): string {
  return a.albumArtist || dirName(a.folderPath);
}
