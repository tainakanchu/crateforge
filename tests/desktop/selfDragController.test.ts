import { beforeAll, beforeEach, expect, test, vi } from "vitest";

// 実行部 (src/lib/selfDragController.ts) のうち、DOM / Tauri を差し替えて確かめられる順序の約束。
// docs/drag-out/design.md §7.2 / §7.3。
//
// - ドロップは「ドロップ位置で hover → drop → leave」の順 (leave を先に呼ぶと、hover で決めた挿入位置を
//   leave で消す一覧の並べ替えが、ドロップで何もしなくなる)。
// - 見張りでセッションを捨てたとき、取り込みのオーバーレイへ回すのは「まだウィンドウの上にある」enter だけ。
// - 自動スクロールは、そのドラッグを受け付けるドロップ先のある領域だけ (§16.5)。
// - 残ったドラッグの逃げ道 (forceEndDrag) は「OS のドラッグ中ではありえない」証拠があるときだけ (§16.5)。
// - 開始待ちの時間切れの後に Started が来たら開き直す。ドラッグ直後のクリックを捨てるのは実際にドラッグした後だけ。

type OnEvent = (ev: Record<string, unknown>) => void;
const api = vi.hoisted(() => ({
  onEvent: null as OnEvent | null,
  active: true,
  activeId: null as number | null,
  forced: [] as number[],
}));

vi.mock("../../src/api/dragOut", () => ({
  startTrackDrag: vi.fn(async (_ids: number[], _png: unknown, onEvent: OnEvent) => {
    api.onEvent = onEvent;
  }),
  isDragActive: vi.fn(async () => api.active),
  activeDragId: vi.fn(async () => api.activeId),
  forceEndDrag: vi.fn(async (id: number) => {
    api.forced.push(id);
    return true;
  }),
}));
vi.mock("../../src/lib/dragImage", () => ({ dragImagePng: vi.fn(async () => null) }));
vi.mock("../../src/store/useStore", () => ({
  useStore: { getState: () => ({ pushToast: () => 1, dismissToast: () => {} }) },
}));

