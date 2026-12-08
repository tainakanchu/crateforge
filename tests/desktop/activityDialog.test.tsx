// @vitest-environment jsdom
/**
 * 操作履歴ダイアログ (#126) の描画を確かめる。
 * - 行から取り消すと、元の行は取り消し済みにしてその場に残し (展開を保つ)、取り消しの記録を先頭に足す
 * - 「さらに表示」で 200 件を超えて読んだあとの読み直しでも件数を減らさず、「さらに表示」を残す
 */
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { ActivitySummary, UndoResult } from "../../src/types";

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
    activityApi.undoActivity.mockResolvedValue(result);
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
    all = [undoRec, summary(3), summary(2, { undoState: "undone", undoActivityId: 4 }), summary(1)];
    await settle(400);
    expect(rows().map((r) => r.querySelector(".activity-summary")?.textContent)).toEqual([
      "取り消し: 記録2",
      "記録3",
      "記録2",
      "記録1",
    ]);
    expect(rowOf("記録2").querySelector(".activity-toggle")!.getAttribute("aria-expanded")).toBe("true");
  });

  test("200 件を超えて読んだあとの読み直しでも件数を減らさず、「さらに表示」を残す", async () => {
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
    activityApi.undoActivity.mockResolvedValue({ status: "undone", activity: undoRec, reverted: 1, skipped: 0 });
    await click(rowOf("記録400").querySelector(".activity-undo button")!);
    all = [undoRec, summary(400, { undoState: "undone" }), ...all.slice(1)];
    await settle(400);

    expect(rows()).toHaveLength(251);
    expect(rows()[250].querySelector(".activity-summary")?.textContent).toBe("記録151");
    expect(moreButton()).toBeDefined();
    // 200 件ずつに分けて読んでいる (バックエンドの上限)。
    for (const [limit] of activityApi.listActivity.mock.calls) expect(limit).toBeLessThanOrEqual(200);
    // 250 行の描画を何度か待つので、全テストの並列実行中でも落ちないよう長めに待つ。
  }, 30_000);
});
