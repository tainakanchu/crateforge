import { create } from "zustand";
import { patchAnalysisMap } from "../lib/analysisMap";
import { LOCAL_CAST_STATUS, type CastDevice, type CastStatus } from "../api/cast";
import type { SnapshotSyncMode } from "../api/library";
import { persist, createJSONStorage } from "zustand/middleware";
import { upsertToastList } from "../lib/toastQueue";
import type { PendingUpdate } from "../api/system";
import { skipUnchangedStorage } from "../lib/skipUnchangedStorage";
import type {
  UndoConflictResult,
  Track,
  Playlist,
  PlaybackState,
  ViewMode,
  SearchScope,
  DisplayMode,
  CoverSize,
  RailTab,
  FieldKey,
  SortField,
  SortOrder,
  RepeatMode,
  AnalysisSummary,
  EncodeFormat,
  OriginalAction,
  RipStage,
  SetMeta,
  CrateAnchors,
  CrateSection,
  AnchorKind,
  UsbExportError,
  UsbExportOptions,
  UsbExportResult,
  TargetPlayer,
} from "../types";
import {
  DEFAULT_FIELDS,
  LEGACY_DEFAULT_FIELDS_V23,
  ALBUM_SORT_FIELDS,
  ARTIST_SORT_FIELDS,
  DEFAULT_SET_META,
} from "../types";
import {
  loadSetWorkspacePersist,
  saveSetWorkspacePersist,
  newSectionId,
} from "../lib/setWorkspacePersist";
import { isKeyNotation, type KeyNotation } from "../lib/keyNotation";

// USB 書き出し (rbx-cli) のダイアログ設定 — 永続化する。
export interface UsbExportSettings {
  /** 最後に選んだ書き出し先 (USB のマウントポイント / フォルダ)。 */
  lastDestination: string | null;
  /** Traktor のキュー / グリッドを使う。既定 false (USB 上のキューを保持)。 */
  useTraktor: boolean;
  /** 埋め込みアートワークを書き出す。 */
  artwork: boolean;
  /** 今回の内容に無い曲を USB から消す。 */
  prune: boolean;
  /** プレーヤーに表示するデバイス名 (空なら変更しない)。 */
  deviceName: string;
  /** MP3 のキュー / グリッド補正 (ms)。既定 0 (実機で校正が必要)。 */
  mp3OffsetMs: number;
  /** CDJ で変更したキュー / グリッドを優先する (rbx-cli `onDeviceChanges: "keepDevice"`)。既定 false。 */
  keepDeviceChanges: boolean;
  /** 最後に選んだ対象のプレーヤー (USB ごとの記録が無いときに使う)。既定 modern。 */
  targetPlayer: TargetPlayer;
  /** USB ごとの対象のプレーヤー (キーはボリューム名。`targetPlayerKey`)。 */
  targetPlayerByDevice: Record<string, TargetPlayer>;
}

export const DEFAULT_USB_EXPORT_SETTINGS: UsbExportSettings = {
  lastDestination: null,
  useTraktor: false,
  artwork: true,
  prune: true,
  deviceName: "",
  mp3OffsetMs: 0,
  keepDeviceChanges: false,
  targetPlayer: "modern",
  targetPlayerByDevice: {},
};

// USB 書き出しの進捗 — セッション専用・永続化しない (浮遊ステータスカード / ダイアログ共用)。
export type UsbExportPhase = "running" | "done" | "error";
export interface UsbExportStatus {
  /** バックエンドが実行ごとに振る id (イベントの runId)。古い実行のイベントは無視する。 */
  runId: number;
  phase: UsbExportPhase;
  destination: string;
  tracks: number;
  /** rbx-cli の工程 (plan / analyze / check / copy / database / verify / publish)。 */
  stage: string;
  current: number;
  total: number;
  title: string | null;
  skipped: number;
  warnings: string[];
  cancelling: boolean;
  result?: UsbExportResult;
  error?: UsbExportError;
}

// グローバルトースト（成功/失敗/情報の一時通知）。永続化しない。
export type ToastKind = "success" | "error" | "info";
export interface Toast {
  id: number;
  kind: ToastKind;
  message: string;
  // 自動で消えるまでのミリ秒。0 以下なら自動で消えない。
  durationMs: number;
  // 同じ key のトーストは upsertToast で置き換わる (重ねて出さない)。
  key?: string;
  // メッセージの横に出すボタン。押すと onClick してトーストを閉じる。
  action?: ToastAction;
  // 同時に出す数の上限・同じ種類の置き換えの単位 (toastQueue の upsertToastList)。
  group?: string;
  groupKind?: string;
  groupMax?: number;
}
export interface ToastAction {
  label: string;
  onClick: () => void;
}
export interface ToastOptions {
  /** 既定 3200ms。0 以下なら自動で消えない。 */
  durationMs?: number;
  key?: string;
  action?: ToastAction;
  /** 上限と置き換えの単位。group の直前のトーストと groupKind が同じなら置き換える。 */
  group?: string;
  groupKind?: string;
  /** group のトーストを同時に出す上限 (超えたら古いものから消す)。 */
  groupMax?: number;
}

// Similar (dig) タブの絞り込み条件。セッションをまたいで保持する (#151)。
/** BPM 許容（サーバー opts）。null = off。 */
export type BpmTolOpt = 0.04 | 0.08 | 0.12 | null;
export interface SimilarFilters {
  harmonic: boolean;
  bpmTol: BpmTolOpt;
  energyClose: boolean;
  excludeInCrate: boolean;
  excludeSameArtist: boolean;
  ratingMinOn: boolean;
}
export const DEFAULT_SIMILAR_FILTERS: SimilarFilters = {
  harmonic: true,
  bpmTol: 0.08,
  energyClose: false,
  excludeInCrate: true,
  excludeSameArtist: false,
  ratingMinOn: false,
};

// CD リッピング進捗 — セッション専用・永続化しない
export type RipPhase = "ripping" | "done" | "error";
export interface RipStatus {
  phase: RipPhase;
  // 現在のトラック番号 (1 始まり)。0 はまだトラックに着手していない状態。
  current: number;
  total: number;
  label: string;
  // 現在トラック全体に対する進捗 (0〜100)。読み取り 0〜90 / エンコード 90〜。
  percent?: number;
  // 現在トラックの工程 (読み取り中 / エンコード中)。
  stage?: RipStage;
  log: string[];
  addedTracks?: number;
  error?: string;
}

// スコープ別ソート (#160)。"library" / "inbox" / "recent" / "artists" /
// `playlist:${id}` (= ViewMode) をキーに、ビューごとに最後に選んだソートを個別に覚える。
// "playlistOrder"（プレイリストの手動順・疑似フィールド）はここには書かない —
// 通常プレイリストを List 表示したときの既定値として動的に導出する（defaultSortForScope）。
export interface SortByScopeEntry {
  field: SortField;
  order: SortOrder;
}
export type SortByScope = Record<string, SortByScopeEntry>;

