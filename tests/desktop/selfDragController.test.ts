import { beforeAll, beforeEach, expect, test, vi } from "vitest";

// 実行部 (src/lib/selfDragController.ts) のうち、DOM / Tauri を差し替えて確かめられる順序の約束。
// docs/drag-out/design.md §7.2 / §7.3。
//
// - ドロップは「ドロップ位置で hover → drop → leave」の順 (leave を先に呼ぶと、hover で決めた挿入位置を
//   leave で消す一覧の並べ替えが、ドロップで何もしなくなる)。
// - 見張りでセッションを捨てたとき、取り込みのオーバーレイへ回すのは「まだウィンドウの上にある」enter だけ。

type OnEvent = (ev: Record<string, unknown>) => void;
const api = vi.hoisted(() => ({
  onEvent: null as OnEvent | null,
  active: true,
}));

vi.mock("../../src/api/dragOut", () => ({
  startTrackDrag: vi.fn(async (_ids: number[], _png: unknown, onEvent: OnEvent) => {
    api.onEvent = onEvent;
  }),
  isDragActive: vi.fn(async () => api.active),
}));
vi.mock("../../src/lib/dragImage", () => ({ dragImagePng: vi.fn(async () => null) }));
vi.mock("../../src/store/useStore", () => ({
  useStore: { getState: () => ({ pushToast: () => 1, dismissToast: () => {} }) },
}));

class FakeElement {
  dataset: Record<string, string> = {};
  parentElement: FakeElement | null = null;
  rect = { top: 0, bottom: 0, height: 0 };
  closest(selector: string): FakeElement | null {
    const attr = selector === "[data-drop-kind]" ? "dropKind" : "dragAutoscroll";
    return attr in this.dataset ? this : (this.parentElement?.closest(selector) ?? null);
  }
  getBoundingClientRect() {
    return this.rect;
  }
}

const winListeners = new Map<string, Set<(e: unknown) => void>>();
let rafQueue: Array<() => void> = [];
let under: FakeElement | null = null;
const flushRaf = () => {
  const q = rafQueue;
  rafQueue = [];
  for (const f of q) f();
};
const fire = (type: string, e: unknown = {}) => winListeners.get(type)?.forEach((f) => f(e));
const settle = async () => {
  for (let i = 0; i < 5; i++) await Promise.resolve();
};

let ctl: typeof import("../../src/lib/selfDragController");

beforeAll(async () => {
  vi.stubGlobal("HTMLElement", FakeElement);
  vi.stubGlobal("window", {
    devicePixelRatio: 1,
    addEventListener: (t: string, f: (e: unknown) => void) => {
      if (!winListeners.has(t)) winListeners.set(t, new Set());
      winListeners.get(t)!.add(f);
    },
    removeEventListener: (t: string, f: (e: unknown) => void) => winListeners.get(t)?.delete(f),
  });
  vi.stubGlobal("document", {
    elementFromPoint: () => under,
    body: { classList: { add: () => {}, remove: () => {} } },
  });
  vi.stubGlobal("requestAnimationFrame", (f: () => void) => rafQueue.push(f));
  vi.stubGlobal("cancelAnimationFrame", () => {
    rafQueue = [];
  });
  ctl = await import("../../src/lib/selfDragController");
});

beforeEach(async () => {
  // 前のテストのセッションが残っていれば閉じる。
  api.onEvent?.({ kind: "ended", result: "cancel" });
  api.onEvent = null;
  api.active = true;
  under = null;
  rafQueue = [];
  await settle();
});

async function startOsDrag(ids = [10, 11]) {
  ctl.startTrackDrag({ trackIds: ids, source: "tracks", startPoint: { x: 0, y: 0 } });
  await settle();
  expect(api.onEvent).toBeTypeOf("function");
  api.onEvent!({ kind: "started", fileCount: ids.length, noPath: 0, overCap: 0, knownMissing: 0 });
}

function row(index: number, top: number): FakeElement {
  const el = new FakeElement();
  el.dataset = { dropKind: "track-row", rowIndex: String(index) };
  el.rect = { top, bottom: top + 20, height: 20 };
  return el;
}

