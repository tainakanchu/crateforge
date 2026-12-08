// オフラインダウンロード管理ストア（zustand）。
// expo-file-system の新 API（File/Directory/Paths）で document/downloads/ 配下に音源を保存し、
// index.json にメタ（DownloadEntry）を永続化する。曲は track.trackId で扱う（CRITICAL id rule）。
//
// 設計メモ:
// - ファイル名は `${trackId}.${ext}`。ext は original は track のロケーションから推定、
//   それ以外（圧縮DL）はサーバが ADTS AAC を返すので aac。
// - fs 操作はすべて try/catch で握りつぶし、エラーは downloading マップ解除のみ行う（UI を壊さない）。
//   ただしダウンロード失敗は原因切り分けのため console.warn でログだけは残す。
// - 新規エントリ/プレイリストには接続中サーバーの serverId を記録する（Android Auto の
//   ネイティブカタログが libraryScope に使う。旧データは serverId 無し＝legacy 扱い）。
// - index.json / playlists.json を書き出した後は persist リスナーへ通知する。core は
//   ネイティブモジュールを import しないので、同期の配線はアプリ側が setDownloadsPersistListener で行う。
//
// 複数サーバー（#92）:
// - trackId / playlistId はサーバーごとの番号なので、メモリ上の entries / playlists は
//   アクティブサーバーの分だけを見せる（スコープ）。他サーバーの分はモジュール内に退避し、
//   永続化時に合算して書く（index.json / playlists.json の場所と形式は Android Auto ネイティブが
//   読むので変えない。全サーバー分が入る）。
// - 新規 DL は downloads/<serverId>/<trackId>.<ext> に保存する（別サーバーの同じ trackId と衝突させない）。
//   旧データは downloads/<trackId>.<ext> のまま。削除・再生は常に記録した localUri を使う。
// - serverId を持たない旧データ（#92 以前の記録。移行時刻より前に作られたもの）は、移行元サーバー
//   （useConnection.legacyServerId。無ければ最初に serverId が分かったサーバー）に採用して serverId を書き込む
//   （ネイティブの D11 / adoptedScope と同じ考え方）。serverId を返さない旧サーバー（合成 id で登録）からの
//   新規 DL はその合成 id で記録し、本物の serverId が分かったら付け替える（onServerIdRemap）。
// - アクティブが一度も決まっていない間（起動直後・単一サーバーのテスト等）は全件を見せる。
//   切断（アクティブ無し）では直前のサーバー（getDataOwnerId。再起動後も lastServerId から復元される）の
//   分を見せる。登録から消えたサーバーならスコープを変えない。
// - 一括 DL（downloadMany / アルバム / プレイリスト / pin 同期 / 再試行）は開始時のサーバーとスコープ世代を
//   覚え、曲ごとに確かめて変わったら止める（前のサーバーの trackId を新しいサーバーから取らない）。
// - サーバーを登録から削除したら、そのサーバーのダウンロードも消す（onServerRemoved）。他サーバーの分の
//   件数・容量は otherServers に出し、clearOtherServers で消せる（見えないまま容量を使い続けない）。

import { Directory, File, Paths } from "expo-file-system";
import { create } from "zustand";

import type { ApiClient } from "../lib/api/client";
import { describeApiError } from "../lib/api/errors";
import { filterAlbumTracks } from "../lib/album";
import type { DownloadedPlaylist, DownloadEntry, DownloadQuality, Track } from "../lib/types";
import { isSyntheticServerId } from "../lib/servers";
import {
  type ConnectionState,
  getDataOwnerId,
  getLegacyCutoff,
  onServerIdRemap,
  onServerRemoved,
  useConnection,
} from "./connection";
import { useSettings } from "./settings";

/** ダウンロード保存先ディレクトリ（document/downloads）。 */
function downloadsDir(): Directory {
  return new Directory(Paths.document, "downloads");
}

/** 保存先ディレクトリを保証する（無ければ作る）。 */
function ensureDir(): Directory {
  const dir = downloadsDir();
  try {
    if (!dir.exists) dir.create();
  } catch {
    // 既存/権限などは無視（後続の fs 操作側で再度ハンドリング）。
  }
  return dir;
}

/** サーバーごとの保存先（document/downloads/<serverId>）を保証して返す。 */
function ensureServerDir(serverId: string): Directory {
  const dir = new Directory(downloadsDir(), serverId);
  try {
    if (!dir.exists) dir.create();
  } catch {
    // 既存/権限などは無視（後続の fs 操作側で再度ハンドリング）。
  }
  return dir;
}

/** index.json の File。 */
function indexFile(): File {
  return new File(downloadsDir(), "index.json");
}

/** プレイリストコレクションの永続化先 File（playlists.json）。 */
function playlistsFile(): File {
  return new File(downloadsDir(), "playlists.json");
}

/** original 保存時の拡張子を track のロケーションから推定（不明なら m4a）。 */
function inferExt(track: Track): string {
  const path = track.locationPath ?? track.locationRaw ?? "";
  const m = /\.([a-z0-9]+)$/i.exec(path);
  return m ? m[1].toLowerCase() : "m4a";
}

/** quality に応じた保存拡張子。 */
function extFor(track: Track, quality: DownloadQuality): string {
  // 非 original（圧縮DL）はサーバが ADTS AAC を返す。.m4a だと端末で再生不可になるため .aac で保存する。
  return quality === "original" ? inferExt(track) : "aac";
}

/** アートワーク保存先サブディレクトリ（document/downloads/art）。 */
function artDir(): Directory {
  return new Directory(downloadsDir(), "art");
}

