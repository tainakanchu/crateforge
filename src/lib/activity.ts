// 操作履歴 (Activity History + Undo, #126) の表示用整形。React / Tauri を読まない純粋ロジック。

import type {
  ActivityChange,
  ActivityKind,
  ActivityRecordedEvent,
  ActivitySource,
  ActivitySummary,
  UndoConflict,
  UndoResult,
} from "../types";
import { ratingToStars, starsText } from "./rating";

/** 一覧を 1 回に読む件数 (「さらに表示」1 回ぶん)。 */
export const ACTIVITY_PAGE_SIZE = 50;
/** `list_activity` が 1 回に返す最大件数 (バックエンドの上限と同じ)。 */
export const ACTIVITY_LIST_MAX = 200;
/** 「元に戻す」付きトーストの表示時間 (通常の 3.2 秒より長め)。 */
export const ACTIVITY_TOAST_MS = 8000;
/** 操作の記録のトーストを同時に出す上限。超えたら古いものから消す。 */
export const ACTIVITY_TOAST_MAX = 3;
/** 操作の記録のトーストの group (上限・同じ種類の置き換えの単位)。 */
export const ACTIVITY_TOAST_GROUP = "activity";
/** 展開した行で最初に見せる変更の件数。残りは「他 N 件」。 */
export const ACTIVITY_CHANGES_PREVIEW = 20;

/** 空の値の表示。 */
export const EMPTY_VALUE = "—";

/** 記録ごとのトーストの key (同じ記録の再送 = group 合流は置き換える)。 */
export function activityToastKey(id: number): string {
  return `activity:${id}`;
}

/** `activity-recorded` でトーストを出すか。このアプリ (desktop) の操作だけ (API 経由は出さない)。 */
export function shouldToastActivity(event: Pick<ActivityRecordedEvent, "source">): boolean {
  return event.source === "desktop";
}

/**
 * 記録のトーストの出し方。戻せる記録は「{要約} [元に戻す]」、戻せない記録 (5000 件超・アートワークなど) と
 * 記録に失敗したとき (id 0) は要約だけの成功トースト。group 合流で戻せなくなったら同じトーストを置き換える。
 */
export function activityToastView(
  event: Pick<ActivityRecordedEvent, "id" | "undoable" | "kind">,
): {
  kind: "info" | "success";
  withUndo: boolean;
  key: string | undefined;
  /** 同じ group の直前のトーストが同じ種類なら置き換える (評価を続けて変えても 1 枚)。 */
  groupKind: string;
} {
  const withUndo = event.undoable && event.id > 0;
  return {
    kind: withUndo ? "info" : "success",
    withUndo,
    key: event.id > 0 ? activityToastKey(event.id) : undefined,
    groupKind: event.kind,
  };
}

/** 取り消しの記録か (取り消した側が結果を知らせるので、記録のトーストは出さない)。 */
export function isUndoRecord(event: Pick<ActivityRecordedEvent, "kind">): boolean {
  return event.kind === "undo";
}

/**
 * 解析結果マップを引き直す曲。取り消しで Key の上書きが戻った曲だけ (それ以外は空 = 引き直さない)。
 */
export function analysisRefreshIds(
  event: Pick<ActivityRecordedEvent, "kind" | "analysisTrackIds">,
): number[] {
  if (!isUndoRecord(event)) return [];
  return event.analysisTrackIds ?? [];
}

const FIELD_LABELS: Record<string, string> = {
  name: "曲名",
  artist: "アーティスト",
  albumArtist: "アルバムアーティスト",
  composer: "作曲者",
  album: "アルバム",
  genre: "ジャンル",
  comments: "コメント",
  sortName: "曲名の読み",
  sortArtist: "アーティストの読み",
  sortAlbum: "アルバムの読み",
  sortAlbumArtist: "アルバムアーティストの読み",
  year: "年",
  bpm: "BPM",
  rating: "評価",
  trackNumber: "曲番号",
  trackCount: "全曲数",
  discNumber: "ディスク番号",
  discCount: "全ディスク数",
  compilation: "コンピレーション",
  disabled: "無効",
  playCount: "再生回数",
  skipCount: "スキップ回数",
  keyCamelotUser: "キー",
  tag: "タグ",
  playlistTracks: "曲",
  playlistName: "名前",
  playlistCreated: "作成",
  playlistDeleted: "削除",
  smartCriteria: "条件",
  artwork: "アートワーク",
  location: "場所",
  deleted: "ファイルごと削除",
  removed: "ライブラリから削除",
  evicted: "退避",
  pushed: "母艦へ送信",
  analysisPushed: "解析を母艦へ送信",
};