test("ドロップ: ドロップ位置で hover → drop → leave の順 (leave で消す挿入位置が drop で使える)", async () => {
  // TrackTable と同じ形の登録: hover で挿入位置を覚え、leave で消し、drop でその位置へ動かす。
  const calls: string[] = [];
  let insertAt: number | null = null;
  const moved: Array<{ ids: number[]; at: number | null }> = [];
  const off = ctl.registerDropTarget("track-row", {
    accepts: () => true,
    hover: (target, el, point) => {
      if (target.kind !== "track-row") return;
      const r = el.getBoundingClientRect();
      insertAt = point.y < r.top + r.height / 2 ? target.rowIndex : target.rowIndex + 1;
      calls.push(`hover:${insertAt}`);
    },
    leave: () => {
      insertAt = null;
      calls.push("leave");
    },
    drop: (_t, _el, _p, session) => {
      calls.push("drop");
      moved.push({ ids: session.trackIds, at: insertAt });
    },
    end: () => calls.push("end"),
  });
  try {
    await startOsDrag([10, 11]);
    under = row(3, 60);
    expect(ctl.handleNativeDragEvent({ type: "enter", paths: ["/m/a.mp3"], position: { x: 5, y: 62 } })).toBe(true);
    flushRaf();
    expect(calls).toEqual(["hover:3"]);

    // 最後の hover (行 3 の上半分) の後、フレームを待たずに行 7 の下半分でドロップ。
    under = row(7, 140);
    expect(ctl.handleNativeDragEvent({ type: "drop", paths: ["/m/a.mp3"], position: { x: 5, y: 158 } })).toBe(true);
    expect(calls).toEqual(["hover:3", "hover:8", "drop", "leave"]);
    expect(moved).toEqual([{ ids: [10, 11], at: 8 }]);
    expect(ctl.getSelfDragSession()?.droppedInApp).toBe(true);

    api.onEvent!({ kind: "ended", result: "dropped" });
    expect(ctl.getSelfDragSession()).toBeNull();
    expect(calls.at(-1)).toBe("end");
  } finally {
    off();
  }
});

test("ドロップ先の無い場所へのドロップ: drop は呼ばず、ホバー表示だけ消す", async () => {
  const calls: string[] = [];
  const off = ctl.registerDropTarget("track-row", {
    accepts: () => true,
    hover: () => calls.push("hover"),
    leave: () => calls.push("leave"),
    drop: () => calls.push("drop"),
  });
  try {
    await startOsDrag();
    under = row(0, 0);
    ctl.handleNativeDragEvent({ type: "over", position: { x: 1, y: 1 } });
    flushRaf();
    under = null;
    expect(ctl.handleNativeDragEvent({ type: "drop", paths: [], position: { x: 500, y: 500 } })).toBe(true);
    expect(calls).toEqual(["hover", "leave"]);
  } finally {
    off();
  }
});

test("見張り: Rust がドラッグ中でないと答えたら、ウィンドウの上にある enter を外部のドラッグへ回す", async () => {
  const external: string[][] = [];
  ctl.setExternalEnterHandler((paths) => external.push(paths));
  try {
    await startOsDrag();
    api.active = false; // Ended を取りこぼした: Rust はもうドラッグ中でない
    expect(ctl.handleNativeDragEvent({ type: "enter", paths: ["/ext/new.mp3"], position: { x: 1, y: 1 } })).toBe(true);
    await settle();
    expect(ctl.getSelfDragSession()).toBeNull();
    expect(external).toEqual([["/ext/new.mp3"]]);
    // 以後は外部のドラッグ (取り込みへ)。
    expect(ctl.handleNativeDragEvent({ type: "over", position: { x: 2, y: 2 } })).toBe(false);
  } finally {
    ctl.setExternalEnterHandler(null);
  }
});

test("見張り: leave / drop の後に捨てたときは、前の enter のパスでオーバーレイを出さない", async () => {
  const external: string[][] = [];
  ctl.setExternalEnterHandler((paths) => external.push(paths));
  try {
    for (const after of ["leave", "drop"] as const) {
      await startOsDrag();
      ctl.handleNativeDragEvent({ type: "enter", paths: ["/m/own.mp3"], position: { x: 1, y: 1 } });
      await settle(); // この時点の答えは「ドラッグ中」
      expect(ctl.getSelfDragSession()).not.toBeNull();
      if (after === "leave") ctl.handleNativeDragEvent({ type: "leave" });
      else ctl.handleNativeDragEvent({ type: "drop", paths: ["/m/own.mp3"], position: { x: 1, y: 1 } });
      // Ended が届く前にウィンドウの focus で見張りが走り、Rust は「もうドラッグ中でない」と答える。
      api.active = false;
      fire("focus");
      await settle();
      expect(ctl.getSelfDragSession()).toBeNull();
      expect(external).toEqual([]);
      api.active = true;
    }
  } finally {
    ctl.setExternalEnterHandler(null);
  }
});