interface PersistedSettings {
  fields: FieldKey[];
  // 列ごとのユーザー指定幅 (px)。未指定の列は FIELD_DEFS の既定幅を使う。
  fieldWidths: Partial<Record<FieldKey, number>>;
  // 曲名(Track)列のユーザー指定幅 (px)。null なら従来どおり残り幅いっぱい(flex:1)。
  nameColWidth: number | null;
  // 右ペイン(RightRail)を表示するか。false でテーブルを全幅に広げる。
  rightRailVisible: boolean;
  // 右ペイン幅 (px)。リサイズ可能・永続化。既定 348、範囲 280–560。
  rightRailWidth: number;
  // Crate と Similar を上下分割表示するか（選曲ワークベンチ）。
  railSplit: boolean;
  // プレーヤーの時間表示を「残り時間(−)」にするか。false なら経過時間。
  showRemainingTime: boolean;
  rowH: number;
  coverSize: CoverSize;
  displayMode: DisplayMode;
  sortByScope: SortByScope;
  volume: number;
  shuffle: boolean;
  repeat: RepeatMode;
  // ReplayGain（音量正規化）を有効にするか
  replayGain: boolean;
  // 直近に「プレイリストへ追加」したプレイリストID（新しい順 / 最大 MAX_RECENT_PLAYLISTS 件）
  recentPlaylistIds: number[];
  // たたんでいるプレイリストフォルダの playlistId
  collapsedFolders: number[];
  // iTunes 互換 XML の自動エクスポート
  autoExportEnabled: boolean;
  autoExportPath: string | null;
  // 自動エクスポート成功時に library.db もあわせてバックアップするか (#167)。既定 true。
  autoBackupEnabled: boolean;
  // ライブラリのテキストスナップショット (#274)。自動エクスポート成功時に書き出す。
  snapshotEnabled: boolean;
  snapshotPath: string | null;
  snapshotSync: SnapshotSyncMode;
  ripFormat: EncodeFormat;
  ripOutputDir: string | null;
  // 最後に使った CD ドライブ (例: "E:")。null なら自動検出に任せる。
  ripDevice: string | null;
  // 「変換して置き換え」で最後に選んだ元ファイルの扱い。
  convertOriginal: OriginalAction;
  // サーバーから取り寄せる際に最後に選んだ保存先。
  lastSyncDestRoot: string | null;
  // Similar タブの絞り込み条件 (#151)。
  similarFilters: SimilarFilters;
  // 表示状態 (#160): 次回起動時に復元する直近のビュー / 選択プレイリスト / 絞り込みチップ。
  viewMode: ViewMode;
  selectedPlaylistId: number | null;
  filterTags: string[];
  // 右ペインの Set tools (Arc / Lint) 開閉状態 (#160)。
  setToolsOpen: boolean;
  // Key の表示表記 (#172)。保存値は Camelot のまま、表示だけ切り替える。
  keyNotation: KeyNotation;
  // CD 取り込みの完了 / 失敗時に通知音を鳴らすか。既定 true。
  ripSoundEnabled: boolean;
  // USB 書き出しダイアログの設定。
  usbExport: UsbExportSettings;
}

/// Artists ビューでしか意味を持たないソートフィールド (#155)。
/// 他スコープにこの値が入っていたら resolveSort が既定へ倒す。
const ARTIST_ONLY_SORT_FIELDS: SortField[] = ARTIST_SORT_FIELDS.filter(
  (f) => f !== "name",
);

// 「前回入れたプレイリスト」ショートカットで保持する件数
const MAX_RECENT_PLAYLISTS = 3;

// 右ペイン幅の既定・範囲（選曲ワークベンチ #117）
export const RIGHT_RAIL_WIDTH_DEFAULT = 348;
export const RIGHT_RAIL_WIDTH_MIN = 280;
export const RIGHT_RAIL_WIDTH_MAX = 560;

// App シェルの他カラム幅（#146）。.app の grid-template-columns (styles.css) と対応させる。
// サイドバー固定幅 + センター（トラック表）が潰れないための最小幅。
export const SIDEBAR_WIDTH = 202;
export const CENTER_MIN_WIDTH = 420;

function clampRightRailWidth(w: number): number {
  if (!Number.isFinite(w)) return RIGHT_RAIL_WIDTH_DEFAULT;
  return Math.min(RIGHT_RAIL_WIDTH_MAX, Math.max(RIGHT_RAIL_WIDTH_MIN, Math.round(w)));
}

/**
 * 右ペイン幅をウィンドウ幅に応じてクランプする（#146）。
 * サイドバー(SIDEBAR_WIDTH) とセンター最小幅(CENTER_MIN_WIDTH) を確保した残りを
 * 上限とし、RIGHT_RAIL_WIDTH_MIN/MAX の範囲内に収める。
 * 常に RIGHT_RAIL_WIDTH_MIN 以上は返す（ウィンドウが極端に狭い場合はセンターが
 * その分圧迫される）。viewportWidth 省略時は window.innerWidth を使い、
 * window が無い環境（テスト等）では従来どおり MIN/MAX のみでクランプする。
 */
export function clampRailWidthToViewport(
  w: number,
  viewportWidth: number = typeof window !== "undefined" ? window.innerWidth : Infinity,
): number {
  const width = Number.isFinite(w) ? w : RIGHT_RAIL_WIDTH_DEFAULT;
  const dynamicMax = viewportWidth - SIDEBAR_WIDTH - CENTER_MIN_WIDTH;
  const effectiveMax = Math.max(
    RIGHT_RAIL_WIDTH_MIN,
    Math.min(RIGHT_RAIL_WIDTH_MAX, dynamicMax),
  );
  return Math.min(effectiveMax, Math.max(RIGHT_RAIL_WIDTH_MIN, Math.round(width)));
}

interface AppState extends PersistedSettings {
  // View（viewMode / selectedPlaylistId / filterTags は PersistedSettings 側で永続化 #160）
  /**
   * 現在のスコープで有効なソート（sortByScope から導出されるミラー値）。
   * 読み取りは従来どおりこの 2 フィールドで OK — 書き込みは setSort 系アクション経由で
   * 現在スコープの sortByScope エントリを更新し、ここへ反映する。
   */
  sortField: SortField;
  sortOrder: SortOrder;
  searchQuery: string;
  // 検索スコープ。プレイリスト表示中のみ意味を持ち、"playlist" ならそのプレイリストの
  // 中だけを、"library" ならライブラリ全体を検索する（セッション内のみ）。
  searchScope: SearchScope;

  // Data
  /**
   * メモリ上の曲の一覧 (Inbox / 最近再生した曲)。件数に上限があるので全件を持つ。
   * ライブラリ・プレイリスト・検索では空 (見えている範囲だけを各ビューが取得する。
   * docs/library-list/design.md)。
   */
  tracks: Track[];
  playlists: Playlist[];
  selectedTrackIds: Set<number>;
  /** メモリ上の一覧 (tracks) を読み込み中か。 */
  isLoading: boolean;
  /** ライブラリが変わるたびに増える値 (編集・取り込み・削除など)。一覧はこれを見て取り直す。 */
  libraryRevision: number;

  // Playback
  playback: PlaybackState;

  // Staging Crate (DJ 選曲) — track 本体はセッション。trackIds は Set Workspace と共に localStorage。
  crate: Track[];
  railTab: RailTab;

  // Set Workspace (#121) — meta/anchors/sections + crateTrackIds を localStorage (crateforge-set-workspace)
  setMeta: SetMeta;
  crateAnchors: CrateAnchors;
  crateSections: CrateSection[];

  // 音声解析 (BPM/key/energy) のキャッシュと進捗 — セッション内のみ、永続化しない
  analysisByTrack: Map<number, AnalysisSummary>;
  analysisActive: { done: number; total: number } | null;
  // Similar タブの基準トラック。null なら再生中の曲を基準にする。
  similarBaseTrackId: number | null;
  // 「閉じるときに更新」が予約されていれば、そのインストーラ URL とバージョン。
  pendingUpdate: PendingUpdate | null;

  // Audition モード (波形強調・ジャンプキー) — セッション状態。
  // 起動ごとに OFF から始める（永続化すると解除口が分からず閉じ込められる #150）。
  auditionMode: boolean;

  // Audition Preview セッション — 永続化しない。
  // previewActive: 単曲プレビュー中 (Esc で復帰可能)
  // previewReturn: プレビュー開始前の曲・位置
  previewActive: boolean;
  previewReturn: { trackId: number | null; positionMs: number } | null;

  // Google Cast 再生先 (P0) — 永続化しない (起動時は常にローカル)。
  // castStatus: バックエンドの cast-state-changed をそのまま反映する。
  castStatus: CastStatus;
  castDevices: CastDevice[];