/** アートワーク保存用ディレクトリを保証する（無ければ作る）。 */
function ensureArtDir(): Directory {
  const dir = artDir();
  try {
    if (!dir.exists) dir.create();
  } catch {
    // 既存/権限などは無視。
  }
  return dir;
}

/**
 * アルバム単位でアートを重複排除するためのファイル名キー。
 * `albumArtist（またはartist）::album` を英数字とハイフン以外を `_` に置換した文字列。
 * 長すぎる場合に備え先頭128文字に切り詰める（衝突リスクは許容範囲）。
 */
function albumArtKey(track: Track): string {
  const artist = track.albumArtist ?? track.artist ?? "";
  const album = track.album ?? "";
  const raw = `${artist}::${album}`;
  // ファイル名安全化: 英数字・ハイフン・ドット以外を `_` に
  const safe = raw.replace(/[^a-zA-Z0-9\-\.]/g, "_");
  return safe.slice(0, 128);
}

/** ダウンロード失敗 1 件（UI のトースト/再試行用。永続化しない）。 */
export interface DownloadFailure {
  /** 曲単位の失敗なら trackId、アルバム一括取得そのものの失敗なら null。 */
  trackId: number | null;
  /** 表示用の名前（曲名 / アルバム名）。 */
  label: string;
  /** 日本語メッセージ（describeApiError 済み）。 */
  message: string;
  /** 失敗時刻（epoch ms）。トーストの重複表示防止に使う。 */
  at: number;
  /** 再試行用の曲（曲単位の失敗のみ）。 */
  track: Track | null;
}

/** 今見えていない（他サーバーの）ダウンロードの件数と容量。 */
export interface OtherServersUsage {
  count: number;
  bytes: number;
  /** 今見えていない保存済みプレイリストの数（曲が無くても消せるように数える）。 */
  playlists: number;
}

export interface DownloadsState {
  /** trackId → ダウンロード済みエントリ。 */
  entries: Record<number, DownloadEntry>;
  /** 今見えていない（他サーバー・削除済みサーバーの）ダウンロード。容量を見えなくしないため。 */
  otherServers: OtherServersUsage;
  /** 他サーバーの分（今見えていないダウンロードとプレイリスト）をファイルごと消す。 */
  clearOtherServers: () => Promise<void>;
  /** あるサーバーのダウンロードの合計 bytes（見えているか問わず。削除の確認表示用）。 */
  serverBytes: (serverId: string) => number;
  /** trackId → ダウンロード進行中フラグ。 */
  downloading: Record<number, boolean>;
  /** trackId → 直近のダウンロード失敗（成功・削除・clearFailures で消える）。 */
  failed: Record<number, DownloadFailure>;
  /** 直近の失敗（曲/アルバム問わず）。UI はこれの `at` の変化を見てトーストを出す。 */
  lastFailure: DownloadFailure | null;
  /** 失敗記録を消す（trackId 省略で全件 + lastFailure）。 */
  clearFailures: (trackId?: number) => void;
  /** failed に残っている曲をまとめて再試行する。 */
  retryFailed: () => Promise<void>;
  /** playlistId → オフライン保存したプレイリスト。 */
  playlists: Record<number, DownloadedPlaylist>;

  /** 起動時に index.json を読み込む（無ければ何もしない）。 */
  hydrate: () => Promise<void>;

  isDownloaded: (trackId: number) => boolean;
  getLocalUri: (trackId: number) => string | null;
  /** ローカル保存済みアルバムアートの file:// URI を返す。未取得なら null。 */
  getLocalArtworkUri: (trackId: number) => string | null;

  /**
   * 1 曲をダウンロードして保存・記録する。接続中の client を使い、音質は quality 省略時に
   * 設定の既定音質。既にダウンロード済みなら何もしない。
   */
  downloadTrack: (track: Track, quality?: DownloadQuality) => Promise<void>;
  /**
   * ダウンロード済みの曲を指定音質で取り直す（端末非対応の原本を AAC に置き換える救済導線）。
   * 新しいファイルの保存に成功してから旧ファイルを消すので、失敗しても既存の保存は残る。
   * 戻り値は置き換えに成功したか（未保存・未接続・取得失敗は false）。
   */
  redownloadTrack: (trackId: number, quality: DownloadQuality) => Promise<boolean>;
  /** 複数曲を順番にダウンロード（既にあるものはスキップ）。 */
  downloadMany: (tracks: Track[]) => Promise<void>;
  /**
   * アルバムの曲を一括ダウンロード。album 名は完全一致（部分一致で別アルバムを含めない）。
   * albumArtist を渡すと、album_artist が別の値の曲（同名の別アルバム）を除外する
   * （album_artist 未設定の曲は残す）。
   */
  downloadAlbum: (albumName: string, albumArtist?: string | null) => Promise<void>;
  /** プレイリストをコレクションとして記録しつつ、曲を一括ダウンロードする。 */
  downloadPlaylist: (
    playlistId: number,
    name: string,
    tracks: Track[],
    pinned?: boolean,
  ) => Promise<void>;
  /** 保存済みプレイリストを削除。pin は他の pin が参照しない曲ファイルも削除する。 */
  removeDownloadedPlaylist: (playlistId: number) => Promise<void>;
  /** 保存済みプレイリストを取得（無ければ null）。 */
  getDownloadedPlaylist: (playlistId: number) => DownloadedPlaylist | null;
  /** pin 済みか。 */
  isPlaylistPinned: (playlistId: number) => boolean;
  /** pin 済みプレイリストをサーバーの現在メンバーと差分同期する。 */
  syncPinnedPlaylists: (
    fetchMembers: (playlistId: number) => Promise<Track[]>,
  ) => Promise<void>;

  /** ファイルとエントリを削除する。 */
  removeDownload: (trackId: number) => Promise<void>;
  /** 全削除（ファイル＋エントリ）。 */
  clearAll: () => Promise<void>;

