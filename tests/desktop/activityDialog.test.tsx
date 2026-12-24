// @vitest-environment jsdom
/**
 * 操作履歴ダイアログ (#126) の描画を確かめる。
 * - 行から取り消すと、元の行は取り消し済みにしてその場に残し (展開を保つ)、取り消しの記録を先頭に足す
 * - 「さらに表示」で 200 件を超えて読んだあとの読み直しでも件数を減らさず、「さらに表示」を残す
 * - 「元に戻す」が衝突して開いたら、その記録の行を展開して衝突一覧を出す
 */
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { covers } from "behoove";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { useStore } from "../../src/store/useStore";
import type { ActivitySummary, UndoConflictResult, UndoResult } from "../../src/types";
import { activityUi } from "./activityUi.test-stories.ts";

const activityApi = vi.hoisted(() => ({
  listActivity: vi.fn(),
  getActivity: vi.fn(),
  undoActivity: vi.fn(),
  onActivityRecorded: vi.fn(),
}));
vi.mock("../../src/api/activity", () => activityApi);
vi.mock("../../src/api/playlists", () => ({ onLibraryChanged: vi.fn() }));

function summary(id: number, over: Partial<ActivitySummary> = {}): ActivitySummary {
  return {
    id,
    createdAt: "2026-12-08T00:00:00Z",
    updatedAt: "2026-12-08T00:00:00Z",
    source: "desktop",
    kind: "track_edit",
    summary: `記録${id}`,
    itemCount: 1,
    undoState: "available",
    undoReason: null,
    undoneAt: null,
    undoActivityId: null,
    undoOf: null,
    ...over,
  };
}

/** 新しい順の記録 (id の大きい順)。listActivity は before_id より古いものを limit 件 (上限 200)。 */
let all: ActivitySummary[] = [];
function serve() {
  activityApi.listActivity.mockImplementation(async (limit = 50, beforeId?: number) => {
    const n = Math.min(Math.max(limit, 1), 200);
    const from = beforeId === undefined ? all : all.filter((a) => a.id < beforeId);
    return from.slice(0, n);
  });
}

beforeAll(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  Element.prototype.scrollIntoView = () => {};
});

let root: Root | null = null;
let container: HTMLDivElement | null = null;

async function settle(ms = 20) {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms));
  });
}

async function mount() {
  const { ActivityDialog } = await import("../../src/components/ActivityDialog");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(<ActivityDialog />);
  });
  await settle();
}

async function click(el: Element) {
  await act(async () => {
    (el as HTMLElement).click();
  });
}

const rows = () => Array.from(container!.querySelectorAll<HTMLLIElement>(".activity-row"));
const rowOf = (text: string) => rows().find((r) => r.querySelector(".activity-summary")?.textContent === text)!;
const moreButton = () =>
  Array.from(container!.querySelectorAll("button")).find((b) => b.textContent === "さらに表示");

beforeEach(() => {
  vi.clearAllMocks();
  activityApi.getActivity.mockImplementation(async (id: number) => ({
    ...summary(id),
    changes: [{ target: "曲", field: "name", before: "A", after: "B" }],
  }));
});

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

