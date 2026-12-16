// Crateforge LAN API の DTO 群。
// 出典: src-tauri/src/models.rs と src-tauri/src/api/handlers.rs（serde は全て rename_all="camelCase"）。
// ここを唯一の真実として全スライスが import する。フィールド名・null 許容は Rust 側と厳密に一致させること。

/** 1 曲。`Option<T>` は `T | null` に対応。`bool` は非 Option。 */
export interface Track {
  /**
   * @deprecated `trackId` の別名（値は常に trackId と同じ）。曲の指定・比較・key には `trackId` を使う。
   * 以前のサーバーは内部の行 id を返しており、API に渡すと別の曲を書き換える事故があった。
   */
  id: number;
  /** 曲 ID。API のパス・ボディで曲を指定するのは常にこれ。 */
  trackId: number;
  persistentId: string | null;
  name: string | null;
  artist: string | null;
  albumArtist: string | null;
  composer: string | null;
  album: string | null;
  genre: string | null;
  year: number | null;
  /** 0-100 スケール（star4 = 80）。 */
  rating: number | null;
  playCount: number | null;
  skipCount: number | null;
  totalTimeMs: number | null;
  dateAdded: string | null;
  dateModified: string | null;
  bpm: number | null;
  comments: string | null;
  locationRaw: string | null;
  locationPath: string | null;
  trackType: string | null;
  disabled: boolean;
  compilation: boolean;
  discNumber: number | null;
  discCount: number | null;
  trackNumber: number | null;
  trackCount: number | null;
  fileExists: boolean;
  /** アプリ内で最後に再生した時刻（ISO8601 UTC）。未再生なら null。 */
  lastPlayed: string | null;
  // 技術メタデータ (#171)。旧デスクトップ版のサーバーからは欠けるので optional。
  bitrateKbps?: number | null;
  sampleRateHz?: number | null;
  bitDepth?: number | null;
  channels?: number | null;
  fileSizeBytes?: number | null;
  codec?: string | null;
  /** グルーピング（iTunes の Grouping）。旧デスクトップ版のサーバーからは欠けるので optional。 */
  grouping?: string | null;
}

/** プレイリスト（フォルダ含む）。 */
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

/** スマートプレイリストの比較演算。 */
export type SmartOp =
  | "is"
  | "isNot"
  | "contains"
  | "notContains"
  | "startsWith"
  | "endsWith"
  | "gt"
  | "lt"
  | "gte"
  | "lte"
  | "exists"
  | "notExists"
  /** 日付が過去 N 日 / 週 / か月以内。value は "30d" / "2w" / "3m"。 */
  | "inLast"
  /** inLast の否定 (日付が無い曲も一致)。 */
  | "notInLast"
  /** 値に書いたタグ (空白・; , 区切り) をすべて持つ。検索の genre: と同じ判定 (#127)。 */
  | "hasTag";

/** スマートプレイリストの 1 条件。`field: "playlist"` は value に参照先プレイリストの persistentId。 */
export interface SmartRule {
  field: string;
  op: SmartOp;
  value: string;
}

/** 入れ子の条件グループ。 */
export interface SmartGroup {
  matchAll: boolean;
  rules: SmartRule[];
  groups?: SmartGroup[];
}

/** スマートプレイリストの条件（models.rs SmartCriteria）。groups は旧サーバーでは欠ける。 */
/** 並び替えの 1 キー（第 2 キー以降）。 */
export interface SmartSortKey {
  field: string;
  desc: boolean;
}

export interface SmartCriteria {
  matchAll: boolean;
  rules: SmartRule[];
  groups?: SmartGroup[];
  limit: number | null;
  sortBy: string | null;
  sortDesc: boolean;
  /** sortBy で同順位のときに順に使う第 2 キー以降（Rules 由来。空なら省略される）。 */
  thenBy?: SmartSortKey[];
}

/** `GET /api/playlists/{id}` は Playlist に smartCriteria を足した形（スマートでなければ null）。 */
export interface PlaylistDetail extends Playlist {
  smartCriteria: SmartCriteria | null;
}

/** ジャンルタグの頻度。 */
export interface GenreTagCount {
  tag: string;
  count: number;
}

/** first-class Tag（Genre とは独立。`namespace:value` / free は value のみ）。 */
export interface Tag {
  id: number;
  namespace: string;
  value: string;
}

/** first-class Tag の頻度一覧（`GET /api/tags`）。 */
export interface TagCount {
  id: number;
  namespace: string;
  value: string;
  count: number;
}