  totalBytes: () => number;
  /** 1 プレイリストが参照する実ファイルの合計 bytes（重複 trackId は一度だけ）。 */
  playlistBytes: (playlistId: number) => number;
  count: () => number;
}

// ---------------------------------------------------------------------------
// サーバースコープ
// ---------------------------------------------------------------------------

/**
 * 今見せているスコープ。
 * - all: アクティブ未確定（全件。trackId が重なったら先に読んだ方を見せ、残りは退避）。
 * - server: そのサーバーの分。合成 id（serverId を返さない旧サーバー）はその合成 id の記録に加え、
 *   serverId 無しの記録と、どの登録サーバーにも属さない serverId の記録を見せる（移行直後でまだ
 *   serverId が分からない間もそのサーバーのダウンロードをオフラインで聴けるように）。
 */
type DownloadScope =
  | { kind: "all" }
  | { kind: "server"; id: string; synthetic: boolean; registered: Set<string> };

let scope: DownloadScope = { kind: "all" };
/** スコープ外（他サーバー）のエントリ / プレイリスト。永続化時に合算する。 */
let hiddenEntries: DownloadEntry[] = [];
let hiddenPlaylists: DownloadedPlaylist[] = [];
/** スコープが変わるたびに増える世代（進行中の DL・同期の結果を古いスコープに混ぜない）。 */
let scopeGen = 0;
/**
 * サーバー id ごとの削除回数。DL の開始時と終了時で違えば、その間に登録から削除された
 * （削除後に同じ id がまた登録されていても）ので、終わった DL を記録せずファイルも消す。
 */
const removalEpochs = new Map<string, number>();

/** 書き込み中の DL の保存先（uri → 件数）。古い DL の後始末で、まだ書いている新しい DL のファイルを消さない。 */
const inflightDests = new Map<string, number>();

function removalEpoch(serverId: string | undefined): number {
  return serverId == null ? 0 : (removalEpochs.get(serverId) ?? 0);
}

function inScope(serverId: string | undefined, sc: DownloadScope): boolean {
  if (sc.kind === "all") return true;
  if (serverId === sc.id) return true;
  if (!sc.synthetic) return false;
  return serverId == null || !sc.registered.has(serverId);
}

/** 退避分（他サーバー）の件数・容量。 */
function hiddenUsage(): OtherServersUsage {
  return {
    count: hiddenEntries.length,
    bytes: hiddenEntries.reduce((sum, e) => sum + (e.bytes || 0), 0),
    playlists: hiddenPlaylists.length,
  };
}

/** 一括 DL の開始時に覚えるサーバーとスコープ世代。 */
interface BatchGuard {
  serverId: string | undefined;
  gen: number;
}

function batchGuard(): BatchGuard {
  return { serverId: currentServerId(), gen: scopeGen };
}

/** 一括 DL を続けてよいか（開始時からサーバーもスコープも変わっていない）。 */
function batchAlive(g: BatchGuard): boolean {
  return g.gen === scopeGen && g.serverId === currentServerId();
}

/** 全件を見せる分と退避する分に分ける（同じ番号が重なったら先勝ち）。 */
function partition<T extends { serverId?: string }>(
  all: T[],
  keyOf: (x: T) => number,
  sc: DownloadScope,
): { visible: Record<number, T>; hidden: T[] } {
  const visible: Record<number, T> = {};
  const hidden: T[] = [];
  for (const x of all) {
    const k = keyOf(x);
    if (inScope(x.serverId, sc) && visible[k] == null) visible[k] = x;
    else hidden.push(x);
  }
  return { visible, hidden };
}

/**
 * 接続ストアの状態から見せるべきスコープを決める。アクティブ無し（切断中）は直前のサーバー
 * （データの持ち主。再起動後も lastServerId から復元される）。それも登録に無ければ null＝変えない。
 */
function scopeFromConnection(s: Pick<ConnectionState, "activeServerId" | "servers">): DownloadScope | null {
  let id = s.activeServerId;
  if (!id) {
    const owner = getDataOwnerId();
    id = owner && s.servers[owner] ? owner : null;
  }
  if (!id) return null;
  // 合成 id のスコープで隠す「登録済みの別サーバー」（合成 id の別の旧サーバーも含む）。
  const registered = new Set(Object.keys(s.servers));
  return { kind: "server", id, synthetic: isSyntheticServerId(id), registered };
}

function sameScope(a: DownloadScope, b: DownloadScope): boolean {
  if (a.kind !== b.kind) return false;
  if (a.kind === "all" || b.kind === "all") return true;
  if (a.id !== b.id) return false;
  if (!a.synthetic) return true;
  return a.registered.size === b.registered.size && [...a.registered].every((k) => b.registered.has(k));
}

/** テスト用: スコープと退避分を初期化する（全件表示に戻す）。 */
export function resetDownloadsScope(): void {
  scope = { kind: "all" };
  hiddenEntries = [];
  hiddenPlaylists = [];
  scopeGen++;
}

/** index.json / playlists.json の書き出し成功後に呼ぶリスナー（アプリ側が登録）。 */
let persistListener: (() => void) | null = null;

/**
 * index.json / playlists.json を書き出した直後に呼ばれるリスナーを登録する（null で解除）。
 * Android ではネイティブカタログへの変更通知（notifyDownloadsChanged）を配線するのに使う。
 */
export function setDownloadsPersistListener(fn: (() => void) | null): void {
  persistListener = fn;
}

/** persist リスナーへ通知する。リスナーの例外で永続化側を壊さない。 */
function notifyPersisted(): void {
  try {
    persistListener?.();
  } catch (e) {
    console.warn("[downloads] persist listener failed:", e);
  }
}