/** 母艦へ送った項目 (writeback の push) の field の接頭辞。 */
const MASTER_PREFIX = "master:";

/** 項目名の短い日本語ラベル。母艦へ送った項目は「母艦の…」。知らない項目はそのまま。 */
export function activityFieldLabel(field: string): string {
  if (field.startsWith(MASTER_PREFIX)) {
    return `母艦の${activityFieldLabel(field.slice(MASTER_PREFIX.length))}`;
  }
  return FIELD_LABELS[field] ?? field;
}

/** change の before / after (や衝突の値) の表示文字列。null・空文字は「—」。 */
export function formatActivityValue(rawField: string, value: unknown): string {
  const field = rawField.startsWith(MASTER_PREFIX) ? rawField.slice(MASTER_PREFIX.length) : rawField;
  if (value === null || value === undefined) return EMPTY_VALUE;
  if (typeof value === "string") return value.trim() === "" ? EMPTY_VALUE : value;
  if (typeof value === "boolean") {
    if (field === "tag") return value ? "あり" : "なし";
    return value ? "オン" : "オフ";
  }
  if (typeof value === "number") {
    if (!Number.isFinite(value)) return EMPTY_VALUE;
    switch (field) {
      case "rating":
        return starsText(ratingToStars(value)) || EMPTY_VALUE;
      case "playlistTracks":
        return `${value} 曲`;
      case "smartCriteria":
        return `${value} 条件`;
      default:
        return String(value);
    }
  }
  try {
    return JSON.stringify(value);
  } catch {
    return String(value);
  }
}

/** 値が無い項目 (アートワークなど、何が変わったかだけ記録する項目)。矢印を出さない。 */
function isValuelessChange(change: Pick<ActivityChange, "before" | "after">): boolean {
  return (
    (change.before === null || change.before === undefined) &&
    (change.after === null || change.after === undefined)
  );
}

/** 「対象 · 項目」の部分。 */
export function activityChangeHead(change: Pick<ActivityChange, "target" | "field">): string {
  const label = activityFieldLabel(change.field);
  return change.target ? `${change.target} · ${label}` : label;
}

/** 「before → after」の部分。値の無い変更は空文字。 */
export function activityChangeValues(change: ActivityChange): string {
  if (isValuelessChange(change)) return "";
  return `${formatActivityValue(change.field, change.before)} → ${formatActivityValue(change.field, change.after)}`;
}

/** 1 件の変更を「対象 · 項目: before → after」の 1 行に。 */
export function formatActivityChange(change: ActivityChange): string {
  const values = activityChangeValues(change);
  const head = activityChangeHead(change);
  return values ? `${head}: ${values}` : head;
}

/** 変更の先頭 limit 件と残りの件数。 */
export function previewChanges<T>(
  changes: readonly T[],
  limit = ACTIVITY_CHANGES_PREVIEW,
): { shown: T[]; rest: number } {
  const n = Math.max(0, limit);
  return { shown: changes.slice(0, n), rest: Math.max(0, changes.length - n) };
}

/** 「他 N 件」。残りが無ければ空文字。 */
export function moreChangesLabel(rest: number): string {
  return rest > 0 ? `他 ${rest} 件` : "";
}

/** 曲単位で数える種類。 */
const TRACK_KINDS = new Set<string>([
  "track_edit",
  "rating",
  "genre_tags",
  "tags",
  "artwork",
  "playlist_tracks",
  "track_location",
  "track_delete",
  "sync_push",
  "sync_push_analysis",
  "sync_evict",
]);

