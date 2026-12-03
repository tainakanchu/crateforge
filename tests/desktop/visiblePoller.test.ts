import { afterEach, test, vi } from "vitest";
import assert from "node:assert/strict";
import { startVisiblePoller, type VisibilitySource } from "../../src/lib/visiblePoller.ts";

afterEach(() => {
  vi.useRealTimers();
});

/** テスト用の表示状態。`set` で切り替えると購読者へ通知する。 */
function fakeVisibility(initial = true) {
  let visible = initial;
  const listeners = new Set<() => void>();
  const source: VisibilitySource = {
    isVisible: () => visible,
    subscribe(cb) {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
  };
  return {
    source,
    listeners,
    set(v: boolean) {
      visible = v;
      for (const cb of listeners) cb();
    },
  };
}

/** 呼ばれるたびに未解決の Promise を返し、外から解決できる tick。 */
function deferredTick() {
  const pending: Array<() => void> = [];
  let calls = 0;
  const tick = () =>
    new Promise<void>((resolve) => {
      calls++;
      pending.push(resolve);
    });
  return {
    tick,
    calls: () => calls,
    async resolveAll() {
      while (pending.length) pending.shift()!();
      // finally の後始末 (inFlight = false) を流す。
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    },
  };
}

test("startVisiblePoller: 間隔ごとに tick を呼ぶ", async () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  const t = deferredTick();
  const stop = startVisiblePoller(t.tick, 250, vis.source);
  assert.equal(t.calls(), 0);
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 1);
  await t.resolveAll();
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 2);
  stop();
});

test("startVisiblePoller: 前回の tick が返るまで次の tick は飛ばす", async () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  const t = deferredTick();
  const stop = startVisiblePoller(t.tick, 250, vis.source);
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 1);
  // バックエンドが詰まっている間 (未解決) は何回 tick が来ても積み上げない。
  vi.advanceTimersByTime(250 * 20);
  assert.equal(t.calls(), 1);
  await t.resolveAll();
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 2);
  stop();
});

test("startVisiblePoller: tick が失敗しても次の回は呼ぶ", async () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  let calls = 0;
  const stop = startVisiblePoller(
    () => {
      calls++;
      return Promise.reject(new Error("boom"));
    },
    250,
    vis.source,
  );
  vi.advanceTimersByTime(250);
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
  vi.advanceTimersByTime(250);
  assert.equal(calls, 2);
  stop();
});

test("startVisiblePoller: 非表示の間は呼ばず、表示に戻ったら即座に 1 回呼ぶ", async () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  const t = deferredTick();
  const stop = startVisiblePoller(t.tick, 250, vis.source);
  vis.set(false);
  vi.advanceTimersByTime(250 * 100);
  assert.equal(t.calls(), 0);
  // 表示に戻った瞬間に (間隔を待たずに) 取り直す。
  vis.set(true);
  assert.equal(t.calls(), 1);
  await t.resolveAll();
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 2);
  stop();
});

test("startVisiblePoller: 表示復帰時も前回の tick が未解決なら重ねない", () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  const t = deferredTick();
  const stop = startVisiblePoller(t.tick, 250, vis.source);
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 1);
  vis.set(false);
  vis.set(true);
  assert.equal(t.calls(), 1);
  stop();
});

test("startVisiblePoller: 止めたらタイマーと購読を解除する", () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  const t = deferredTick();
  const stop = startVisiblePoller(t.tick, 250, vis.source);
  assert.equal(vis.listeners.size, 1);
  stop();
  assert.equal(vis.listeners.size, 0);
  vi.advanceTimersByTime(250 * 10);
  assert.equal(t.calls(), 0);
  assert.equal(vi.getTimerCount(), 0);
});