/** entries を index.json に書き出す（失敗は無視）。 */
function persist(entries: Record<number, DownloadEntry>): void {
  try {
    ensureDir();
    const f = indexFile();
    if (!f.exists) f.create();
    f.write(JSON.stringify([...Object.values(entries), ...hiddenEntries]));
  } catch {
    // 永続化失敗はメモリ上の状態で継続。
    return;
  }
  notifyPersisted();
}

/** playlists を playlists.json に書き出す（失敗は無視）。 */
function persistPlaylists(playlists: Record<number, DownloadedPlaylist>): void {
  try {
    ensureDir();
    const f = playlistsFile();
    if (!f.exists) f.create();
    f.write(JSON.stringify([...Object.values(playlists), ...hiddenPlaylists]));
  } catch {
    // 永続化失敗はメモリ上の状態で継続。
    return;
  }
  notifyPersisted();
}

/**
 * 新規ダウンロードを記録するサーバー id。health の serverId、無ければ登録 id（serverId を返さない
 * 旧サーバーの合成 id）。どちらも無ければ undefined（JSON にキーを出さない）。
 */
function currentServerId(): string | undefined {
  const s = useConnection.getState();
  return s.serverId ?? s.activeServerId ?? undefined;
}

/**
 * 音源とアルバムアートを取得し、記録用のエントリを作る（state/永続化には触れない）。
 * downloadTrack と redownloadTrack の共通部分。失敗は例外。
 * 保存先は「書き込み中」として数えたまま返す。呼び出し側は記録または破棄と同じ同期処理の中で
 * release() する（アート取得〜記録の間に、古い DL の後始末が同じパスのファイルを消さないように）。
 */
async function fetchTrackFiles(
  client: ApiClient,
  track: Track,
  quality: DownloadQuality,
  serverId: string | undefined,
): Promise<{ entry: DownloadEntry; release: () => void }> {
  ensureDir();
  const url = client.downloadUrl(track.trackId, quality);
  const ext = extFor(track, quality);
  // serverId が分かるサーバーはサブディレクトリへ（別サーバーの同じ trackId と衝突させない）。
  const dest = new File(serverId ? ensureServerDir(serverId) : downloadsDir(), `${track.trackId}.${ext}`);
  const release = holdDest(dest.uri);
  let f: File;
  try {
    f = await File.downloadFileAsync(url, dest, { idempotent: true });
  } catch (e) {
    release();
    throw e;
  }

  // アルバムアートをサムネとして保存（失敗しても音源DLは成功扱い）。
  let artworkUri: string | null = null;
  try {
    ensureArtDir();
    const key = albumArtKey(track);
    const artFile = new File(artDir(), `${key}.webp`);
    if (artFile.exists) {
      // 同アルバムの既存ファイルを再利用（DLしない）。
      artworkUri = artFile.uri;
    } else {
      const baseArtUrl = client.artworkUrl(track.trackId);
      const artUrl =
        baseArtUrl + (baseArtUrl.includes("?") ? "&" : "?") + "size=256&format=webp";
      const artF = await File.downloadFileAsync(artUrl, artFile, { idempotent: true });
      artworkUri = artF.uri;
    }
  } catch {
    // アート取得失敗は artworkUri を null のまま続行。
  }

  const entry: DownloadEntry = {
    trackId: track.trackId,
    track,
    localUri: f.uri,
    quality,
    bytes: f.size ?? 0,
    createdAt: Date.now(),
    artworkUri,
  };
  if (serverId) entry.serverId = serverId;
  return { entry, release };
}

/** 保存先を「書き込み中」として数える。戻り値で外す（何度呼んでも 1 回だけ外す）。 */
function holdDest(uri: string): () => void {
  inflightDests.set(uri, (inflightDests.get(uri) ?? 0) + 1);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const n = (inflightDests.get(uri) ?? 1) - 1;
    if (n > 0) inflightDests.set(uri, n);
    else inflightDests.delete(uri);
  };
}

/**
 * ダウンロード済み全プレイリスト（pin/非pin問わず）が参照する trackId の集合を作る。
 * 一括DL（非pin）と pin が同じ曲を共有していても孤立曲として誤削除しないよう、
 * 参照カウントは pinned に絞らず全プレイリストを対象にする。
 */
function referencedTrackIds(playlists: Record<number, DownloadedPlaylist>): Set<number> {
  return new Set(Object.values(playlists).flatMap((p) => p.trackIds));
}

/**
 * 曲を順にダウンロードする（既にあるものはスキップ）。開始時のサーバー・スコープから変わったら止める
 * （切替後に前のサーバーの trackId を新しいサーバーから取らない）。
 */
async function downloadBatch(tracks: Track[], g: BatchGuard): Promise<void> {
  for (const t of tracks) {
    if (!batchAlive(g)) return;
    if (useDownloads.getState().isDownloaded(t.trackId)) continue;
    await useDownloads.getState().downloadTrack(t);
  }
}

/** syncPinnedPlaylists の再入防止用 in-flight Promise（モジュールスコープ、zustand state ではない）。 */
let syncInFlight: Promise<void> | null = null;
/** syncInFlight を始めたときのスコープ世代（スコープが変わったら新しく同期し直す）。 */
let syncInFlightGen = -1;

/** 失敗を記録する set 用のパッチを作る。 */
function failurePatch(
  s: Pick<DownloadsState, "failed">,
  f: DownloadFailure,
): Pick<DownloadsState, "failed" | "lastFailure"> {
  return {
    failed: f.trackId != null ? { ...s.failed, [f.trackId]: f } : s.failed,
    lastFailure: f,
  };
}

