import * as activityApi from "../api/activity";
import * as analysisApi from "../api/analysis";
import { useStore } from "../store/useStore";
import {
  ACTIVITY_TOAST_MS,
  activityToastKey,
  activityToastView,
  isUndoRecord,
  shouldToastActivity,
  undoResultMessage,
} from "../lib/activity";
import { useTauriEvent } from "./useTauriEvent";

/** トーストの「元に戻す」から取り消す。衝突なら「詳細」で操作履歴を開く。 */
async function undoFromToast(id: number): Promise<void> {
  const { pushToast, upsertToast, openActivity } = useStore.getState();
  try {
    const result = await activityApi.undoActivity(id);
    if (result.status === "undone") {
      pushToast("success", undoResultMessage(result));
      return;
    }
    upsertToast("error", undoResultMessage(result), {
      key: activityToastKey(id),
      durationMs: ACTIVITY_TOAST_MS,
      action: { label: "詳細", onClick: () => openActivity(id, result) },
    });
  } catch (err) {
    pushToast("error", `元に戻せませんでした: ${err}`);
  }
}

/** 取り消しのあと、解析結果マップ (Key 上書きを合成した実効キー) を読み直す。 */
async function reloadAnalyses(): Promise<void> {
  try {
    useStore.getState().setAnalyses(await analysisApi.getAllAnalyses());
  } catch (err) {
    console.error("Failed to reload analyses:", err);
  }
}

/**
 * `activity-recorded` を購読し、このアプリの操作の結果をトーストで知らせる (#126)。
 * 戻せるものは「元に戻す」付き、戻せないもの・記録に失敗したものは要約だけ。
 * group 合流で同じ id が再送されたら同じトーストを置き換える。App で 1 回だけ使う。
 */
export function useActivityToasts(): void {
  useTauriEvent(
    () =>
      activityApi.onActivityRecorded((event) => {
        // 取り消し (API 経由も) で Key の上書きが戻ることがある。表示中のキーを古いままにしない。
        // 取り消しの結果は取り消した側 (トースト / 履歴ダイアログ) が知らせるので、ここでは出さない。
        if (isUndoRecord(event)) {
          void reloadAnalyses();
          return;
        }
        if (!shouldToastActivity(event)) return;
        const view = activityToastView(event);
        useStore.getState().upsertToast(view.kind, event.summary, {
          key: view.key,
          durationMs: view.withUndo ? ACTIVITY_TOAST_MS : undefined,
          action: view.withUndo
            ? { label: "元に戻す", onClick: () => void undoFromToast(event.id) }
            : undefined,
        });
      }),
    [],
  );
}
