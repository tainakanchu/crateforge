import { afterEach, test, vi } from "vitest";
import assert from "node:assert/strict";
import { startGuardedPoller, type VisibilitySource } from "../../src/lib/guardedPoller.ts";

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
      // finally の後始末 (in-flight 解除) を流す。
      await vi.advanceTimersByTimeAsync(0);
    },
    /** 古い順に 1 つだけ解決する。 */
    async resolveOldest() {
      pending.shift()?.();
      await vi.advanceTimersByTimeAsync(0);
    },
  };
}

test("startGuardedPoller: 間隔ごとに tick を呼ぶ", async () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  const t = deferredTick();
  const stop = startGuardedPoller(t.tick, 250, { visibility: vis.source });
  assert.equal(t.calls(), 0);
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 1);
  await t.resolveAll();
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 2);
  stop();
});

test("startGuardedPoller: 前回の tick が返るまで次の tick は飛ばす", async () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  const t = deferredTick();
  const stop = startGuardedPoller(t.tick, 250, { visibility: vis.source });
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

test("startGuardedPoller: tick が失敗しても次の回は呼ぶ", async () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  let calls = 0;
  const stop = startGuardedPoller(
    () => {
      calls++;
      return Promise.reject(new Error("boom"));
    },
    250,
    { visibility: vis.source },
  );
  await vi.advanceTimersByTimeAsync(250);
  await vi.advanceTimersByTimeAsync(250);
  assert.equal(calls, 2);
  stop();
});

test("startGuardedPoller: 非表示の間も止めず、表示に戻ったら間隔を待たずに 1 回呼ぶ", async () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  const t = deferredTick();
  const stop = startGuardedPoller(t.tick, 250, { visibility: vis.source });
  vis.set(false);
  // 最小化中もメディアキー → SMTC 反映のために回し続ける。
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 1);
  await t.resolveAll();
  // 表示に戻った瞬間に (次の間隔を待たずに) 取り直す。
  vis.set(true);
  assert.equal(t.calls(), 2);
  // 非表示への変化では呼ばない。
  await t.resolveAll();
  vis.set(false);
  assert.equal(t.calls(), 2);
  stop();
});

test("startGuardedPoller: 表示復帰時も前回の tick が未解決なら重ねない", () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  const t = deferredTick();
  const stop = startGuardedPoller(t.tick, 250, { visibility: vis.source });
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 1);
  vis.set(false);
  vis.set(true);
  assert.equal(t.calls(), 1);
  stop();
});

test("startGuardedPoller: 止めたらタイマーと購読を解除する", () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  const t = deferredTick();
  const stop = startGuardedPoller(t.tick, 250, { visibility: vis.source });
  assert.equal(vis.listeners.size, 1);
  stop();
  assert.equal(vis.listeners.size, 0);
  vi.advanceTimersByTime(250 * 10);
  assert.equal(t.calls(), 0);
  assert.equal(vi.getTimerCount(), 0);
});

test("startGuardedPoller: tick が同期的に throw しても次の回は呼ぶ", () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  let calls = 0;
  const stop = startGuardedPoller(
    () => {
      calls++;
      throw new Error("sync boom");
    },
    250,
    { visibility: vis.source },
  );
  vi.advanceTimersByTime(250);
  vi.advanceTimersByTime(250);
  assert.equal(calls, 2);
  stop();
});

test("startGuardedPoller: staleMs を過ぎても返らない tick は見捨てて次を呼ぶ", async () => {
  vi.useFakeTimers();
  const vis = fakeVisibility();
  const t = deferredTick();
  const stop = startGuardedPoller(t.tick, 250, {
    visibility: vis.source,
    staleMs: 1000,
    now: () => Date.now(),
  });
  vi.advanceTimersByTime(250); // t=250 で 1 回目 (返らない)
  assert.equal(t.calls(), 1);
  vi.advanceTimersByTime(750); // t=1000: まだ 750ms しか経っていない
  assert.equal(t.calls(), 1);
  vi.advanceTimersByTime(250); // t=1250: 1000ms 経過 → 見捨てて 2 回目
  assert.equal(t.calls(), 2);
  // 見捨てた 1 回目が後から返っても、2 回目の in-flight は消さない。
  await t.resolveOldest();
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 2);
  // 2 回目が返れば再開する。
  await t.resolveOldest();
  vi.advanceTimersByTime(250);
  assert.equal(t.calls(), 3);
  stop();
});