export const useDownloads = create<DownloadsState>((set, get) => ({
  entries: {},
  otherServers: { count: 0, bytes: 0, playlists: 0 },
  downloading: {},
  failed: {},
  lastFailure: null,
  playlists: {},

  clearFailures: (trackId) => {
    if (trackId == null) {
      set({ failed: {}, lastFailure: null });
      return;
    }
    set((s) => {
      if (!s.failed[trackId]) return s;
      const failed = { ...s.failed };
      delete failed[trackId];
      return { failed };
    });
  },

  retryFailed: async () => {
    const g = batchGuard();
    const tracks = Object.values(get().failed)
      .map((f) => f.track)
      .filter((t): t is Track => t != null);
    await downloadBatch(tracks, g);
  },

  hydrate: async () => {
    try {
      const f = indexFile();
      if (f.exists) {
        const text = await f.text();
        if (text) {
          const parsed = JSON.parse(text) as DownloadEntry[];
          if (Array.isArray(parsed)) {
            const all = parsed.filter((e) => e && typeof e.trackId === "number");
            // 全サーバー分が入っている。今のスコープの分だけ見せ、残りは退避する。
            const { visible, hidden } = partition(all, (e) => e.trackId, scope);
            hiddenEntries = hidden;
            set({ entries: visible, otherServers: hiddenUsage() });
          }
        }
      }
    } catch {
      // index.json 不在・破損は空のまま起動。
    }
    // プレイリストコレクションも復元（別ファイル、無ければ空）。
    try {
      const pf = playlistsFile();
      if (pf.exists) {
        const ptext = await pf.text();
        const pparsed = ptext ? (JSON.parse(ptext) as DownloadedPlaylist[]) : [];
        if (Array.isArray(pparsed)) {
          const all = pparsed.filter((p) => p && typeof p.playlistId === "number");
          const { visible, hidden } = partition(all, (p) => p.playlistId, scope);
          hiddenPlaylists = hidden;
          set({ playlists: visible });
        }
      }
    } catch {
      // playlists.json 不在・破損は空のまま。
    }
    // 接続ストアが先に復元済みならスコープ・旧データの採用を合わせる。
    applyConnectionScope(useConnection.getState());
  },

  isDownloaded: (trackId) => get().entries[trackId] != null,
  getLocalUri: (trackId) => get().entries[trackId]?.localUri ?? null,
  getLocalArtworkUri: (trackId) => get().entries[trackId]?.artworkUri ?? null,

  downloadTrack: async (track, qualityOverride) => {
    if (get().isDownloaded(track.trackId)) return;
    const label = track.name ?? `#${track.trackId}`;
    const client = useConnection.getState().client;
    if (!client) {
      set((s) =>
        failurePatch(s, {
          trackId: track.trackId,
          label,
          message: "デスクトップに接続していないためダウンロードできません",
          at: Date.now(),
          track,
        }),
      );
      return;
    }
    const quality = qualityOverride ?? useSettings.getState().downloadQuality;

    // 開始時のサーバーで記録する（DL 中にサーバーが切り替わっても別サーバーの番号として混ぜない）。
    const serverId = currentServerId();
    const gen = scopeGen;
    const epoch = removalEpoch(serverId);
    set((s) => {
      const failed = { ...s.failed };
      delete failed[track.trackId];
      return { downloading: { ...s.downloading, [track.trackId]: true }, failed };
    });
    try {
      const { entry, release } = await fetchTrackFiles(client, track, quality, serverId);
      set((s) => {
        // 記録・破棄と同じ同期処理の中で外す（この間に他の DL の後始末が割り込まない）。
        release();
        const downloading = { ...s.downloading };
        delete downloading[track.trackId];
        if (discardIfServerRemoved(entry, epoch, s.entries)) return { downloading };
        if (gen !== scopeGen && !inScope(entry.serverId, scope)) {
          // 切替後に終わった別サーバーの DL は退避側へ（記録は残す）。
          hiddenEntries = [...hiddenEntries.filter((e) => !sameTrack(e, entry)), entry];
          persist(s.entries);
          return { downloading, otherServers: hiddenUsage() };
        }
        const entries = { ...s.entries, [track.trackId]: entry };
        persist(entries);
        return { entries, downloading };
      });
    } catch (e) {
      // 完全沈黙だとDL失敗が分からないので最低限ログだけ残す（UI は壊さない）。
      console.warn("[downloads] downloadTrack failed:", track.trackId, e);
      // UI（トースト・行の失敗表示）が拾えるよう失敗を保持する。
      set((s) => {
        const downloading = { ...s.downloading };
        delete downloading[track.trackId];
        return {
          downloading,
          ...failurePatch(s, {
            trackId: track.trackId,
            label,
            // 理由のみ（UI 側が「「曲名」をダウンロードできませんでした: 」を前置するので二重にしない）。
            message: describeApiError(e),
            at: Date.now(),
            track,
          }),
        };
      });
      // 接続断が原因なら接続状態にも反映させる（health で確認してから遷移）。
      useConnection.getState().reportError(e);
    }
  },

  redownloadTrack: async (trackId, quality) => {
    const old = get().entries[trackId];
    if (!old || get().downloading[trackId]) return false;
    const client = useConnection.getState().client;
    if (!client) return false;

    set((s) => ({ downloading: { ...s.downloading, [trackId]: true } }));
    const gen = scopeGen;
    try {
      // 取り直しは元の記録と同じサーバーから行う（serverId が無い旧データは接続中のサーバーで記録する）。
      const serverId = old.serverId ?? currentServerId();
      const epoch = removalEpoch(serverId);
      if (old.serverId && old.serverId !== currentServerId()) throw new Error("server changed");
      const { entry, release } = await fetchTrackFiles(client, old.track, quality, serverId);
      // 以降の破棄・記録は await を挟まない同期処理なので、ここで外しても割り込まれない。
      release();
      if (discardIfServerRemoved(entry, epoch, get().entries)) throw new Error("server removed");
      if (gen !== scopeGen) {
        // 切替後も旧記録は退避側に残る。別のパスに書いた新ファイルはどこからも参照されないので消す
        // （同じパスなら旧記録が指しているので残す）。
        if (entry.localUri !== old.localUri) deleteUnreferenced(entry, get().entries);
        throw new Error("server changed");
      }
      // 新ファイルの保存に成功してから旧ファイルを消す（同じパスなら上書き済みなので残す）。
      if (old.localUri !== entry.localUri) {
        try {
          const f = new File(old.localUri);
          if (f.exists) f.delete();
        } catch {
          // 旧ファイルが既に無くても置き換えは成功扱い。
        }
      }
      set((s) => {
        const entries = { ...s.entries, [trackId]: entry };
        persist(entries);
        const downloading = { ...s.downloading };
        delete downloading[trackId];
        return { entries, downloading };
      });
      return true;
    } catch (e) {
      console.warn("[downloads] redownloadTrack failed:", trackId, e);
      set((s) => {
        const downloading = { ...s.downloading };
        delete downloading[trackId];
        return { downloading };
      });
      return false;
    }
  },

  downloadMany: (tracks) => downloadBatch(tracks, batchGuard()),

  downloadAlbum: async (albumName, albumArtist) => {
    const g = batchGuard();
    const client = useConnection.getState().client;
    const fail = (message: string) =>
      set((s) =>
        failurePatch(s, { trackId: null, label: albumName, message, at: Date.now(), track: null }),
      );
    if (!client) {
      fail("デスクトップに接続していないためダウンロードできません");
      return;
    }
    let tracks: Track[];
    try {
      // albumExact は新しいホストのみ有効。古いホストは部分一致で返すので必ずクライアントでも絞る。
      tracks = filterAlbumTracks(
        await client.listTracks({ album: albumName, albumExact: true }),
        albumName,
        albumArtist,
      );
    } catch (e) {
      fail(describeApiError(e, { action: "アルバムの取得" }));
      return;
    }
    await downloadBatch(tracks, g);
  },

  downloadPlaylist: async (playlistId, name, tracks, pinned = false) => {
    const g = batchGuard();
    // 先にコレクションを記録（DL途中でも一覧に出るように）。
    set((s) => {
      const current = s.playlists[playlistId];
      const record: DownloadedPlaylist = {
        playlistId,
        name,
        trackIds: tracks.map((t) => t.trackId),
        createdAt: current?.createdAt ?? Date.now(),
        // 通常の一括DLで既存 pin を解除しない。解除は明示的な remove だけで行う。
        pinned: pinned || current?.pinned === true,
      };
      // serverId は接続中のものを優先し、不明なら既存の記録を引き継ぐ。
      const serverId = currentServerId() ?? current?.serverId;
      if (serverId) record.serverId = serverId;
      const playlists = { ...s.playlists, [playlistId]: record };
      persistPlaylists(playlists);
      return { playlists };
    });
    await downloadBatch(tracks, g);
  },

  removeDownloadedPlaylist: async (playlistId) => {
    const removed = get().playlists[playlistId];
    if (!removed) return;

    const playlists = { ...get().playlists };
    delete playlists[playlistId];
    persistPlaylists(playlists);
    set({ playlists });

    // one-shot の保存解除は従来どおり曲を残す。pin 解除時だけ、他のプレイリストが
    // 参照しない曲を消す（削除対象自身は既に playlists から除かれている）。
    if (removed.pinned !== true) return;
    const referenced = referencedTrackIds(playlists);
    for (const trackId of new Set(removed.trackIds)) {
      if (!referenced.has(trackId)) await get().removeDownload(trackId);
    }
  },

  getDownloadedPlaylist: (playlistId) => get().playlists[playlistId] ?? null,
  isPlaylistPinned: (playlistId) => get().playlists[playlistId]?.pinned === true,

  syncPinnedPlaylists: (fetchMembers) => {
    // 再入防止: 接続復帰が短時間に複数回起きても実行は 1 本化する（coalesce）。
    // 2 本目以降は新規に走らせず、進行中の Promise をそのまま返す。進行中の run が
    // 完了した時点で get().playlists は最新化されているため、後から来た呼び出し側も
    // その Promise を await すれば整合した状態を得られる。
    // サーバーが切り替わった後の呼び出しは、前のサーバーの同期に相乗りさせない。
    if (syncInFlight && syncInFlightGen === scopeGen) return syncInFlight;

    const gen = scopeGen;
    const g = batchGuard();
    const run = async () => {
      const pinned = Object.values(get().playlists).filter((p) => p.pinned === true);
      if (pinned.length === 0) return;

      // 先に全 pin の現在メンバーを取得し、A から削除・B に追加された共有曲を不要に消さない。
      const fetched = await Promise.all(
        pinned.map(async (playlist) => {
          try {
            return { playlist, tracks: await fetchMembers(playlist.playlistId) };
          } catch (e) {
            // 1 件の取得失敗で他の pin の同期まで止めない。失敗した pin は旧メンバーを保持する。
            console.warn("[downloads] syncPinnedPlaylists failed:", playlist.playlistId, e);
            return null;
          }
        }),
      );

      // 取得中にサーバーが切り替わったら、前のサーバーのメンバーを今のプレイリストに混ぜない。
      if (gen !== scopeGen) return;
      const removedCandidates = new Set<number>();
      const nextPlaylists = { ...get().playlists };
      const successful: Track[][] = [];
      for (const result of fetched) {
        if (!result) continue;
        const current = nextPlaylists[result.playlist.playlistId];
        // 取得中にユーザーが pin 解除した場合は復活させない。
        if (current?.pinned !== true) continue;
        const nextIds = result.tracks.map((track) => track.trackId);
        const nextIdSet = new Set(nextIds);
        for (const oldId of current.trackIds) {
          if (!nextIdSet.has(oldId)) removedCandidates.add(oldId);
        }
        nextPlaylists[current.playlistId] = { ...current, trackIds: nextIds };
        successful.push(result.tracks);
      }
      persistPlaylists(nextPlaylists);
      set({ playlists: nextPlaylists });

      // 新規メンバーだけ downloadTrack 内の既存判定を抜けて、記憶済みの設定音質で保存される。
      for (const tracks of successful) {
        if (!batchAlive(g)) return;
        await downloadBatch(tracks, g);
      }
      if (!batchAlive(g)) return;

      const referenced = referencedTrackIds(get().playlists);
      for (const trackId of removedCandidates) {
        if (!referenced.has(trackId)) await get().removeDownload(trackId);
      }
    };

    const p = run().finally(() => {
      if (syncInFlight === p) syncInFlight = null;
    });
    syncInFlight = p;
    syncInFlightGen = gen;
    return p;
  },

  removeDownload: async (trackId) => {
    const entry = get().entries[trackId];
    if (!entry) return;
    try {
      const f = new File(entry.localUri);
      if (f.exists) f.delete();
    } catch {
      // ファイルが既に無くてもエントリは消す。
    }
    set((s) => {
      const entries = { ...s.entries };
      delete entries[trackId];
      persist(entries);
      return { entries };
    });
  },

  clearAll: async () => {
    // 端末内の全削除（他サーバーの分も含む。アートは全サーバー共有のディレクトリごと消すため）。
    const all = [...Object.values(get().entries), ...hiddenEntries];
    hiddenEntries = [];
    hiddenPlaylists = [];
    deleteFiles(all);
    // art ディレクトリごと削除（アルバム共有のためまとめて消す）。
    try {
      const dir = artDir();
      if (dir.exists) dir.delete();
    } catch {
      // 削除失敗は無視。
    }
    const empty: Record<number, DownloadEntry> = {};
    persist(empty);
    persistPlaylists({});
    set({ entries: empty, playlists: {}, failed: {}, lastFailure: null, otherServers: hiddenUsage() });
  },

  clearOtherServers: async () => {
    const removed = hiddenEntries;
    if (removed.length === 0 && hiddenPlaylists.length === 0) return;
    hiddenEntries = [];
    hiddenPlaylists = [];
    deleteFiles(removed);
    // アートはアルバム単位で全サーバー共有なので残す。
    persist(get().entries);
    persistPlaylists(get().playlists);
    set({ otherServers: hiddenUsage() });
  },

  serverBytes: (serverId) => {
    const legacyOwner = useConnection.getState().legacyServerId === serverId;
    return [...Object.values(get().entries), ...hiddenEntries]
      .filter((e) => ownedBy(e, serverId, legacyOwner))
      .reduce((sum, e) => sum + (e.bytes || 0), 0);
  },

  totalBytes: () =>
    Object.values(get().entries).reduce((sum, e) => sum + (e.bytes || 0), 0),
  playlistBytes: (playlistId) => {
    const playlist = get().playlists[playlistId];
    if (!playlist) return 0;
    return [...new Set(playlist.trackIds)].reduce(
      (sum, trackId) => sum + (get().entries[trackId]?.bytes || 0),
      0,
    );
  },
  count: () => Object.keys(get().entries).length,
}));