describe("ActivityDialog", () => {
  test("取り消すと元の行は取り消し済みでその場に残り (展開も保つ)、取り消しの記録が先頭に入る", async () => {
    covers(activityUi.stories.historyUndoKeepsRowInPlace);
    all = [summary(3), summary(2), summary(1)];
    serve();
    await mount();
    expect(rows().map((r) => r.querySelector(".activity-summary")?.textContent)).toEqual([
      "記録3",
      "記録2",
      "記録1",
    ]);

    // 記録2 を展開してから取り消す。
    await click(rowOf("記録2").querySelector(".activity-toggle")!);
    await settle();
    expect(rowOf("記録2").querySelector(".activity-toggle")!.getAttribute("aria-expanded")).toBe("true");

    const undoRec = summary(4, { kind: "undo", summary: "取り消し: 記録2", undoState: "unavailable", undoOf: 2 });
    const result: UndoResult = { status: "undone", activity: undoRec, reverted: 1, skipped: 0 };
    // バックエンドの一覧は取り消しの時点で変わる (読み直しが click の act の中で走っても新しい一覧を読む)。
    activityApi.undoActivity.mockImplementation(async () => {
      all = [undoRec, summary(3), summary(2, { undoState: "undone", undoActivityId: 4 }), summary(1)];
      return result;
    });
    const callsBefore = activityApi.listActivity.mock.calls.length;
    await click(rowOf("記録2").querySelector(".activity-undo button")!);

    // 読み直しを待たずに: 先頭に取り消しの記録、元の行は取り消し済みで展開のまま。
    expect(rows().map((r) => r.querySelector(".activity-summary")?.textContent)).toEqual([
      "取り消し: 記録2",
      "記録3",
      "記録2",
      "記録1",
    ]);
    const row2 = rowOf("記録2");
    expect(row2.querySelector(".activity-undo-state")?.textContent).toBe("取り消し済み");
    expect(row2.querySelector(".activity-toggle")!.getAttribute("aria-expanded")).toBe("true");

    // そのあとの読み直し (バックエンドの一覧) でも同じ並び。
    await settle(400);
    expect(activityApi.listActivity.mock.calls.length, "取り消しの後に読み直す").toBeGreaterThan(callsBefore);
    expect(rows().map((r) => r.querySelector(".activity-summary")?.textContent)).toEqual([
      "取り消し: 記録2",
      "記録3",
      "記録2",
      "記録1",
    ]);
    expect(rowOf("記録2").querySelector(".activity-toggle")!.getAttribute("aria-expanded")).toBe("true");
  });

  test("200 件を超えて読んだあとの読み直しでも件数を減らさず、「さらに表示」を残す", async () => {
    covers(activityUi.stories.historyReloadKeepsLoadedRows);
    all = Array.from({ length: 400 }, (_, i) => summary(400 - i));
    serve();
    await mount();
    expect(rows()).toHaveLength(50);
    for (let i = 0; i < 4; i++) {
      await click(moreButton()!);
      await settle();
    }
    expect(rows()).toHaveLength(250);

    // 一番上の行を取り消す → 読み直し。
    const undoRec = summary(401, { kind: "undo", summary: "取り消し: 記録400", undoState: "unavailable", undoOf: 400 });
    activityApi.undoActivity.mockImplementation(async () => {
      all = [undoRec, summary(400, { undoState: "undone" }), ...all.slice(1)];
      return { status: "undone", activity: undoRec, reverted: 1, skipped: 0 };
    });
    const callsBefore = activityApi.listActivity.mock.calls.length;
    await click(rowOf("記録400").querySelector(".activity-undo button")!);
    await settle(400);
    // 取り消しの後に、表示中の 251 件を 200 件 + 51 件で読み直す。
    expect(activityApi.listActivity.mock.calls.slice(callsBefore)).toEqual([
      [200, undefined],
      [51, 202],
    ]);

    expect(rows()).toHaveLength(251);
    expect(rows()[250].querySelector(".activity-summary")?.textContent).toBe("記録151");
    expect(moreButton()).toBeDefined();
    // 200 件ずつに分けて読んでいる (バックエンドの上限)。
    for (const [limit] of activityApi.listActivity.mock.calls) expect(limit).toBeLessThanOrEqual(200);
    // 250 行の描画を何度か待つので、全テストの並列実行中でも落ちないよう長めに待つ。
  }, 30_000);

  test("読み直しの途中に「さらに表示」で足したページは、読み直しが終わっても消えない", async () => {
    covers(activityUi.stories.historyReloadKeepsLoadedRows);
    all = Array.from({ length: 400 }, (_, i) => summary(400 - i));
    serve();
    await mount();
    expect(rows()).toHaveLength(50);

    // 次の読み直し (先頭から) を止めておく。
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const base = activityApi.listActivity.getMockImplementation()!;
    activityApi.listActivity.mockImplementation(async (limit?: number, beforeId?: number) => {
      if (beforeId === undefined) await gate;
      return base(limit, beforeId);
    });
    const undoRec = summary(401, { kind: "undo", summary: "取り消し: 記録400", undoState: "unavailable", undoOf: 400 });
    activityApi.undoActivity.mockImplementation(async () => {
      all = [undoRec, summary(400, { undoState: "undone" }), ...all.slice(1)];
      return { status: "undone", activity: undoRec, reverted: 1, skipped: 0 };
    });
    await click(rowOf("記録400").querySelector(".activity-undo button")!);
    await settle(400); // 読み直しが始まり、gate で止まる。
    await click(moreButton()!);
    await settle();
    expect(rows()).toHaveLength(101);

    release();
    await settle();
    expect(rows()).toHaveLength(101);
    expect(rows()[100].querySelector(".activity-summary")?.textContent).toBe("記録301");
    expect(moreButton()).toBeDefined();
  }, 30_000);
});

describe("ActivityDialog: 「元に戻す」が衝突して開いたとき", () => {
  const CONFLICT: UndoConflictResult = {
    status: "conflict",
    conflicts: [{ target: "曲", field: "name", expected: "B", current: "C", reason: "changed" }],
    revertable: 0,
  };
  const OPENED = { expanded: "true", conflict: ["曲 · 曲名", "B", "C"] };

  /** 記録が count 件あるとき、いちばん古い記録1 の衝突で開く。返すのは、その行の状態。 */
  async function openOldest(count: number) {
    all = Array.from({ length: count }, (_, i) => summary(count - i));
    serve();
    useStore.getState().openActivity(1, CONFLICT);
    await mount();
    const row: HTMLLIElement | undefined = rowOf("記録1");
    return {
      expanded: row?.querySelector(".activity-toggle")?.getAttribute("aria-expanded"),
      conflict: Array.from(row?.querySelectorAll(".activity-conflicts td") ?? [], (td) => td.textContent),
    };
  }

  afterEach(() => act(() => useStore.getState().closeActivity()));

  test("仕様: 最初に読む 50 件に入る記録なら、その行を展開して衝突一覧を出す", async () => {
    covers(activityUi.stories.conflictOpensHistoryRow);
    expect(await openOldest(50)).toEqual(OPENED);
  });

  // いまは最初の 50 件の行しか出さないので、それより古い記録では行も衝突一覧も出ない。
  // 直したら .fails とストーリーの deviation を外す。
  test.fails("仕様: 最初に読む 50 件より古い記録でも、その行を展開して衝突一覧を出す", async () => {
    covers(activityUi.stories.conflictOpensHistoryRow);
    expect(await openOldest(51)).toEqual(OPENED);
  });
});