/** 件数の表示 (曲の操作は「N 曲」、それ以外は「N 件」)。0 件・曲以外の 1 件は出さない (null)。 */
export function formatItemCount(kind: ActivityKind, itemCount: number): string | null {
  if (!Number.isFinite(itemCount) || itemCount <= 0) return null;
  if (TRACK_KINDS.has(kind)) return `${itemCount} 曲`;
  return itemCount > 1 ? `${itemCount} 件` : null;
}

/** 出所のバッジ文言。 */
export function activitySourceLabel(source: ActivitySource): string {
  if (source === "api") return "API";
  if (source === "sync") return "同期";
  return "デスクトップ";
}

/** 行の右端に出すもの: Undo ボタン / 戻せません (理由はツールチップ) / 取り消し済み。 */
export type UndoView =
  | { kind: "button"; label: string }
  | { kind: "unavailable"; label: string; title: string | null }
  | { kind: "undone"; label: string; title: string | null };

export function undoStateView(
  activity: Pick<ActivitySummary, "undoState" | "undoReason" | "undoneAt">,
  now: number = Date.now(),
): UndoView {
  switch (activity.undoState) {
    case "available":
      return { kind: "button", label: "元に戻す" };
    case "undone":
      return {
        kind: "undone",
        label: "取り消し済み",
        title: activity.undoneAt ? formatActivityTime(activity.undoneAt, now) : null,
      };
    default:
      return {
        kind: "unavailable",
        label: "戻せません",
        title: activity.undoReason?.trim() || null,
      };
  }
}