/**
 * 取得し終えた記録のサーバーが、DL 中（開始時の削除回数 epoch から後）に登録から削除されていたら
 * 新しいファイルを消して true（呼び出し側は記録しない）。downloadTrack / redownloadTrack 共通。
 */
function discardIfServerRemoved(
  entry: DownloadEntry,
  epoch: number,
  entries: Record<number, DownloadEntry>,
): boolean {
  if (entry.serverId == null || removalEpoch(entry.serverId) === epoch) return false;
  deleteUnreferenced(entry, entries);
  return true;
}

/**
 * 記録しない DL のファイルを消す。ただし同じパスを今の記録（見えている分・退避分）や書き込み中の DL が
 * 指していれば消さない（削除→再登録後に同じ曲を DL し直した新しい記録のファイルを、古い DL が消さない）。
 */
function deleteUnreferenced(entry: DownloadEntry, entries: Record<number, DownloadEntry>): void {
  const uri = entry.localUri;
  if ((inflightDests.get(uri) ?? 0) > 0) return;
  if (Object.values(entries).some((e) => e.localUri === uri)) return;
  if (hiddenEntries.some((e) => e.localUri === uri)) return;
  deleteFiles([entry]);
}

/** 音源ファイルを消す（個別の失敗は無視）。 */
function deleteFiles(entries: readonly DownloadEntry[]): void {
  for (const e of entries) {
    try {
      const f = new File(e.localUri);
      if (f.exists) f.delete();
    } catch {
      // 個別失敗は無視して続行。
    }
  }
}