/** `GET /api/albums` の 1 件（distinct アルバム）。sampleTrackId はアートワーク取得用の代表トラック。 */
export interface Album {
  album: string;
  albumArtist: string | null;
  trackCount: number;
  sampleTrackId: number;
  /**
   * 不明なアルバム（album: ""）の行だけに付く束ねキー（`unka:<アーティスト>` / `unkd:<フォルダ>`。#281）。
   * 詳細は `/api/tracks?albumKey=` で引く。古いホストは付けない（不明なアルバムは 1 行のまま）。
   */
  albumKey?: string;
  /** フォルダごとの不明なアルバム（unkd:）の親フォルダ（表示用。パスの表記のまま）。 */
  folderPath?: string;
}

/** クライアント側で全曲から集計したアーティスト 1 件。 */
export interface Artist { artist: string; trackCount: number; sampleTrackId: number; }

/** デスクトップ側の再生状態（`/api/remote/state`）。 */
export interface PlaybackState {
  isPlaying: boolean;
  currentTrackId: number | null;
  positionMs: number;
  durationMs: number;
  /** 0.0–1.0。旧ホストでは欠ける。 */
  volume?: number;
  shuffle?: boolean;
  /** "off" | "all" | "one"。旧ホストでは欠ける。 */
  repeat?: "off" | "all" | "one";
}

/** 類似曲ヒット（`/api/tracks/{id}/similar`）。distance は小さいほど近い。 */
export interface SimilarHit {
  track: Track;
  distance: number;
}

/** `/api/health`。 */
export interface Health {
  name: string;
  version: string;
  trackCount: number;
  /**
   * サーバー（ライブラリ）の安定識別子（16 桁 HEX）。旧サーバーは返さない。
   * Android Auto のネイティブカタログで libraryScope として使う。
   */
  serverId?: string;
}

/** `/api/stats`。 */
export interface LibraryStats {
  trackCount: number;
  playlistCount: number;
  totalTimeMs: number;
}

/** `/api/remote/queue`。currentIndex は未再生時 null。 */
export interface RemoteQueue {
  trackIds: number[];
  currentIndex: number | null;
}

/** `GET /api/tracks` のクエリ（全て任意・camelCase）。 */
export interface TracksQuery {
  q?: string;
  /** rating 下限（0-100）。 */
  ratingMin?: number;
  /** rating 上限（0-100）。 */
  ratingMax?: number;
  /** genre 部分一致（小文字比較）。 */
  genre?: string;
  /** album 部分一致（小文字比較）。albumExact=true なら完全一致。 */
  album?: string;
  /** true なら album を完全一致で絞る（新しいホストのみ。古いホストは無視して部分一致）。 */
  albumExact?: boolean;
  /**
   * アルバムの束ねキー（/api/albums の albumKey）の曲だけに絞る（#281。新しいホストのみ）。
   * 指定すると album / albumExact は見られない。古いホストは無視するので、結果はクライアントでも絞る。
   */
  albumKey?: string;
  /** artist 表示名（grouping=artist の表示名式）に完全一致する行のみに絞る。 */
  artist?: string;
  /** albumArtist 表示名（grouping=albumArtist の表示名式）に完全一致する行のみに絞る。 */
  albumArtist?: string;
  yearFrom?: number;
  yearTo?: number;
  /** true=解析済みのみ / false=未解析のみ。 */
  analyzed?: boolean;
  limit?: number;
  offset?: number;
  /** DB の sort_field（例: name / artist / dateAdded …）。 */
  sort?: string;
  /** asc / desc。 */
  order?: string;
}

export type TrackMetaField = "bpm" | "year" | "genre" | "rating" | "playCount";
export type SortField = "name" | "artist" | "album" | "year" | "rating" | "playCount" | "bpm" | "dateAdded";
/** アーティストモードの束ね方。"artist"=トラックのアーティスト / "albumArtist"=アルバムアーティスト。 */
export type ArtistGrouping = "artist" | "albumArtist";
export type SortOrder = "asc" | "desc";
export interface TrackSort { field: SortField; order: SortOrder; }

/** オフラインダウンロードの音質。`original` は無変換、それ以外は AAC への再エンコード。 */
export type DownloadQuality = "original" | "aac256" | "aac192" | "aac128";