/** 記録時刻の相対表記 ("たった今" / "3分前" / "2時間前" / "5日前")。30 日以上前・読めない値は日付。 */
export function formatActivityTime(iso: string, now: number = Date.now()): string {
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return iso;
  const sec = Math.max(0, Math.floor((now - t) / 1000));
  if (sec < 60) return "たった今";
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min}分前`;
  const hr = Math.floor(min / 60);
  if (hr < 24) return `${hr}時間前`;
  const day = Math.floor(hr / 24);
  if (day < 30) return `${day}日前`;
  const d = new Date(t);
  return `${d.getFullYear()}/${d.getMonth() + 1}/${d.getDate()}`;
}

/** ツールチップ用の絶対時刻 (ローカル時刻、秒まで)。 */
export function formatActivityTimestamp(iso: string): string {
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return iso;
  const d = new Date(t);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}/${p(d.getMonth() + 1)}/${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

/** 衝突 1 件の表示用の値。 */
export interface ConflictView {
  head: string;
  expected: string;
  current: string;
}

/** 衝突の理由ごとの「現在」の表示 (値そのものを出す changed 以外)。 */
const CONFLICT_CURRENT: Partial<Record<UndoConflict["reason"], string>> = {
  missing: "削除済み",
  occupied: "別のファイルあり",
  modified: "ファイルが変更済み",
  sent: "母艦へ送信済み",
};

export function conflictView(conflict: UndoConflict): ConflictView {
  return {
    head: activityChangeHead(conflict),
    expected: formatActivityValue(conflict.field, conflict.expected),
    current: CONFLICT_CURRENT[conflict.reason] ?? formatActivityValue(conflict.field, conflict.current),
  };
}

/** 衝突 1 件を 1 行に (「対象 · 項目: 記録時 X / 現在 Y」)。 */
export function formatConflict(conflict: UndoConflict): string {
  const v = conflictView(conflict);
  return `${v.head}: 記録時 ${v.expected} / 現在 ${v.current}`;
}

/** 「衝突しない分だけ戻す」を出すか。 */
export function canPartialUndo(result: UndoResult): boolean {
  return result.status === "conflict" && result.revertable > 0;
}

/** 取り消しの結果のトースト文言。 */
export function undoResultMessage(result: UndoResult): string {
  if (result.status === "conflict") return "変更があるため戻せません";
  if (result.skipped > 0) return `元に戻しました（${result.skipped} 件はそのまま）`;
  return "元に戻しました";
}

/** 「元に戻す」コマンドが使う操作 (DI。テストでは偽物を渡す)。 */
export interface UndoLatestDeps {
  /**
   * desktop の戻せる最新の記録 (バックエンドで探す。一覧の 1 ページに限らない)。
   * `exclude` の記録 (今も衝突している記録) は飛ばす。
   */
  latestUndoable: (exclude: number[]) => Promise<ActivitySummary | null>;
  undoActivity: (id: number) => Promise<UndoResult>;
  notify: (kind: "success" | "error" | "info", message: string) => void;
  /** 衝突したとき、その記録を開いて衝突一覧を見せる。 */
  openActivity: (id: number, conflict: Extract<UndoResult, { status: "conflict" }>) => void;
}

/**
 * 操作履歴に記録されなかった (変更が無かった) 操作の成功の文言。記録されたときは記録のトーストが
 * 知らせるので null。
 */
export function relocateFallbackToast(result: { name: string | null; recorded: boolean }): string | null {
  if (result.recorded) return null;
  return `「${result.name || "(unknown)"}」のファイルの場所を更新しました`;
}

/** 曲の削除で 1 曲も消えなかった (既に無かった) とき、記録のトーストの代わりに出す文言。 */
export function deleteFallbackToast(removedCount: number): string | null {
  return removedCount > 0 ? null : "選んだ曲は既にライブラリにありません";
}

/** 戻せる操作が無いときの文言。 */
export const NOTHING_TO_UNDO = "戻せる操作がありません";

/** 1 回の「元に戻す」で、衝突した記録を飛ばして遡る上限 (念のため)。 */
const MAX_SKIPPED_CONFLICTS = 50;

/**
 * 「元に戻す」(コマンド / Ctrl+Z) の実行役。状態 (実行中か・衝突した記録) を持つので、
 * アプリでは 1 つ ([`undoLatestActivity`]) を使い、テストは作り直す。
 */
export function createUndoLatest() {
  let inFlight = false;
  /** 衝突を見せた記録。もう一度衝突したら黙って飛ばし、その前の記録を戻す。 */
  const conflicted = new Set<number>();

  /**
   * 直近の戻せる操作を取り消す。衝突なら何もせず操作履歴を開いて衝突を見せる (トーストの「元に戻す」と同じ)。
   * 前に衝突を見せた記録は、もう一度取り消してみて (衝突なら何も書かれない) 戻ればそれで終わり、
   * また衝突すれば飛ばしてその前の記録を戻す (衝突で止まり続けない・解消した記録は順番どおり戻す)。
   * 取り消しの途中にもう一度呼ばれたら何もしない (Ctrl+Z の連打で 2 件続けて戻さない)。戻したら true。
   */
  async function run(deps: UndoLatestDeps): Promise<boolean> {
    if (inFlight) return false;
    inFlight = true;
    try {
      const skip: number[] = [];
      for (let n = 0; n <= MAX_SKIPPED_CONFLICTS; n++) {
        let latest: ActivitySummary | null;
        try {
          latest = await deps.latestUndoable(skip);
        } catch (err) {
          deps.notify("error", `元に戻せませんでした: ${err}`);
          return false;
        }
        if (!latest || latest.source !== "desktop" || latest.undoState !== "available") break;
        let result: UndoResult;
        try {
          result = await deps.undoActivity(latest.id);
        } catch (err) {
          deps.notify("error", `元に戻せませんでした: ${err}`);
          return false;
        }
        if (result.status === "undone") {
          conflicted.delete(latest.id);
          const msg = undoResultMessage(result);
          deps.notify("success", latest.summary ? `${msg}: ${latest.summary}` : msg);
          return true;
        }
        if (conflicted.has(latest.id)) {
          skip.push(latest.id);
          continue;
        }
        // 衝突: 何もせず衝突一覧を見せる (戻せる分は履歴の「衝突しない分だけ戻す」で)。
        conflicted.add(latest.id);
        deps.openActivity(latest.id, result);
        return false;
      }
      deps.notify("info", NOTHING_TO_UNDO);
      return false;
    } finally {
      inFlight = false;
    }
  }

  return { run };
}

const sharedUndoLatest = createUndoLatest();

/** アプリの「元に戻す」(コマンド / Ctrl+Z)。 */
export function undoLatestActivity(deps: UndoLatestDeps): Promise<boolean> {
  return sharedUndoLatest.run(deps);
}

/** 「さらに表示」で読んだページを一覧の末尾に足す (id の重複は先にあるほうを残す)。 */
export function appendActivityPage(
  current: readonly ActivitySummary[],
  page: readonly ActivitySummary[],
): ActivitySummary[] {
  const seen = new Set(current.map((a) => a.id));
  const next = [...current];
  for (const a of page) {
    if (seen.has(a.id)) continue;
    seen.add(a.id);
    next.push(a);
  }
  return next;
}

/** 次のページの beforeId (一覧の最後の id)。空なら undefined。 */
export function nextBeforeId(list: readonly Pick<ActivitySummary, "id">[]): number | undefined {
  return list.length > 0 ? list[list.length - 1].id : undefined;
}

/**
 * 新しい順に `count` 件 (最低 1 ページ) を読み直す。`list_activity` は 1 回 200 件までなので、
 * 「さらに表示」で 200 件を超えて読んでいても 200 件ずつ続けて読み、表示中の件数を減らさない。
 * `hasMore` は続きがあるか (最後のページが満杯だった)。
 */
export async function listNewestActivity(
  count: number,
  fetchPage: (limit: number, beforeId?: number) => Promise<ActivitySummary[]>,
): Promise<{ list: ActivitySummary[]; hasMore: boolean }> {
  const want = Math.max(ACTIVITY_PAGE_SIZE, count);
  let list: ActivitySummary[] = [];
  let beforeId: number | undefined;
  while (list.length < want) {
    const limit = Math.min(ACTIVITY_LIST_MAX, want - list.length);
    const page = await fetchPage(limit, beforeId);
    list = appendActivityPage(list, page);
    if (page.length < limit) return { list, hasMore: false };
    beforeId = nextBeforeId(list);
  }
  return { list, hasMore: true };
}

/**
 * 読み直しで中身が変わった記録の id (合流で更新された・取り消し状態が変わった)。
 * 前の一覧に無かった記録は含めない (詳細をまだ読んでいない)。
 */
export function staleActivityIds(
  before: readonly ActivitySummary[],
  after: readonly ActivitySummary[],
): Set<number> {
  const prev = new Map(before.map((a) => [a.id, a]));
  const stale = new Set<number>();
  for (const a of after) {
    const p = prev.get(a.id);
    if (p && (p.updatedAt !== a.updatedAt || p.undoState !== a.undoState)) stale.add(a.id);
  }
  return stale;
}

/**
 * 読み直した一覧 `fresh` に、読み直しの間に「さらに表示」で足した古い行 (`current` のうち `fresh` の
 * 最後より古いもの) を残す。足した行があれば `hasMore` は undefined (「さらに表示」の状態はそのまま)。
 */
export function mergeReloadedActivity(
  fresh: readonly ActivitySummary[],
  freshHasMore: boolean,
  current: readonly ActivitySummary[],
): { list: ActivitySummary[]; hasMore: boolean | undefined } {
  const last = nextBeforeId(fresh);
  if (!freshHasMore || last === undefined) return { list: [...fresh], hasMore: freshHasMore };
  const tail = current.filter((a) => a.id < last);
  if (tail.length === 0) return { list: [...fresh], hasMore: freshHasMore };
  return { list: appendActivityPage(fresh, tail), hasMore: undefined };
}

/**
 * 一覧の記録 `id` を取り消したあとの一覧: 元の行は取り消し済みにしてその場に残し
 * (展開状態を保つ)、取り消しの記録を先頭に足す (読み直しで来る形と同じ)。
 */
export function markActivityUndone(
  items: readonly ActivitySummary[],
  id: number,
  undoRecord: ActivitySummary,
): ActivitySummary[] {
  const marked = items
    .filter((a) => a.id !== undoRecord.id)
    .map((a) =>
      a.id === id
        ? {
            ...a,
            undoState: "undone" as const,
            undoneAt: undoRecord.createdAt,
            undoActivityId: undoRecord.id,
          }
        : a,
    );
  return [undoRecord, ...marked];
}