  // Inbox / Triage (#118) — セッション状態。done/later は localStorage (crateforge-triage)。
  triageMode: boolean;
  triageIndex: number;
  /** サイドバーバッジ用。Inbox ロード / 処理後に更新。 */
  inboxCount: number;

  // グローバルトースト — セッション内のみ、永続化しない。
  toasts: Toast[];
  // アートワーク差し替え時のキャッシュバスト用エポック（揮発・非永続）
  artworkEpoch: number;

  // Actions
  setViewMode: (mode: ViewMode) => void;
  setSelectedPlaylistId: (id: number | null) => void;
  setSearchQuery: (query: string) => void;
  setSearchScope: (scope: SearchScope) => void;
  addFilterTag: (tag: string) => void;
  removeFilterTag: (tag: string) => void;
  clearFilterTags: () => void;
  setTracks: (tracks: Track[]) => void;
  bumpLibraryRevision: () => void;
  setPlaylists: (playlists: Playlist[]) => void;
  setIsLoading: (loading: boolean) => void;
  setPlayback: (state: PlaybackState) => void;
  setSelectedTrackIds: (ids: Set<number>) => void;
  toggleTrackSelection: (id: number, additive: boolean) => void;
  clearTrackSelection: () => void;

  // Crate
  setRailTab: (tab: RailTab) => void;
  addToCrate: (track: Track) => void;
  /** 複数曲を 1 回の更新で Crate に追加する (重複は Set で O(N) 除去)。 */
  addTracksToCrate: (tracks: Track[]) => void;
  removeFromCrate: (trackId: number) => void;
  reorderCrate: (from: number, to: number) => void;
  setCrateOrder: (ids: number[]) => void;
  clearCrate: () => void;
  /**
   * 永続 ID 列から crate を復元する。
   * 既に曲がある場合は永続順を優先し、再水和中に足された曲は末尾へマージする。
   */
  restoreCrateTracks: (tracks: Track[]) => void;

  // Set Workspace
  setSetMeta: (partial: Partial<SetMeta>) => void;
  setTrackAnchor: (trackId: number, kind: AnchorKind | null) => void;
  setSections: (sections: CrateSection[]) => void;
  addSection: (startTrackId: number, name: string) => void;
  renameSection: (sectionId: string, name: string) => void;
  removeSection: (sectionId: string) => void;
  clearSetMeta: () => void;

  // Persisted settings
  setDisplayMode: (mode: DisplayMode) => void;
  setFields: (fields: FieldKey[]) => void;
  toggleField: (key: FieldKey) => void;
  reorderFields: (from: number, to: number) => void;
  setFieldWidth: (key: FieldKey, width: number) => void;
  setNameColWidth: (width: number | null) => void;
  setRightRailVisible: (visible: boolean) => void;
  toggleRightRail: () => void;
  setRightRailWidth: (width: number) => void;
  setRailSplit: (split: boolean) => void;
  setShowRemainingTime: (show: boolean) => void;
  toggleRemainingTime: () => void;
  setKeyNotation: (notation: KeyNotation) => void;
  setRowH: (h: number) => void;
  setCoverSize: (s: CoverSize) => void;
  resetColumns: () => void;
  setSortField: (field: SortField) => void;
  setSortOrder: (order: SortOrder) => void;
  toggleSort: (field: SortField) => void;
  /** 現在のスコープ（library / inbox / recent / artists / playlist:id）へ直接書き込む。 */
  setSort: (field: SortField, order: SortOrder) => void;
  /** 右ペインの Set tools (Arc / Lint) 開閉を切り替える (#160)。 */
  setSetToolsOpen: (open: boolean) => void;
  setVolume: (v: number) => void;
  setShuffle: (on: boolean) => void;
  setRepeat: (mode: RepeatMode) => void;
  setReplayGain: (on: boolean) => void;
  pushRecentPlaylist: (id: number) => void;
  toggleFolder: (id: number) => void;
  setAutoExport: (enabled: boolean, path: string | null) => void;
  setAutoBackupEnabled: (enabled: boolean) => void;
  setSnapshot: (enabled: boolean, path: string | null) => void;
  setSnapshotSync: (sync: SnapshotSyncMode) => void;
  setRipSoundEnabled: (enabled: boolean) => void;
  setRipFormat: (f: EncodeFormat) => void;
  setRipOutputDir: (dir: string | null) => void;
  setRipDevice: (device: string | null) => void;
  setConvertOriginal: (v: OriginalAction) => void;
  setLastSyncDestRoot: (dir: string | null) => void;

  // Analysis
  setAnalyses: (list: AnalysisSummary[]) => void;
  /** `trackIds` の曲だけ解析結果を差し替える (`fresh` に無い曲はマップから外す)。#294 */
  patchAnalyses: (trackIds: number[], fresh: AnalysisSummary[]) => void;
  setAnalysisActive: (v: { done: number; total: number } | null) => void;
  // USB export
  setUsbExportSettings: (patch: Partial<UsbExportSettings>) => void;
  usbExportStatus: UsbExportStatus | null;
  setUsbExportStatus: (
    s: UsbExportStatus | null | ((prev: UsbExportStatus | null) => UsbExportStatus | null),
  ) => void;
  /** 最後に開始した書き出しの設定 (セッション専用)。ステータスカードから開き直したときの
   *  選択の表示と、その書き出しで「CDJ の変更を優先」が有効だったかの表示に使う。 */
  usbExportLastOptions: UsbExportOptions | null;
  setUsbExportLastOptions: (o: UsbExportOptions | null) => void;
  // Rip progress
  ripStatus: RipStatus | null;
  setRipStatus: (s: RipStatus | null) => void;
  appendRipLog: (line: string) => void;
  clearRipStatus: () => void;
  /**
   * Similar の基準曲を設定する。
   * focus: true のときだけ右ペインを Similar タブへ切り替える
   * (コンテキストメニューの「Find similar」など明示的な操作のみ)。
   */
  setSimilarBase: (trackId: number | null, opts?: { focus?: boolean }) => void;
  setSimilarFilters: (patch: Partial<SimilarFilters>) => void;
  setPendingUpdate: (v: PendingUpdate | null) => void;

  // Audition / Preview
  setAuditionMode: (on: boolean) => void;
  enterPreview: (ret: { trackId: number | null; positionMs: number }) => void;
  /** セッション状態だけクリア (バックエンド flag / 再生復帰は lib/audition.ts 側)。 */
  exitPreviewSession: () => void;

  // Cast
  setCastStatus: (s: CastStatus) => void;
  setCastDevices: (d: CastDevice[]) => void;

  // Inbox / Triage
  setTriageMode: (on: boolean) => void;
  setTriageIndex: (i: number) => void;
  setInboxCount: (n: number) => void;
  enterTriage: (startIndex?: number) => void;
  exitTriage: () => void;

  // Toasts
  pushToast: (kind: ToastKind, message: string, durationMs?: number) => number;
  /** options.key が同じトーストがあれば置き換え、無ければ足す。新しいトーストの id を返す。 */
  upsertToast: (kind: ToastKind, message: string, options?: ToastOptions) => number;
  dismissToast: (id: number) => void;
  /** key のトーストを閉じる (無ければ何もしない)。 */
  dismissToastByKey: (key: string) => void;

  // 操作履歴 (Activity, #126) ダイアログ。揮発・非永続。
  /** 開いているか。 */
  activityOpen: boolean;
  /** 開いたときに展開する記録の id (トーストの「詳細」から開いたとき)。 */
  activityFocusId: number | null;
  /** 開いたときに展開する記録の衝突 (トーストの「詳細」から開いたとき)。 */
  activityFocusConflict: UndoConflictResult | null;
  openActivity: (focusId?: number | null, conflict?: UndoConflictResult | null) => void;
  closeActivity: () => void;
  bumpArtworkEpoch: () => void;
}

// トーストの連番 ID 発番用カウンタ。
let toastSeq = 0;