/**
 * そのサーバーの記録か。serverId 無しの記録は、移行元サーバーなら #92 以前の旧データ
 * （移行時刻より前のもの。採用と同じ判定）だけを持ち主とみなす。
 */
function ownedBy(
  x: { serverId?: string; createdAt: number },
  serverId: string,
  legacyOwner: boolean,
): boolean {
  return x.serverId === serverId || (legacyOwner && isLegacyRecord(x, getLegacyCutoff()));
}

/** 同じ記録か（同じサーバーの同じ trackId）。 */
function sameTrack(a: DownloadEntry, b: DownloadEntry): boolean {
  return a.trackId === b.trackId && a.serverId === b.serverId;
}

/**
 * serverId を持たない記録のうち、#92 以前の旧データか（移行時刻より前に作られたもの）。
 * 移行時刻が分からない（記録前の登録情報）ときは従来どおり全部を旧データとみなす。
 */
function isLegacyRecord(x: { serverId?: string; createdAt: number }, cutoff: number | null): boolean {
  return x.serverId == null && (cutoff == null || x.createdAt < cutoff);
}

/**
 * serverId を持たない旧データを採用させてよいサーバーか。
 * 移行元（legacyServerId）が分かっていればそこだけ、無ければ最初に serverId が分かったサーバー。
 */
