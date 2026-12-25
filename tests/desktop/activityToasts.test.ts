// @vitest-environment jsdom
/**
 * 操作の記録のトースト (useActivityToasts, #126) の配線を確かめる。
 * - トーストの「元に戻す」で取り消し、衝突なら「詳細」で操作履歴を開く
 * - 取り消しで Key の上書きが戻った曲だけ解析結果を引き直す (全曲は取り直さない。#294)
 * - 同時に出すのは 3 枚まで、同じ種類が続いたら 1 枚を置き換える
 */
import { beforeEach, describe, expect, test, vi } from "vitest";
import { covers } from "behoove";
import type { ActivityRecordedEvent, ActivitySummary, UndoResult } from "../../src/types";
import { activityUi } from "./activityUi.test-stories.ts";

const activityApi = vi.hoisted(() => ({
  undoActivity: vi.fn(),
  onActivityRecorded: vi.fn(),
}));
const analysisApi = vi.hoisted(() => ({
  getAnalysesForTracks: vi.fn(),
  getAllAnalyses: vi.fn(),
}));
vi.mock("../../src/api/activity", () => activityApi);
vi.mock("../../src/api/analysis", () => analysisApi);

const { useStore } = await import("../../src/store/useStore");
const { handleActivityRecorded, undoFromToast } = await import("../../src/hooks/useActivityToasts");

function event(id: number, over: Partial<ActivityRecordedEvent> = {}): ActivityRecordedEvent {
  return {
    id,
    summary: `#${id}`,
    undoable: true,
    source: "desktop",
    itemCount: 1,
    kind: "track_edit",
    ...over,
  };
}

function undoRecord(id: number): ActivitySummary {
  return {
    id,
    createdAt: "2026-12-09T00:00:00Z",
    updatedAt: "2026-12-09T00:00:00Z",
    source: "desktop",
    kind: "undo",
    summary: "取り消し",
    itemCount: 1,
    undoState: "unavailable",
    undoReason: null,
    undoneAt: null,
    undoActivityId: null,
    undoOf: 1,
  };
}

const flush = () => new Promise((r) => setTimeout(r, 0));

beforeEach(() => {
  vi.clearAllMocks();
  useStore.setState({ toasts: [], activityOpen: false, activityFocusId: null, activityFocusConflict: null });
});

describe("useActivityToasts", () => {
  test("desktop の記録は「元に戻す」付きトースト。押すと取り消して結果を知らせる", async () => {
    covers(
      activityUi.stories.toastOffersUndoOnlyWhenUndoable,
      activityUi.stories.toastUndoRevertsOrReportsConflict,
    );
    handleActivityRecorded(event(1));
    const [toast] = useStore.getState().toasts;
    expect(toast.message).toBe("#1");
    expect(toast.action?.label).toBe("元に戻す");

    const result: UndoResult = { status: "undone", activity: undoRecord(2), reverted: 1, skipped: 0 };
    activityApi.undoActivity.mockResolvedValue(result);
    toast.action!.onClick();
    await flush();
    expect(activityApi.undoActivity).toHaveBeenCalledWith(1);
    expect(useStore.getState().toasts.some((t) => t.kind === "success")).toBe(true);
  });

  test("API の記録はトーストを出さない", () => {
    covers(activityUi.stories.toastOffersUndoOnlyWhenUndoable);
    handleActivityRecorded(event(1, { source: "api" }));
    expect(useStore.getState().toasts).toHaveLength(0);
  });

  test("取り消しが衝突したら「詳細」付きのエラーで置き換え、押すとその行で操作履歴を開く", async () => {
    covers(
      activityUi.stories.toastUndoRevertsOrReportsConflict,
      activityUi.stories.toastsCapAtThreeAndCollapse,
    );
    handleActivityRecorded(event(1));
    const conflict: UndoResult = { status: "conflict", conflicts: [], revertable: 0 };
    activityApi.undoActivity.mockResolvedValue(conflict);
    await undoFromToast(1);
    const toasts = useStore.getState().toasts;
    expect(toasts).toHaveLength(1);
    expect(toasts[0].kind).toBe("error");
    expect(toasts[0].action?.label).toBe("詳細");
    toasts[0].action!.onClick();
    const s = useStore.getState();
    expect(s.activityOpen).toBe(true);
    expect(s.activityFocusId).toBe(1);
    expect(s.activityFocusConflict).toEqual(conflict);
  });

  test("取り消しで Key の上書きが戻った曲だけ解析結果を引き直す。それ以外は引き直さない", async () => {
    covers(activityUi.stories.keyOverrideUndoReloadsThatTrackOnly);
    const patch = vi.fn();
    useStore.setState({ patchAnalyses: patch });
    analysisApi.getAnalysesForTracks.mockResolvedValue([]);

    handleActivityRecorded(event(5, { kind: "undo", undoable: false, analysisTrackIds: [] }));
    await flush();
    expect(analysisApi.getAnalysesForTracks).not.toHaveBeenCalled();
    expect(analysisApi.getAllAnalyses).not.toHaveBeenCalled();

    handleActivityRecorded(event(6, { kind: "undo", undoable: false, analysisTrackIds: [7, 8] }));
    await flush();
    expect(analysisApi.getAnalysesForTracks).toHaveBeenCalledWith([7, 8]);
    expect(patch).toHaveBeenCalledWith([7, 8], []);
    expect(analysisApi.getAllAnalyses).not.toHaveBeenCalled();
    // 取り消しの記録そのものはトーストを出さない (取り消した側が知らせる)。
    expect(useStore.getState().toasts).toHaveLength(0);
  });

  test("同時に 3 枚まで。同じ種類が続いたら 1 枚を置き換える", () => {
    covers(activityUi.stories.toastsCapAtThreeAndCollapse);
    for (let id = 1; id <= 10; id++) handleActivityRecorded(event(id, { kind: "rating" }));
    expect(useStore.getState().toasts.map((t) => t.message)).toEqual(["#10"]);
    handleActivityRecorded(event(11, { kind: "track_edit" }));
    handleActivityRecorded(event(12, { kind: "tags" }));
    handleActivityRecorded(event(13, { kind: "rating" }));
    expect(useStore.getState().toasts.map((t) => t.message)).toEqual(["#11", "#12", "#13"]);
  });
});