// Set Workspace 初期値（localStorage）。crate 本体は App 側で getTracksByIds 再水和。
const initialSetWorkspace = (() => {
  try {
    return loadSetWorkspacePersist();
  } catch {
    return {
      crateTrackIds: [] as number[],
      setMeta: { ...DEFAULT_SET_META },
      anchors: {} as CrateAnchors,
      sections: [] as CrateSection[],
    };
  }
})();

// 再水和完了前は localStorage へ書かない（空 crate で trackIds を消さないため）。
let setWorkspaceHydrationDone = false;
// API 失敗などで restore できなかった場合に、空 crate でも以前の ids を保持する。
let preservedCrateTrackIds: number[] | null = null;

/**
 * Set Workspace 再水和の完了を宣言する。
 * `preservePersistedTrackIds` 時は現在の localStorage crateTrackIds を退避し、
 * crate が空のままでも以降の persist で上書き消去しない。
 * 完了後に現在 state を一度 flush する（ゲート中に prune された anchors 等を LS へ反映）。
 */
export function markSetWorkspaceHydrationDone(options?: {
  preservePersistedTrackIds?: boolean;
}): void {
  if (options?.preservePersistedTrackIds) {
    try {
      preservedCrateTrackIds = loadSetWorkspacePersist().crateTrackIds;
    } catch {
      // load 失敗時は既存の preserved を触らない
    }
  }
  setWorkspaceHydrationDone = true;
  // 呼び出し時点ではモジュール初期化済み（useStore 定義後）であること。
  persistSetWorkspaceSlice(useStore.getState());
}

function persistSetWorkspaceSlice(state: {
  crate: Track[];
  setMeta: SetMeta;
  crateAnchors: CrateAnchors;
  crateSections: CrateSection[];
}): void {
  let crateTrackIds: number[];
  if (state.crate.length > 0) {
    crateTrackIds = state.crate.map((t) => t.trackId);
    preservedCrateTrackIds = null;
  } else if (preservedCrateTrackIds != null) {
    crateTrackIds = preservedCrateTrackIds;
  } else {
    crateTrackIds = [];
  }
  saveSetWorkspacePersist({
    crateTrackIds,
    setMeta: state.setMeta,
    anchors: state.crateAnchors,
    sections: state.crateSections,
  });
}

// === スコープ別ソート (#160) ===
// 1 本の sortField/sortOrder ではなく、ビュー（スコープ）ごとに最後のソートを覚える。
// sortField/sortOrder は「現在のスコープの実効ソート」を映すミラーとして残し、
// Toolbar/TrackTable/AlbumsView/App.tsx はほぼ無改修のまま動く。

/** 現在の viewMode / selectedPlaylistId から sortByScope のキーを決める。 */
function sortScopeKey(state: {
  viewMode: ViewMode;
  selectedPlaylistId: number | null;
}): string {
  if (state.viewMode === "playlist") {
    return state.selectedPlaylistId != null
      ? `playlist:${state.selectedPlaylistId}`
      : "library";
  }
  return state.viewMode;
}

/**
 * スコープに sortByScope エントリが無いときの既定値。
 * 通常プレイリスト（スマート/フォルダでない）を List 表示しているときだけ、
 * DB の sort_index 順を指す疑似フィールド "playlistOrder" を返す。
 */
function defaultSortForScope(state: {
  viewMode: ViewMode;
  selectedPlaylistId: number | null;
  playlists: Playlist[];
  displayMode: DisplayMode;
}): SortByScopeEntry {
  // Artists ビュー (#155) はアーティスト粒度の語彙のみ。既定はアーティスト名の昇順。
  if (state.viewMode === "artists") {
    return { field: "name", order: "asc" };
  }
  if (state.viewMode === "playlist" && state.selectedPlaylistId != null) {
    const pl = state.playlists.find(
      (p) => p.playlistId === state.selectedPlaylistId,
    );
    if (pl && !pl.isSmart && !pl.isFolder && state.displayMode === "list") {
      return { field: "playlistOrder", order: "asc" };
    }
  }
  return { field: "name", order: "asc" };
}

/**
 * 現在のスコープで実際に使うソートを解決する。
 * sortByScope の明示エントリ（無ければ既定値）を、表示モードの制約
 * （Albums グリッドはアルバム粒度のみ／手動順は List 専用）で正規化する。
 */
function resolveSort(state: {
  viewMode: ViewMode;
  selectedPlaylistId: number | null;
  playlists: Playlist[];
  displayMode: DisplayMode;
  sortByScope: SortByScope;
}): SortByScopeEntry {
  const key = sortScopeKey(state);
  let entry = state.sortByScope[key] ?? defaultSortForScope(state);
  // Artists ビュー (#155) は displayMode に関わらず ArtistsView を描くので、
  // アルバム粒度ではなくアーティスト粒度 (name/trackCount/albumCount) で正規化する。
  if (state.viewMode === "artists") {
    if (!ARTIST_SORT_FIELDS.includes(entry.field)) entry = defaultSortForScope(state);
    return entry;
  }
  // 逆に、アーティスト専用フィールドが他スコープへ漏れていたら既定へ倒す
  // (永続値が壊れていても「効かないソート」が残らないようにする)。
  if (ARTIST_ONLY_SORT_FIELDS.includes(entry.field)) {
    entry = defaultSortForScope(state);
  }
  // Albums グリッド表示はアルバム粒度のソート語彙のみ (BPM 等トラック専用フィールドは無意味)。
  if (state.displayMode === "albums" && !ALBUM_SORT_FIELDS.includes(entry.field)) {
    entry = { field: "albumArtist", order: "asc" };
  }
  return entry;
}

/**
 * 現在スコープの sortByScope エントリを書き換え、実効ソート（ミラー）を返す差分。
 * "playlistOrder" は疑似フィールドなので永続化せず、そのスコープのエントリを消して
 * 既定値（defaultSortForScope）に委ねる。
 */
function writeSort(
  state: {
    viewMode: ViewMode;
    selectedPlaylistId: number | null;
    playlists: Playlist[];
    displayMode: DisplayMode;
    sortByScope: SortByScope;
  },
  entry: SortByScopeEntry,
): { sortByScope: SortByScope; sortField: SortField; sortOrder: SortOrder } {
  const key = sortScopeKey(state);
  const nextMap = { ...state.sortByScope };
  if (entry.field === "playlistOrder") {
    delete nextMap[key];
  } else {
    nextMap[key] = entry;
  }
  const resolved = resolveSort({ ...state, sortByScope: nextMap });
  return {
    sortByScope: nextMap,
    sortField: resolved.field,
    sortOrder: resolved.order,
  };
}

/** スコープ切り替え（viewMode / selectedPlaylistId / displayMode / playlists）後に sortField/sortOrder ミラーを再計算する差分。 */
function resyncSort(state: {
  viewMode: ViewMode;
  selectedPlaylistId: number | null;
  playlists: Playlist[];
  displayMode: DisplayMode;
  sortByScope: SortByScope;
}): { sortField: SortField; sortOrder: SortOrder } {
  const resolved = resolveSort(state);
  return { sortField: resolved.field, sortOrder: resolved.order };
}

/**
 * 再生状態ポーリング (250ms) で値が変わっていなければ set を省くための比較。
 * PlaybackState はプリミティブのみなのでフィールド単位で比較すれば十分。
 */
function samePlayback(a: PlaybackState, b: PlaybackState): boolean {
  return (
    a.isPlaying === b.isPlaying &&
    a.currentTrackId === b.currentTrackId &&
    a.positionMs === b.positionMs &&
    a.durationMs === b.durationMs &&
    a.shuffle === b.shuffle &&
    a.repeat === b.repeat &&
    a.volume === b.volume
  );
}

