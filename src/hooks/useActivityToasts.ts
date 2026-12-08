import * as activityApi from "../api/activity";
import * as analysisApi from "../api/analysis";
import { useStore } from "../store/useStore";
import {
  ACTIVITY_TOAST_GROUP,
  ACTIVITY_TOAST_MAX,
  ACTIVITY_TOAST_MS,
  activityToastKey,
  activityToastView,
  analysisRefreshIds,
  isUndoRecord,
  shouldToastActivity,
  undoResultMessage,
} from "../lib/activity";
import type { ActivityRecordedEvent } from "../types";
import { useTauriEvent } from "./useTauriEvent";

/** トーストの「元に戻す」から取り消す。衝突なら「詳細」で操作履歴を開く。 */
export async function undoFromToast(id: number): Promise<void> {
  const { pushToast, upsertToast, openActivity } = useStore.getState();
  try {
    const result = await activityApi.undoActivity(id);
    if (result.status === "undone") {
      pushToast("success", undoResultMessage(result));
      return;
    }
    upsertToast("error", undoResultMessage(result), {
      key: activityToastKey(id),
      group: ACTIVITY_TOAST_GROUP,
      groupMax: ACTIVITY_TOAST_MAX,
      durationMs: ACTIVITY_TOAST_MS,
      action: { label: "詳細", onClick: () => openActivity(id, result) },
    });
  } catch (err) {
    pushToast("error", `元に戻せませんでした: ${err}`);
  }
}

/**
 * 取り消しで Key の上書きが戻った曲だけ、解析結果マップ (Key の上書きを合成した実効キー) を
 * 引き直して差し替える (全曲を取り直さない。#294)。
 */
async function refreshAnalyses(trackIds: number[]): Promise<void> {
  if (trackIds.length === 0) return;
  try {
    const fresh = await analysisApi.getAnalysesForTracks(trackIds);
    useStore.getState().patchAnalyses(trackIds, fresh);
  } catch (err) {
    console.error("Failed to reload analyses:", err);
  }
}

/**
 * `activity-recorded` 1 件の処理 (useActivityToasts が購読して呼ぶ。テスト用に export)。
 * 取り消しの記録はトーストを出さず (取り消した側が結果を知らせる)、Key の上書きが戻った曲だけ
 * 解析結果を引き直す。それ以外は desktop の記録だけトーストで知らせる。
 */
export function handleActivityRecorded(event: ActivityRecordedEvent): void {
  if (isUndoRecord(event)) {
    void refreshAnalyses(analysisRefreshIds(event));
    return;
  }
  if (!shouldToastActivity(event)) return;
  const view = activityToastView(event);
  // 同時に出すのは ACTIVITY_TOAST_MAX 枚まで。同じ種類が続いたら 1 枚を置き換える。
  useStore.getState().upsertToast(view.kind, event.summary, {
    key: view.key,
    group: ACTIVITY_TOAST_GROUP,
    groupKind: view.groupKind,
    groupMax: ACTIVITY_TOAST_MAX,
    durationMs: view.withUndo ? ACTIVITY_TOAST_MS : undefined,
    action: view.withUndo
      ? { label: "元に戻す", onClick: () => void undoFromToast(event.id) }
      : undefined,
  });
}

/**
 * `activity-recorded` を購読し、このアプリの操作の結果をトーストで知らせる (#126)。
 * 戻せるものは「元に戻す」付き、戻せないもの・記録に失敗したものは要約だけ。
 * group 合流で同じ id が再送されたら同じトーストを置き換える。App で 1 回だけ使う。
 */
export function useActivityToasts(): void {
  useTauriEvent(() => activityApi.onActivityRecorded(handleActivityRecorded), []);
}