class FakeElement {
  dataset: Record<string, string> = {};
  parentElement: FakeElement | null = null;
  children: FakeElement[] = [];
  rect = { top: 0, bottom: 0, height: 0 };
  scrollTop = 0;
  append(...els: FakeElement[]) {
    for (const el of els) {
      el.parentElement = this;
      this.children.push(el);
    }
    return this;
  }
  contains(other: FakeElement | null): boolean {
    for (let el = other; el; el = el.parentElement) if (el === this) return true;
    return false;
  }
  querySelectorAll(selector: string): FakeElement[] {
    const out: FakeElement[] = [];
    const walk = (el: FakeElement) => {
      for (const c of el.children) {
        if (selector === "[data-drop-kind]" && "dropKind" in c.dataset) out.push(c);
        walk(c);
      }
    };
    walk(this);
    return out;
  }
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

let clock = 1000;

beforeAll(async () => {
  vi.stubGlobal("performance", { now: () => clock });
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
  api.activeId = null;
  api.forced = [];
  clock += 10_000;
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

// ---------------------------------------------------------------------------
// 自動スクロール (§16.5)

function list(kind: string | null): FakeElement {
  const box = new FakeElement();
  box.dataset = { dragAutoscroll: "" };
  if (kind) box.dataset.dropKind = kind;
  box.rect = { top: 0, bottom: 400, height: 400 };
  return box;
}

test("自動スクロール: 受け付けるドロップ先の無い一覧は、端でドラッグしても動かさない", async () => {
  // 並べ替えできない表示の一覧: 一覧も行も受け付けない。
  const off1 = ctl.registerDropTarget("track-list", { accepts: () => false, drop: () => {} });
  const off2 = ctl.registerDropTarget("track-row", { accepts: () => false, drop: () => {} });
  try {
    await startOsDrag();
    const box = list("track-list");
    const r = row(0, 0);
    box.append(r);
    under = r;
    ctl.handleNativeDragEvent({ type: "enter", paths: [], position: { x: 5, y: 3 } }); // 上端から 3px
    flushRaf();
    flushRaf();
    expect(box.scrollTop).toBe(0);
    expect(rafQueue).toEqual([]);
  } finally {
    off1();
    off2();
  }
});

test("自動スクロール: 領域自身が受け付ける (並べ替えの一覧) なら、離れるまで最後の位置で続ける", async () => {
  const off = ctl.registerDropTarget("track-list", { accepts: () => true, drop: () => {} });
  try {
    await startOsDrag();
    const box = list("track-list");
    box.scrollTop = 100;
    under = box;
    ctl.handleNativeDragEvent({ type: "over", position: { x: 5, y: 395 } }); // 下端の近く
    flushRaf(); // ホバー → 自動スクロールの予約
    flushRaf();
    const first = box.scrollTop;
    expect(first).toBeGreaterThan(100);
    flushRaf(); // イベントが来なくても続ける
    expect(box.scrollTop).toBeGreaterThan(first);
    ctl.handleNativeDragEvent({ type: "leave" });
    const atLeave = box.scrollTop;
    flushRaf();
    expect(box.scrollTop).toBe(atLeave);
  } finally {
    off();
  }
});

test("自動スクロール: 中に受け付ける行がある領域 (サイドバーのプレイリスト) は動かす", async () => {
  const off = ctl.registerDropTarget("playlist", {
    accepts: (t) => t.kind === "playlist" && t.playlistId === 2,
    drop: () => {},
  });
  try {
    await startOsDrag();
    const box = list(null);
    const folder = new FakeElement();
    folder.dataset = { dropKind: "playlist", playlistId: "1" }; // 受け付けない (フォルダ)
    const normal = new FakeElement();
    normal.dataset = { dropKind: "playlist", playlistId: "2" };
    box.append(folder, normal);
    under = folder;
    ctl.handleNativeDragEvent({ type: "over", position: { x: 5, y: 2 } });
    box.scrollTop = 50;
    flushRaf();
    flushRaf();
    expect(box.scrollTop).toBeLessThan(50);
  } finally {
    off();
  }
});

// ---------------------------------------------------------------------------
// 残ったドラッグの逃げ道 (§16.5)

test("逃げ道: drag-drop イベントが途絶え、ボタンを離した pointermove が来たら、Rust の残ったドラッグを終える", async () => {
  await startOsDrag();
  api.activeId = 7;
  // ボタンを押したままの pointermove は証拠にならない。
  fire("pointermove", { clientX: 1, clientY: 1, buttons: 1 });
  clock += 5000;
  fire("pointermove", { clientX: 1, clientY: 1, buttons: 1 });
  await settle();
  expect(api.forced).toEqual([]);
  // 直前に drag-drop イベントが来ていれば終えない (ドラッグがウィンドウの上を通った直後)。
  ctl.handleNativeDragEvent({ type: "over", position: { x: 1, y: 1 } });
  clock += 100;
  fire("pointermove", { clientX: 1, clientY: 1, buttons: 0 });
  await settle();
  expect(api.forced).toEqual([]);
  expect(ctl.getSelfDragSession()).not.toBeNull();
  // 途絶えてから STUCK_AFTER_MS 後に、ボタンを離した pointermove。
  clock += ctl.STUCK_AFTER_MS;
  fire("pointermove", { clientX: 1, clientY: 1, buttons: 0 });
  await settle();
  expect(api.forced).toEqual([7]);
  expect(ctl.getSelfDragSession()).toBeNull();
  // 外からのドラッグは取り込みへ戻る。
  expect(ctl.handleNativeDragEvent({ type: "enter", paths: ["/ext/a.mp3"], position: { x: 1, y: 1 } })).toBe(false);
});

test("逃げ道: 開始待ち (starting) の間は終えない", async () => {
  ctl.startTrackDrag({ trackIds: [1], source: "tracks", startPoint: { x: 0, y: 0 } });
  await settle();
  api.activeId = 3;
  clock += 2000;
  fire("pointerdown", {});
  fire("pointermove", { clientX: 1, clientY: 1, buttons: 0 });
  await settle();
  expect(api.forced).toEqual([]);
});

test("逃げ道: セッションが無いのに Rust のドラッグが残っていたら、ウィンドウ内の pointerdown で終える", async () => {
  api.activeId = 9;
  fire("pointerdown", {});
  await settle();
  expect(api.forced).toEqual([9]);
  api.forced = [];
  api.activeId = null; // 残っていなければ何もしない
  fire("pointerdown", {});
  await settle();
  expect(api.forced).toEqual([]);
});

// ---------------------------------------------------------------------------
// 開始待ちの時間切れ・クリックを捨てる

test("時間切れで閉じた後に Started が来たら、セッションを開き直して自分のドラッグとして扱う", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    ctl.startTrackDrag({ trackIds: [5], source: "tracks", startPoint: { x: 0, y: 0 } });
    await settle();
    const onEvent = api.onEvent!;
    clock += 4000;
    vi.advanceTimersByTime(4000);
    expect(ctl.getSelfDragSession()).toBeNull();
    expect(ctl.justEndedDrag()).toBe(false); // ドラッグしていないのでクリックは捨てない
    onEvent({ kind: "started", fileCount: 1, noPath: 0, overCap: 0, knownMissing: 0 });
    expect(ctl.getSelfDragSession()?.phase).toBe("active");
    expect(ctl.handleNativeDragEvent({ type: "enter", paths: ["/m/5.mp3"], position: { x: 1, y: 1 } })).toBe(true);
    onEvent({ kind: "ended", result: "cancel" });
    expect(ctl.getSelfDragSession()).toBeNull();
  } finally {
    vi.useRealTimers();
  }
});

test("クリックを捨てるのは OS のドラッグが始まった後だけ (buttonReleased では捨てない)", async () => {
  ctl.startTrackDrag({ trackIds: [1], source: "tracks", startPoint: { x: 0, y: 0 } });
  await settle();
  api.onEvent!({ kind: "notStarted", reason: "buttonReleased" });
  expect(ctl.getSelfDragSession()).toBeNull();
  expect(ctl.justEndedDrag()).toBe(false);

  // Started の後に buttonReleased (Rust はボタンの確認より前に Started を送る) でも捨てない。
  ctl.startTrackDrag({ trackIds: [1], source: "tracks", startPoint: { x: 0, y: 0 } });
  await settle();
  api.onEvent!({ kind: "started", fileCount: 1, noPath: 0, overCap: 0, knownMissing: 0 });
  api.onEvent!({ kind: "notStarted", reason: "buttonReleased" });
  expect(ctl.justEndedDrag()).toBe(false);

  await startOsDrag();
  api.onEvent!({ kind: "ended", result: "dropped" });
  expect(ctl.justEndedDrag()).toBe(true);
  clock += 400;
  expect(ctl.justEndedDrag()).toBe(false);
});
