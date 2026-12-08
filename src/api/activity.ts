import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ActivityDetail,
  ActivityRecordedEvent,
  ActivitySummary,
  UndoResult,
} from "../types";

/** 操作履歴を新しい順に取得する。`beforeId` を渡すとその id より古いものだけ (ページング)。 */
export async function listActivity(limit?: number, beforeId?: number): Promise<ActivitySummary[]> {
  return invoke("list_activity", { limit, beforeId });
}

/** このアプリ (desktop) の戻せる最新の記録 (「元に戻す」コマンド用)。無ければ null。 */
export async function latestUndoableActivity(exclude: number[] = []): Promise<ActivitySummary | null> {
  return invoke("latest_undoable_activity", { exclude });
}

/** 1 件の詳細 (変更内容つき)。無ければ null。 */
export async function getActivity(id: number): Promise<ActivityDetail | null> {
  return invoke("get_activity", { id });
}

/**
 * 記録を取り消す。記録後に値が変わっていた項目があれば何もせず conflict を返す。
 * `partial` が true なら衝突しない分だけ戻す。見つからない・取り消し済み・戻せない種類は reject。
 */
export async function undoActivity(id: number, partial?: boolean): Promise<UndoResult> {
  return invoke("undo_activity", { id, partial });
}

/** 操作が記録されたとき (group 合流で同じ id のまま更新されたときも) に呼ばれる。 */
export function onActivityRecorded(
  cb: (event: ActivityRecordedEvent) => void,
): Promise<UnlistenFn> {
  return listen<ActivityRecordedEvent>("activity-recorded", (e) => cb(e.payload));
}

/**
 * 1 回の操作で複数のコマンドを呼ぶとき、履歴を 1 件にまとめるための group id。
 * 同じ値を渡したコマンド群はバックエンドで 1 件に合流する。
 */
export function newActivityGroup(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `g-${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
}