export const useStore = create<AppState>()(
  persist(
    (set, get) => ({
      viewMode: "library",
      selectedPlaylistId: null,
      searchQuery: "",
      searchScope: "playlist",
      filterTags: [],
      tracks: [],
      playlists: [],
      selectedTrackIds: new Set(),
      isLoading: false,
      libraryRevision: 0,
      playback: {
        isPlaying: false,
        currentTrackId: null,
        positionMs: 0,
        durationMs: 0,
        shuffle: false,
        repeat: "off",
        volume: 1.0,
      },
      crate: [],
      railTab: "crate",
      setMeta: { ...initialSetWorkspace.setMeta },
      crateAnchors: { ...initialSetWorkspace.anchors },
      crateSections: [...initialSetWorkspace.sections],
      analysisByTrack: new Map(),
      analysisActive: null,
      ripStatus: null,
      usbExportStatus: null,
      usbExportLastOptions: null,
      similarBaseTrackId: null,
      pendingUpdate: null,
      previewActive: false,
      castStatus: LOCAL_CAST_STATUS,
      castDevices: [],
      previewReturn: null,
      triageMode: false,
      triageIndex: 0,
      inboxCount: 0,
      toasts: [],
      artworkEpoch: 0,
      activityOpen: false,
      activityFocusId: null,
      activityFocusConflict: null,

      // Persisted
      fields: DEFAULT_FIELDS,
      fieldWidths: {},
      nameColWidth: null,
      rightRailVisible: true,
      rightRailWidth: RIGHT_RAIL_WIDTH_DEFAULT,
      railSplit: false,
      showRemainingTime: false,
      keyNotation: "camelot",
      rowH: 40,
      coverSize: 20,
      displayMode: "list",
      // sortByScope の "library" 既定 (name/asc) と同じ。実際のミラー値は
      // ハイドレーション直後に resyncSort で現在スコープに合わせて補正される。
      sortField: "name",
      sortOrder: "asc",
      sortByScope: {},
      setToolsOpen: false,
      volume: 1.0,
      shuffle: false,
      repeat: "off",
      replayGain: false,
      recentPlaylistIds: [],
      collapsedFolders: [],
      autoExportEnabled: false,
      autoExportPath: null,
      autoBackupEnabled: true,
      snapshotEnabled: false,
      snapshotPath: null,
      snapshotSync: "none",
      ripSoundEnabled: true,
      ripFormat: "alac",
      ripOutputDir: null,
      ripDevice: null,
      convertOriginal: "trash",
      lastSyncDestRoot: null,
      usbExport: { ...DEFAULT_USB_EXPORT_SETTINGS },
      similarFilters: DEFAULT_SIMILAR_FILTERS,
      auditionMode: false,

      // スコープが変わるので、そのスコープの sortByScope エントリ（無ければ既定値。
      // 通常プレイリストを List 表示していれば手動順 "playlistOrder"）へミラーを合わせる。
      setViewMode: (mode) =>
        set((state) => {
          const next = { ...state, viewMode: mode };
          return { viewMode: mode, ...resyncSort(next) };
        }),
      setSelectedPlaylistId: (id) =>
        set((state) => {
          const next = { ...state, selectedPlaylistId: id };
          return { selectedPlaylistId: id, ...resyncSort(next) };
        }),
      setSearchQuery: (query) => set({ searchQuery: query }),
      setSearchScope: (scope) => set({ searchScope: scope }),
      addFilterTag: (tag) =>
        set((state) =>
          state.filterTags.includes(tag)
            ? {}
            : { filterTags: [...state.filterTags, tag] },
        ),
      removeFilterTag: (tag) =>
        set((state) => ({ filterTags: state.filterTags.filter((t) => t !== tag) })),
      clearFilterTags: () => set({ filterTags: [] }),
      // 選択の解除は「見ている一覧が変わったとき」に App が行う (取り直しでは選択を残す)。
      setTracks: (tracks) => set({ tracks }),
      bumpLibraryRevision: () => set((state) => ({ libraryRevision: state.libraryRevision + 1 })),
      // playlists のロード完了で初めて選択中プレイリストの isSmart/isFolder が分かるので、
      // 起動直後の永続復元 (#160) では playlists がまだ空のまま resyncSort していた
      // ミラーをここで補正する（通常プレイリストなら手動順へ）。
      setPlaylists: (playlists) =>
        set((state) => {
          const next = { ...state, playlists };
          return { playlists, ...resyncSort(next) };
        }),
      setIsLoading: (loading) => set({ isLoading: loading }),
      // 一時停止・停止中は毎回同じ値が返るので、変化がなければ set しない
      // （購読側の再レンダーを避ける）。
      setPlayback: (playback) => {
        if (samePlayback(get().playback, playback)) return;
        set({ playback });
      },
      setSelectedTrackIds: (ids) => set({ selectedTrackIds: ids }),
      toggleTrackSelection: (id, additive) =>
        set((state) => {
          const next = additive
            ? new Set(state.selectedTrackIds)
            : new Set<number>();
          if (next.has(id)) next.delete(id);
          else next.add(id);
          return { selectedTrackIds: next };
        }),
      clearTrackSelection: () => set({ selectedTrackIds: new Set() }),

      // Crate
      setRailTab: (tab) => set({ railTab: tab }),
      // クレート追加はタブを切り替えない (#151)。
      // 「入った」ことは Crate タブの件数バッジで示す。
      addToCrate: (track) =>
        set((state) =>
          state.crate.some((t) => t.trackId === track.trackId)
            ? {}
            : { crate: [...state.crate, track] },
        ),
      addTracksToCrate: (tracks) =>
        set((state) => {
          if (tracks.length === 0) return {};
          const seen = new Set(state.crate.map((t) => t.trackId));
          const added: Track[] = [];
          for (const track of tracks) {
            if (seen.has(track.trackId)) continue;
            seen.add(track.trackId);
            added.push(track);
          }
          if (added.length === 0) return {};
          return { crate: [...state.crate, ...added] };
        }),
      removeFromCrate: (trackId) =>
        set((state) => {
          const nextAnchors = { ...state.crateAnchors };
          delete nextAnchors[trackId];
          return {
            crate: state.crate.filter((t) => t.trackId !== trackId),
            crateAnchors: nextAnchors,
            crateSections: state.crateSections.filter(
              (s) => s.startTrackId !== trackId,
            ),
          };
        }),
      reorderCrate: (from, to) =>
        set((state) => {
          if (from === to) return {};
          const next = [...state.crate];
          const [m] = next.splice(from, 1);
          next.splice(to, 0, m);
          return { crate: next };
        }),
      // 与えられた id 順に crate を並べ替える (id に無い曲は元順で末尾に残す)。
      setCrateOrder: (ids) =>
        set((state) => {
          const byId = new Map(state.crate.map((t) => [t.trackId, t]));
          const seen = new Set(ids);
          const next: Track[] = [];
          for (const id of ids) {
            const t = byId.get(id);
            if (t) next.push(t);
          }
          for (const t of state.crate) {
            if (!seen.has(t.trackId)) next.push(t);
          }
          return { crate: next };
        }),
      // ステージング set を空にする。旧 set の title/notes が空 crate に残らないよう setMeta も初期化する。
      clearCrate: () => {
        preservedCrateTrackIds = null;
        set({
          crate: [],
          crateAnchors: {},
          crateSections: [],
          setMeta: { ...DEFAULT_SET_META },
        });
      },
      restoreCrateTracks: (tracks) =>
        set((state) => {
          if (tracks.length === 0) return {};
          const restoredIds = new Set(tracks.map((t) => t.trackId));
          // 永続化された順を優先。再水和中にユーザーが足した曲は末尾に残す。
          const extras = state.crate.filter((t) => !restoredIds.has(t.trackId));
          const merged =
            state.crate.length === 0 ? tracks : [...tracks, ...extras];
          const ids = new Set(merged.map((t) => t.trackId));
          // 部分 restore 時に欠落 track の orphan anchors/sections を落とす
          const nextAnchors: CrateAnchors = {};
          for (const [k, v] of Object.entries(state.crateAnchors)) {
            const id = Number(k);
            if (ids.has(id)) nextAnchors[id] = v;
          }
          const nextSections = state.crateSections.filter((s) =>
            ids.has(s.startTrackId),
          );
          return {
            crate: merged,
            crateAnchors: nextAnchors,
            crateSections: nextSections,
          };
        }),

      // Set Workspace
      setSetMeta: (partial) =>
        set((state) => ({
          setMeta: { ...state.setMeta, ...partial },
        })),
      setTrackAnchor: (trackId, kind) =>
        set((state) => {
          const next = { ...state.crateAnchors };
          if (kind == null) delete next[trackId];
          else next[trackId] = kind;
          return { crateAnchors: next };
        }),
      setSections: (sections) => set({ crateSections: sections }),
      addSection: (startTrackId, name) =>
        set((state) => {
          const trimmed = name.trim() || "Section";
          // 同じ startTrackId があればリネーム
          const existing = state.crateSections.find(
            (s) => s.startTrackId === startTrackId,
          );
          if (existing) {
            return {
              crateSections: state.crateSections.map((s) =>
                s.id === existing.id ? { ...s, name: trimmed } : s,
              ),
            };
          }
          return {
            crateSections: [
              ...state.crateSections,
              {
                id: newSectionId(),
                name: trimmed,
                startTrackId,
              },
            ],
          };
        }),
      renameSection: (sectionId, name) =>
        set((state) => ({
          crateSections: state.crateSections.map((s) =>
            s.id === sectionId ? { ...s, name: name.trim() || s.name } : s,
          ),
        })),
      removeSection: (sectionId) =>
        set((state) => ({
          crateSections: state.crateSections.filter((s) => s.id !== sectionId),
        })),
      clearSetMeta: () => set({ setMeta: { ...DEFAULT_SET_META } }),

      // Persisted settings
      // displayMode もソートの制約 (Albums はアルバム粒度のみ／手動順は List 専用) に
      // 効くので、切り替えのたびに resyncSort でミラーを引き直す。
      setDisplayMode: (mode) =>
        set((state) => {
          const next = { ...state, displayMode: mode };
          return { displayMode: mode, ...resyncSort(next) };
        }),
      setFields: (fields) => set({ fields }),
      toggleField: (key) =>
        set((state) => ({
          fields: state.fields.includes(key)
            ? state.fields.filter((k) => k !== key)
            : [...state.fields, key],
        })),
      reorderFields: (from, to) =>
        set((state) => {
          if (from === to) return {};
          const next = [...state.fields];
          const [m] = next.splice(from, 1);
          next.splice(to, 0, m);
          return { fields: next };
        }),
      setFieldWidth: (key, width) =>
        set((state) => ({ fieldWidths: { ...state.fieldWidths, [key]: width } })),
      setNameColWidth: (nameColWidth) => set({ nameColWidth }),
      setRightRailVisible: (rightRailVisible) => set({ rightRailVisible }),
      toggleRightRail: () =>
        set((state) => ({ rightRailVisible: !state.rightRailVisible })),
      setRightRailWidth: (width) =>
        set({ rightRailWidth: clampRailWidthToViewport(width) }),
      setRailSplit: (railSplit) => set({ railSplit }),
      setSetToolsOpen: (setToolsOpen) => set({ setToolsOpen }),
      setShowRemainingTime: (showRemainingTime) => set({ showRemainingTime }),
      setKeyNotation: (keyNotation) => set({ keyNotation }),
      toggleRemainingTime: () =>
        set((state) => ({ showRemainingTime: !state.showRemainingTime })),
      setRowH: (rowH) => set({ rowH }),
      setCoverSize: (coverSize) => set({ coverSize }),
      resetColumns: () =>
        set({ fields: DEFAULT_FIELDS, fieldWidths: {}, rowH: 40, coverSize: 20 }),
      // 以下はすべて現在スコープの sortByScope エントリを書き換える (#160)。
      setSortField: (field) =>
        set((state) => writeSort(state, { field, order: state.sortOrder })),
      setSortOrder: (order) =>
        set((state) => writeSort(state, { field: state.sortField, order })),
      toggleSort: (field) =>
        set((state) =>
          writeSort(
            state,
            state.sortField === field
              ? { field, order: state.sortOrder === "asc" ? "desc" : "asc" }
              : { field, order: "asc" },
          ),
        ),
      setSort: (field, order) => set((state) => writeSort(state, { field, order })),
      setVolume: (volume) => set({ volume }),
      setShuffle: (shuffle) => set({ shuffle }),
      setRepeat: (repeat) => set({ repeat }),
      setReplayGain: (replayGain) => set({ replayGain }),
      pushRecentPlaylist: (id) =>
        set((state) => ({
          recentPlaylistIds: [
            id,
            ...state.recentPlaylistIds.filter((p) => p !== id),
          ].slice(0, MAX_RECENT_PLAYLISTS),
        })),
      toggleFolder: (id) =>
        set((state) => ({
          collapsedFolders: state.collapsedFolders.includes(id)
            ? state.collapsedFolders.filter((f) => f !== id)
            : [...state.collapsedFolders, id],
        })),
      setAutoExport: (autoExportEnabled, autoExportPath) =>
        set({ autoExportEnabled, autoExportPath }),
      setAutoBackupEnabled: (autoBackupEnabled) => set({ autoBackupEnabled }),
      setSnapshot: (snapshotEnabled, snapshotPath) => set({ snapshotEnabled, snapshotPath }),
      setSnapshotSync: (snapshotSync) => set({ snapshotSync }),
      setRipSoundEnabled: (ripSoundEnabled) => set({ ripSoundEnabled }),
      setRipFormat: (ripFormat) => set({ ripFormat }),
      setConvertOriginal: (convertOriginal) => set({ convertOriginal }),
      setRipOutputDir: (ripOutputDir) => set({ ripOutputDir }),
      setRipDevice: (ripDevice) => set({ ripDevice }),
      setLastSyncDestRoot: (lastSyncDestRoot) => set({ lastSyncDestRoot }),
      setUsbExportSettings: (patch) =>
        set((state) => ({ usbExport: { ...state.usbExport, ...patch } })),
      setUsbExportStatus: (s) =>
        set((state) => ({
          usbExportStatus: typeof s === "function" ? s(state.usbExportStatus) : s,
        })),
      setUsbExportLastOptions: (usbExportLastOptions) => set({ usbExportLastOptions }),

      setAnalyses: (list) =>
        set({ analysisByTrack: new Map(list.map((a) => [a.trackId, a])) }),
      patchAnalyses: (trackIds, fresh) =>
        set((state) => ({
          analysisByTrack: patchAnalysisMap(state.analysisByTrack, trackIds, fresh),
        })),
      setAnalysisActive: (v) => set({ analysisActive: v }),
      setRipStatus: (s) => set({ ripStatus: s }),
      appendRipLog: (line) =>
        set((state) => {
          if (!state.ripStatus) return {};
          return { ripStatus: { ...state.ripStatus, log: [...state.ripStatus.log, line] } };
        }),
      clearRipStatus: () => set({ ripStatus: null }),
      // 既定ではタブを切り替えない (#151)。Similar タブのインジケータで示す。
      // focus: true は「Find similar」など、そこへ行きたいことが明らかな操作だけ。
      setSimilarBase: (trackId, opts) =>
        set(
          trackId != null
            ? opts?.focus
              ? { similarBaseTrackId: trackId, railTab: "similar" as const }
              : { similarBaseTrackId: trackId }
            : { similarBaseTrackId: null },
        ),
      setSimilarFilters: (patch) =>
        set((state) => ({ similarFilters: { ...state.similarFilters, ...patch } })),
      setPendingUpdate: (pendingUpdate) => set({ pendingUpdate }),

      setAuditionMode: (auditionMode) => set({ auditionMode }),
      enterPreview: (previewReturn) =>
        set({ previewActive: true, previewReturn }),
      exitPreviewSession: () =>
        set({ previewActive: false, previewReturn: null }),

      setCastStatus: (castStatus) => set({ castStatus }),
      setCastDevices: (castDevices) => set({ castDevices }),

      setTriageMode: (triageMode) => set({ triageMode }),
      setTriageIndex: (triageIndex) => set({ triageIndex }),
      setInboxCount: (inboxCount) => set({ inboxCount }),
      enterTriage: (startIndex = 0) =>
        set({ triageMode: true, triageIndex: Math.max(0, startIndex) }),
      exitTriage: () => set({ triageMode: false, triageIndex: 0 }),

      pushToast: (kind, message, durationMs = 3200) => {
        const id = ++toastSeq;
        set((state) => ({
          toasts: [...state.toasts, { id, kind, message, durationMs }],
        }));
        return id;
      },
      upsertToast: (kind, message, options = {}) => {
        const id = ++toastSeq;
        const toast: Toast = {
          id,
          kind,
          message,
          durationMs: options.durationMs ?? 3200,
          key: options.key,
          action: options.action,
          group: options.group,
          groupKind: options.groupKind,
          groupMax: options.groupMax,
        };
        set((state) => ({ toasts: upsertToastList(state.toasts, toast) }));
        return id;
      },
      dismissToast: (id) =>
        set((state) => ({ toasts: state.toasts.filter((t) => t.id !== id) })),
      dismissToastByKey: (key) =>
        set((state) => ({ toasts: state.toasts.filter((t) => t.key !== key) })),
      openActivity: (focusId = null, conflict = null) =>
        set({ activityOpen: true, activityFocusId: focusId, activityFocusConflict: conflict }),
      closeActivity: () =>
        set({ activityOpen: false, activityFocusId: null, activityFocusConflict: null }),
      bumpArtworkEpoch: () => set((s) => ({ artworkEpoch: s.artworkEpoch + 1 })),
    }),
    {
      name: "itunes-viewer-settings",
      // 永続化対象が変わっていない set() (再生位置の更新など) では書き込まない (#293)。
      storage: skipUnchangedStorage(createJSONStorage<PersistedSettings>(() => localStorage)!),
      version: 26,
      partialize: (state) =>
        ({
          fields: state.fields,
          fieldWidths: state.fieldWidths,
          nameColWidth: state.nameColWidth,
          rightRailVisible: state.rightRailVisible,
          rightRailWidth: state.rightRailWidth,
          railSplit: state.railSplit,
          showRemainingTime: state.showRemainingTime,
          rowH: state.rowH,
          coverSize: state.coverSize,
          displayMode: state.displayMode,
          sortByScope: state.sortByScope,
          volume: state.volume,
          shuffle: state.shuffle,
          repeat: state.repeat,
          replayGain: state.replayGain,
          recentPlaylistIds: state.recentPlaylistIds,
          collapsedFolders: state.collapsedFolders,
          autoExportEnabled: state.autoExportEnabled,
          autoExportPath: state.autoExportPath,
          autoBackupEnabled: state.autoBackupEnabled,
          snapshotEnabled: state.snapshotEnabled,
          snapshotPath: state.snapshotPath,
          snapshotSync: state.snapshotSync,
          ripFormat: state.ripFormat,
          ripOutputDir: state.ripOutputDir,
          ripDevice: state.ripDevice,
          convertOriginal: state.convertOriginal,
          lastSyncDestRoot: state.lastSyncDestRoot,
          similarFilters: state.similarFilters,
          viewMode: state.viewMode,
          selectedPlaylistId: state.selectedPlaylistId,
          filterTags: state.filterTags,
          setToolsOpen: state.setToolsOpen,
          keyNotation: state.keyNotation,
          ripSoundEnabled: state.ripSoundEnabled,
          usbExport: state.usbExport,
        }) satisfies PersistedSettings,
      // v1(visibleColumns) からの移行: 旧キーは破棄してデフォルトに倒す。
      // v3: recentPlaylistIds を追加（旧データには無いので配列で補完）。
      migrate: (persisted, version) => {
        if (version < 2 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          delete p.visibleColumns;
          if (!Array.isArray(p.fields)) p.fields = DEFAULT_FIELDS;
          if (typeof p.rowH !== "number") p.rowH = 40;
          if (typeof p.coverSize !== "number") p.coverSize = 20;
          if (p.displayMode !== "covers") p.displayMode = "list";
        }
        if (version < 3 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (!Array.isArray(p.recentPlaylistIds)) p.recentPlaylistIds = [];
        }
        if (version < 5 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (!Array.isArray(p.collapsedFolders)) p.collapsedFolders = [];
        }
        if (version < 6 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.autoExportEnabled !== "boolean") p.autoExportEnabled = false;
          if (typeof p.autoExportPath !== "string") p.autoExportPath = null;
        }
        // v7: 列幅(fieldWidths) と 右ペイン表示(rightRailVisible) を追加。
        // 旧データには無いので空オブジェクト / true で補完する。
        if (version < 7 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.fieldWidths !== "object" || p.fieldWidths === null) {
            p.fieldWidths = {};
          }
          if (typeof p.rightRailVisible !== "boolean") p.rightRailVisible = true;
        }
        // v8: 曲名列幅(nameColWidth) と 残り時間表示(showRemainingTime) を追加。
        // 旧データには無いので null / false で補完する。
        if (version < 8 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.nameColWidth !== "number") p.nameColWidth = null;
          if (typeof p.showRemainingTime !== "boolean") p.showRemainingTime = false;
        }
        // v9: ripFormat と ripOutputDir を追加。
        if (version < 9 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.ripFormat !== "string") p.ripFormat = "alac";
          if (p.ripOutputDir === undefined) p.ripOutputDir = null;
        }
        // v10: DisplayMode "covers" を廃止。旧 "covers" は "albums" に統合し、
        // 不正値は "list" に倒す。さらに Albums モードのソートをアルバム粒度に正規化する。
        if (version < 10 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (p.displayMode === "covers") p.displayMode = "albums";
          else if (
            p.displayMode !== "list" &&
            p.displayMode !== "albums" &&
            p.displayMode !== "tracks"
          ) {
            p.displayMode = "list";
          }
          if (
            p.displayMode === "albums" &&
            !ALBUM_SORT_FIELDS.includes(p.sortField as SortField)
          ) {
            p.sortField = "albumArtist";
            p.sortOrder = "asc";
          }
        }
        // v11: サーバー取り寄せの前回保存先を追加。
        if (version < 11 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (p.lastSyncDestRoot === undefined) p.lastSyncDestRoot = null;
        }
        // v12: 選曲ワークベンチ — 右ペイン幅と Crate/Similar 分割表示。
        if (version < 12 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.rightRailWidth !== "number") {
            p.rightRailWidth = RIGHT_RAIL_WIDTH_DEFAULT;
          } else {
            p.rightRailWidth = clampRightRailWidth(p.rightRailWidth as number);
          }
          if (typeof p.railSplit !== "boolean") p.railSplit = false;
        }
        // v13: Audition モード設定。
        // v14 で永続化をやめたため、ここでは何もしない（下の v14 で破棄する）。
        // v14: Audition モードは永続化しない (#150)。旧データのキーを破棄して
        // 起動ごとに OFF から始める。
        if (version < 14 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          delete p.auditionMode;
        }
        // v15: Similar タブの絞り込み条件を永続化 (#151)。旧データには無いので既定で補完。
        if (version < 15 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          const f = p.similarFilters;
          p.similarFilters = {
            ...DEFAULT_SIMILAR_FILTERS,
            ...(typeof f === "object" && f !== null ? f : {}),
          };
        }
        // v16: library.db の自動バックアップ (#167)。既定 true (安全側)。
        if (version < 16 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.autoBackupEnabled !== "boolean") p.autoBackupEnabled = true;
        }
        // v17 (#160): 表示状態 (viewMode / selectedPlaylistId / filterTags / Set tools 開閉) を
        // 永続化。加えて単一の sortField/sortOrder をスコープ別の sortByScope へ移行し、
        // 旧値は "library" スコープの既定として引き継ぐ（"playlistOrder" は疑似フィールドなので
        // 旧データには存在しない）。
        if (version < 17 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.viewMode !== "string") p.viewMode = "library";
          if (
            p.selectedPlaylistId !== null &&
            typeof p.selectedPlaylistId !== "number"
          ) {
            p.selectedPlaylistId = null;
          }
          if (!Array.isArray(p.filterTags)) p.filterTags = [];
          if (typeof p.setToolsOpen !== "boolean") p.setToolsOpen = false;
          if (typeof p.sortByScope !== "object" || p.sortByScope === null) {
            const field =
              typeof p.sortField === "string" ? (p.sortField as SortField) : "name";
            const order = p.sortOrder === "desc" ? "desc" : "asc";
            p.sortByScope = { library: { field, order } } satisfies SortByScope;
          }
          delete p.sortField;
          delete p.sortOrder;
        }
        // v18 (#155): Artists ビュー専用のソート (trackCount / albumCount) を追加。
        // artists 以外のスコープにこの値が入っていると、そのビューでは効かないソートに
        // なるのでエントリごと捨てる (defaultSortForScope が既定を返す)。
        if (version < 18 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          const map = p.sortByScope;
          if (typeof map === "object" && map !== null) {
            const scopes = map as Record<string, { field?: unknown } | null>;
            for (const [key, entry] of Object.entries(scopes)) {
              if (key === "artists") continue;
              if (ARTIST_ONLY_SORT_FIELDS.includes(entry?.field as SortField)) {
                delete scopes[key];
              }
            }
          }
        }
        // v19 (#172): Key 表示表記。旧データには無いので従来どおり Camelot で補完。
        if (version < 19 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (!isKeyNotation(p.keyNotation)) p.keyNotation = "camelot";
        }
        // v20: CD 取り込み完了音。旧データには無いので既定 ON で補完。
        if (version < 20 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.ripSoundEnabled !== "boolean") p.ripSoundEnabled = true;
        }
        // v21: 最後に使った CD ドライブ。旧データには無いので null (自動検出) で補完。
        if (version < 21 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.ripDevice !== "string") p.ripDevice = null;
        }
        // v22: USB 書き出し (rbx-cli) のダイアログ設定。旧データには無いので既定で補完し、
        // 型の合わない値は既定に倒す。
        if (version < 22 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          const u = (typeof p.usbExport === "object" && p.usbExport !== null
            ? p.usbExport
            : {}) as Record<string, unknown>;
          const d = DEFAULT_USB_EXPORT_SETTINGS;
          p.usbExport = {
            lastDestination:
              typeof u.lastDestination === "string" ? u.lastDestination : d.lastDestination,
            useTraktor: typeof u.useTraktor === "boolean" ? u.useTraktor : d.useTraktor,
            artwork: typeof u.artwork === "boolean" ? u.artwork : d.artwork,
            prune: typeof u.prune === "boolean" ? u.prune : d.prune,
            deviceName: typeof u.deviceName === "string" ? u.deviceName : d.deviceName,
            mp3OffsetMs:
              typeof u.mp3OffsetMs === "number" && Number.isFinite(u.mp3OffsetMs)
                ? u.mp3OffsetMs
                : d.mp3OffsetMs,
          } satisfies Omit<
            UsbExportSettings,
            "keepDeviceChanges" | "targetPlayer" | "targetPlayerByDevice"
          >;
        }
        // v23: USB 書き出しの「CDJ で変更したキュー/グリッドを優先する」。既定 false で補完。
        if (version < 23 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.usbExport === "object" && p.usbExport !== null) {
            const u = p.usbExport as Record<string, unknown>;
            if (typeof u.keepDeviceChanges !== "boolean") u.keepDeviceChanges = false;
          }
        }
        // v24: List ビューに Artist 列を追加。既定の列のままの利用者だけ新しい既定
        // (Artist 列入り) へ移行し、列をカスタマイズ済みの利用者はそのままにする。
        if (version < 24 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          const f = p.fields;
          if (
            Array.isArray(f) &&
            f.length === LEGACY_DEFAULT_FIELDS_V23.length &&
            f.every((k, i) => k === LEGACY_DEFAULT_FIELDS_V23[i])
          ) {
            p.fields = DEFAULT_FIELDS;
          }
        }
        // v25 (#274): ライブラリのテキストスナップショット。既定はオフ・出力先なし・同期なし。
        if (version < 25 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.snapshotEnabled !== "boolean") p.snapshotEnabled = false;
          if (typeof p.snapshotPath !== "string") p.snapshotPath = null;
          if (p.snapshotSync !== "none" && p.snapshotSync !== "git") p.snapshotSync = "none";
        }
        // v26 (#283): USB 書き出しの対象のプレーヤー。既定は最近の機種 (変換しない)、USB ごとの記録は空。
        if (version < 26 && persisted && typeof persisted === "object") {
          const p = persisted as Record<string, unknown>;
          if (typeof p.usbExport === "object" && p.usbExport !== null) {
            const u = p.usbExport as Record<string, unknown>;
            if (u.targetPlayer !== "modern" && u.targetPlayer !== "legacy") u.targetPlayer = "modern";
            const byDevice = u.targetPlayerByDevice;
            u.targetPlayerByDevice =
              typeof byDevice === "object" && byDevice !== null && !Array.isArray(byDevice)
                ? Object.fromEntries(
                    Object.entries(byDevice).filter(([, v]) => v === "modern" || v === "legacy"),
                  )
                : {};
          }
        }
        return persisted as PersistedSettings;
      },
    },
  ),
);