/** ダウンロード済み 1 曲のメタ（index.json に永続化される）。 */
export interface DownloadEntry {
  trackId: number;
  track: Track;
  /** 端末ローカルの file:// URI。 */
  localUri: string;
  quality: DownloadQuality;
  /** ファイルサイズ（bytes）。取得不能なら 0。 */
  bytes: number;
  /** ダウンロード時刻（epoch ms）。 */
  createdAt: number;
  /** ローカルに保存したアルバムアートの file:// URI。未取得または失敗なら null/undefined。 */
  artworkUri?: string | null;
  /** 保存時に接続していたサーバーの serverId（/api/health）。旧データ・不明時は未定義。 */
  serverId?: string;
}

/** オフライン保存したプレイリスト。メンバーはトラックメタに無いので保存時に記録する。 */
export interface DownloadedPlaylist {
  playlistId: number;
  name: string;
  /** 保存時点のメンバー trackId（順序保持）。 */
  trackIds: number[];
  createdAt: number;
  /** true のとき、再接続時にサーバー側メンバーと同期する。旧データでは未定義。 */
  pinned?: boolean;
  /** 保存時に接続していたサーバーの serverId（/api/health）。旧データ・不明時は未定義。 */
  serverId?: string;
}

/** `GET /api/tracks/{id}/similar` のクエリ。 */
export interface SimilarQuery {
  limit?: number;
  /** BPM 許容差（base BPM に対する割合）。 */
  bpmTol?: number;
  /** Camelot 互換キーのみに絞る。 */
  keyCompatible?: boolean;
  /** エネルギー許容差（0..1 の絶対差）。 */
  energyTol?: number;
}

/** `GET /api/playlists/{id}/tracks` のクエリ。 */
export interface PlaylistTracksQuery {
  limit?: number;
  offset?: number;
  sort?: string;
  order?: string;
}

/** `POST /api/pair/start` のリクエストボディ（全フィールド任意・後方互換）。
 * デスクトップ側の承認ポップアップに表示する端末情報。本文なしでも受理される。 */
export interface PairStartRequest {
  /** 端末名（例: Device.deviceName）。 */
  deviceName?: string;
  /** プラットフォーム識別子（例: "android-tv" / "android" / "ios"）。 */
  platform?: string;
}

/** `POST /api/pair/start` のレスポンス。 */
export interface PairStartResponse {
  session: string;
  code: string;
}

/** `GET /api/pair/poll?session=<id>` のレスポンス。 */
export interface PairPollResponse {
  status: "pending" | "approved" | "expired";
  token?: string;
}

/**
 * 登録済みサーバー（複数サーバー対応 #92）。トークンは含めない（SecureStore にサーバーごとに別保管）。
 * id は /api/health の serverId。serverId を返さない旧サーバーは baseUrl 由来の合成 id（`url-…`）で、
 * 後で serverId が分かった時点で付け替える。
 */
export interface ServerEntry {
  id: string;
  /** /api/health の name（デスクトップ側で設定したサーバー名）。未取得は null。 */
  name: string | null;
  /** 端末側で付けた表示名（リネーム）。未設定は null。 */
  alias: string | null;
  /** 優先して使う URL（最後につながった URL）。`urls` があれば常にその先頭と同じ。 */
  baseUrl: string;
  /**
   * このサーバーとして分かっているアドレス（最後につながった順、先頭 = baseUrl）。つながった URL を足して
   * 先頭へ動かす。mDNS で覚えたアドレスは古いものから外れ（上限あり）、利用者が入力したアドレスは
   * 自動では外さない（`pinnedUrls`）。無ければ [baseUrl]（旧データ）。
   */
  urls?: string[];
  /**
   * urls のうち利用者が入力した（または旧データから引き継いだ）アドレス。VPN・Tailscale 等の固定の
   * アドレスを、DHCP で変わる LAN のアドレスに押し出させない。無ければ urls 全部（旧データ）。
   */
  pinnedUrls?: string[];
  /** トークンを保存しているか（トークン自体は持たない）。 */
  hasToken: boolean;
  /** 最後に疎通確認が通ってアクティブになった時刻（epoch ms）。自動選択の優先度に使う。 */
  lastConnectedAt: number | null;
  /** 登録時刻（epoch ms）。 */
  addedAt: number;
}

/** mDNS（`_crateforge._tcp.`）で見つかったサービス。TXT 由来の serverId / serverName は新しいサーバーのみ。 */
export interface DiscoveredService {
  /** 解決済みの IP アドレス。 */
  host: string;
  port: number;
  /** TXT の serverId（/api/health と同じ値）。 */
  serverId?: string;
  /** TXT のサーバー名。 */
  serverName?: string;
  /** mDNS のサービスインスタンス名。 */
  name?: string;
}
