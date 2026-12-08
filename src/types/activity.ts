// 操作履歴 (Activity History + Undo, #126)。バックエンドの JSON は camelCase。

/**
 * 記録の出所。desktop = このアプリの操作、api = 内蔵 API (MCP / スクリプト) 経由、
 * sync = federation (母艦への書き戻し・送信・退避)。
 */
export type ActivitySource = "desktop" | "api" | "sync";

/** 取り消しの可否。available = 戻せる / unavailable = 戻せない種類・状態 / undone = 取り消し済み。 */
export type UndoState = "available" | "unavailable" | "undone";

/**
 * 記録の種類。`undo` は取り消し操作そのものの記録。
 * 未知の値が来ても壊れないよう string も受ける。
 */
export type ActivityKind =
  | "track_edit"
  | "rating"
  | "genre_tags"
  | "tags"
  | "playlist_tracks"
  | "playlist_rename"
  | "playlist_create"
  | "playlist_delete"
  | "playlist_folder_delete"
  | "smart_criteria"
  | "artwork"
  | "undo"
  | "track_location"
  | "track_delete"
  | "sync_writeback"
  | "sync_push"
  | "sync_push_analysis"
  | "sync_evict"
  | (string & {});

export interface ActivitySummary {
  id: number;
  /** ISO 8601 (UTC)。 */
  createdAt: string;
  updatedAt: string;
  source: ActivitySource;
  kind: ActivityKind;
  summary: string;
  itemCount: number;
  undoState: UndoState;
  /** 戻せない理由 (undoState が unavailable のとき)。 */
  undoReason: string | null;
  undoneAt: string | null;
  /** この記録を取り消した記録の id。 */
  undoActivityId: number | null;
  /** この記録が取り消した元の記録の id (kind = undo のとき)。 */
  undoOf: number | null;
}

/** 1 件の変更。target は曲名やプレイリスト名、field は項目名 (TrackEdit の camelCase など)。 */
export interface ActivityChange {
  target: string;
  field: string;
  before: unknown;
  after: unknown;
}

export interface ActivityDetail extends ActivitySummary {
  changes: ActivityChange[];
}

/** 取り消し時に、記録後に値が変わっていた (または対象が消えていた) 項目。 */
export interface UndoConflict {
  target: string;
  field: string;
  /** 記録時の変更後の値 (今もこの値なら戻せた)。 */
  expected: unknown;
  current: unknown;
  /**
   * changed = その後に変わった / missing = 対象が無い / occupied = 戻す先のパスに別のファイルがある /
   * modified = 移動後のファイルが変わった / sent = 母艦へ送信済み (戻さない)。
   */
  reason: "changed" | "missing" | "occupied" | "modified" | "sent";
}

export type UndoResult =
  | { status: "undone"; activity: ActivitySummary; reverted: number; skipped: number }
  | { status: "conflict"; conflicts: UndoConflict[]; revertable: number };

/** 衝突で戻せなかったときの結果。 */
export type UndoConflictResult = Extract<UndoResult, { status: "conflict" }>;

/** `activity-recorded` イベントの payload。group 合流時は同じ id で再送される。 */
export interface ActivityRecordedEvent {
  id: number;
  summary: string;
  undoable: boolean;
  source: ActivitySource;
  itemCount: number;
  kind: ActivityKind;
  /** 取り消しで Key の上書きが戻った曲 (解析結果マップを引き直す)。取り消し以外は空。 */
  analysisTrackIds?: number[];
}
