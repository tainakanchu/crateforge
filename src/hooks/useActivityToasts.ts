import * as activityApi from "../api/activity";
import { useStore } from "../store/useStore";
import {
  ACTIVITY_TOAST_MS,
  activityToastKey,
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

/**
 * `activity-recorded` を購読し、このアプリの操作で戻せるものに「元に戻す」付きトーストを出す
 * (#126)。group 合流で同じ id が再送されたら同じトーストを置き換える。App で 1 回だけ使う。
 */
export function useActivityToasts(): void {
  useTauriEvent(
    () =>
      activityApi.onActivityRecorded((event) => {
        if (!shouldToastActivity(event)) return;
        useStore.getState().upsertToast("info", event.summary, {
          key: activityToastKey(event.id),
          durationMs: ACTIVITY_TOAST_MS,
          action: { label: "元に戻す", onClick: () => void undoFromToast(event.id) },
        });
      }),
    [],
  );
}