// 起動時、永続復元された viewMode/selectedPlaylistId/sortByScope に合わせて
// sortField/sortOrder ミラーを引き直す（#160）。create() 完了時点で localStorage
// からの同期ハイドレーションは済んでいるので、ここで一度呼べば起動直後の状態になる。
// （選択中プレイリストの isSmart/isFolder が要る場合は setPlaylists 側でも再計算する。）
if (typeof window !== "undefined") {
  const st = useStore.getState();
  const resolved = resolveSort(st);
  if (resolved.field !== st.sortField || resolved.order !== st.sortOrder) {
    useStore.setState({ sortField: resolved.field, sortOrder: resolved.order });
  }
}

// 右ペイン幅をウィンドウ幅でクランプする（#146）。
// - 起動時（永続化設定のハイドレーション直後）に一度実行。
// - window resize のたびに rAF で間引きながら再実行。
// センターペインが極端に狭い状態で開かれる/リサイズされることを防ぐ。
if (typeof window !== "undefined") {
  const syncRailWidthToViewport = () => {
    const { rightRailWidth } = useStore.getState();
    const clamped = clampRailWidthToViewport(rightRailWidth, window.innerWidth);
    if (clamped !== rightRailWidth) {
      useStore.setState({ rightRailWidth: clamped });
    }
  };
  // create() 完了時点で localStorage からの同期ハイドレーションは済んでいるため、
  // ここで一度呼べば「マウント時」のクランプになる。
  syncRailWidthToViewport();

  let resizeRaf: number | null = null;
  window.addEventListener("resize", () => {
    if (resizeRaf != null) return;
    resizeRaf = window.requestAnimationFrame(() => {
      resizeRaf = null;
      syncRailWidthToViewport();
    });
  });
}

// Set Workspace を localStorage へ同期（crate trackIds + meta/anchors/sections）。
useStore.subscribe((state, prev) => {
  // 再水和完了前は書かない（空 crate のまま persist して trackIds を消すレースを防ぐ）
  if (!setWorkspaceHydrationDone) return;
  if (
    state.crate === prev.crate &&
    state.setMeta === prev.setMeta &&
    state.crateAnchors === prev.crateAnchors &&
    state.crateSections === prev.crateSections
  ) {
    return;
  }
  persistSetWorkspaceSlice(state);
});