function legacyAdopter(s: Pick<ConnectionState, "activeServerId" | "legacyServerId">): string | null {
  const id = s.activeServerId;
  if (!id || isSyntheticServerId(id)) return null;
  if (s.legacyServerId != null && s.legacyServerId !== id) return null;
  return id;
}

/**
 * 接続ストアのアクティブサーバーに合わせてスコープを切り替え、旧データを採用する。
 * hydrate の最後と、接続ストアの変化（アクティブの切替・合成 id の付け替え）で呼ぶ。
 */
function applyConnectionScope(s: Pick<ConnectionState, "activeServerId" | "servers" | "legacyServerId">): void {
  const st = useDownloads.getState();
  let entries = [...Object.values(st.entries), ...hiddenEntries];
  let playlists = [...Object.values(st.playlists), ...hiddenPlaylists];

  // 旧データ（serverId 無し）の採用。書き込んだ serverId は永続化され、以後は普通のスコープ判定になる。
  const adopter = legacyAdopter(s);
  let adopted = false;
  if (adopter) {
    const cutoff = getLegacyCutoff();
    if (entries.some((e) => isLegacyRecord(e, cutoff))) {
      entries = entries.map((e) => (isLegacyRecord(e, cutoff) ? { ...e, serverId: adopter } : e));
      adopted = true;
    }
    if (playlists.some((p) => isLegacyRecord(p, cutoff))) {
      playlists = playlists.map((p) => (isLegacyRecord(p, cutoff) ? { ...p, serverId: adopter } : p));
      adopted = true;
    }
  }

  const next = scopeFromConnection(s);
  const changed = next != null && !sameScope(scope, next);
  if (!changed && !adopted) return;
  if (changed) {
    scope = next;
    scopeGen++;
  }
  repartition(entries, playlists, adopted, changed);
}

/**
 * 全記録を今のスコープで見せる分と退避分に分け直す。save なら永続化する。
 * resetProgress なら失敗記録・進行中表示も消す（trackId で持つので、別サーバーの番号を残さない）。
 */
function repartition(
  entries: DownloadEntry[],
  playlists: DownloadedPlaylist[],
  save: boolean,
  resetProgress: boolean,
): void {
  const e = partition(entries, (x) => x.trackId, scope);
  const p = partition(playlists, (x) => x.playlistId, scope);
  hiddenEntries = e.hidden;
  hiddenPlaylists = p.hidden;
  useDownloads.setState({
    entries: e.visible,
    playlists: p.visible,
    otherServers: hiddenUsage(),
    ...(resetProgress ? { failed: {}, lastFailure: null, downloading: {} } : {}),
  });
  if (save) {
    persist(e.visible);
    persistPlaylists(p.visible);
  }
}

/** 全記録（見えている分と退避分）。 */
function allRecords(): { entries: DownloadEntry[]; playlists: DownloadedPlaylist[] } {
  const st = useDownloads.getState();
  return {
    entries: [...Object.values(st.entries), ...hiddenEntries],
    playlists: [...Object.values(st.playlists), ...hiddenPlaylists],
  };
}

// 合成 id → 本物の serverId の付け替え（同じサーバー）。合成 id で記録したダウンロードを追従させる。
onServerIdRemap((from, to) => {
  const { entries, playlists } = allRecords();
  if (!entries.some((e) => e.serverId === from) && !playlists.some((p) => p.serverId === from)) return;
  repartition(
    entries.map((e) => (e.serverId === from ? { ...e, serverId: to } : e)),
    playlists.map((p) => (p.serverId === from ? { ...p, serverId: to } : p)),
    true,
    false,
  );
});

// サーバーを登録から削除したら、そのサーバーのダウンロードも消す（見えないまま容量を使い続けない）。
onServerRemoved((id, legacyOwner) => {
  // 進行中の DL・同期を止め、終わったものも記録させない。
  removalEpochs.set(id, removalEpoch(id) + 1);
  // 見せているサーバーなら、そのサーバーの一括 DL・同期も止める（他サーバーの削除では止めない）。
  if (scope.kind === "server" && scope.id === id) scopeGen++;
  const { entries, playlists } = allRecords();
  const removed = entries.filter((e) => ownedBy(e, id, legacyOwner));
  const removedPlaylists = playlists.filter((p) => ownedBy(p, id, legacyOwner));
  if (removed.length === 0 && removedPlaylists.length === 0) return;
  deleteFiles(removed);
  repartition(
    entries.filter((e) => !ownedBy(e, id, legacyOwner)),
    playlists.filter((p) => !ownedBy(p, id, legacyOwner)),
    true,
    false,
  );
});

// アクティブサーバーの切替（と合成 id → serverId の付け替え）に追従する。
useConnection.subscribe((s, prev) => {
  if (
    s.activeServerId === prev.activeServerId &&
    s.servers === prev.servers &&
    s.legacyServerId === prev.legacyServerId
  ) {
    return;
  }
  applyConnectionScope(s);
});
