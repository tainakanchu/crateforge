// @vitest-environment jsdom
/**
 * 設定の永続化 (zustand persist → localStorage "itunes-viewer-settings") が、
 * 永続化しない値 (再生位置など) の更新では書き込まれないことと、
 * 設定がこれまでどおり保存・復元されることを確かめる (#293)。
 */
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { skipUnchangedStorage } from "../../src/lib/skipUnchangedStorage";
import type { PersistStorage } from "zustand/middleware";

const KEY = "itunes-viewer-settings";

async function loadStore() {
  const { useStore } = await import("../../src/store/useStore");
  return useStore;
}

function settingsWrites(spy: ReturnType<typeof vi.spyOn>): number {
  return spy.mock.calls.filter((c: unknown[]) => c[0] === KEY).length;
}

describe("設定の永続化 (#293)", () => {
  let spy: ReturnType<typeof vi.spyOn>;
  beforeEach(() => {
    spy = vi.spyOn(Storage.prototype, "setItem");
  });
  afterEach(() => {
    spy.mockRestore();
  });

  test("再生位置の更新 (positionMs) では localStorage に書き込まない", async () => {
    const useStore = await loadStore();
    // 1 回は設定を書いておく (起動直後の初回書き込みを済ませる)。
    useStore.getState().setRowH(44);
    spy.mockClear();

    const pb = useStore.getState().playback;
    for (let i = 1; i <= 8; i++) {
      useStore.getState().setPlayback({ ...pb, isPlaying: true, currentTrackId: 1, positionMs: i * 250 });
    }
    // 選択・トーストなど、ほかの永続化しない値も同様。
    useStore.getState().setSelectedTrackIds(new Set([1, 2]));
    useStore.getState().pushToast("info", "hello");

    expect(settingsWrites(spy)).toBe(0);
  });

  test("永続化する設定を変えたときは書き込み、値が残る", async () => {
    const useStore = await loadStore();
    spy.mockClear();
    useStore.getState().setVolume(0.42);
    expect(settingsWrites(spy)).toBe(1);
    const saved = JSON.parse(localStorage.getItem(KEY)!);
    expect(saved.state.volume).toBe(0.42);

    // 同じ値をもう一度入れても書き直さない。
    useStore.getState().setVolume(0.42);
    expect(settingsWrites(spy)).toBe(1);
  });

  test("保存した設定は rehydrate で復元される (round-trip)", async () => {
    const useStore = await loadStore();
    useStore.getState().setVolume(0.3);
    useStore.getState().setRowH(52);
    useStore.getState().setKeyNotation("musical");
    const snapshot = localStorage.getItem(KEY);
    expect(snapshot).not.toBeNull();

    // メモリ上の値を崩してから、保存済みの値で復元する。
    useStore.setState({ volume: 1, rowH: 40, keyNotation: "camelot" });
    localStorage.setItem(KEY, snapshot!);
    await useStore.persist.rehydrate();

    const s = useStore.getState();
    expect(s.volume).toBe(0.3);
    expect(s.rowH).toBe(52);
    expect(s.keyNotation).toBe("musical");
    // 一時的な値は永続化されない
    expect(JSON.parse(snapshot!).state.playback).toBeUndefined();
  });
});

describe("skipUnchangedStorage", () => {
  function fakeInner() {
    const setItem = vi.fn();
    const inner: PersistStorage<Record<string, unknown>> = {
      getItem: () => null,
      setItem,
      removeItem: vi.fn(),
    };
    return { inner, setItem };
  }

  test("フィールドがすべて同じ参照なら書かない / 1 つでも変われば書く", () => {
    const { inner, setItem } = fakeInner();
    const st = skipUnchangedStorage(inner);
    const fields = ["a"];
    st.setItem("k", { state: { fields, n: 1 }, version: 1 });
    st.setItem("k", { state: { fields, n: 1 }, version: 1 });
    expect(setItem).toHaveBeenCalledTimes(1);
    st.setItem("k", { state: { fields: [...fields], n: 1 }, version: 1 });
    expect(setItem).toHaveBeenCalledTimes(2);
    st.setItem("k", { state: { fields, n: 2 }, version: 1 });
    expect(setItem).toHaveBeenCalledTimes(3);
    st.setItem("k", { state: { fields, n: 2 }, version: 2 });
    expect(setItem).toHaveBeenCalledTimes(4);
  });

  test("removeItem の後は同じ値でも書き直す", () => {
    const { inner, setItem } = fakeInner();
    const st = skipUnchangedStorage(inner);
    const v = { state: { n: 1 }, version: 1 };
    st.setItem("k", v);
    st.removeItem("k");
    st.setItem("k", { state: { n: 1 }, version: 1 });
    expect(setItem).toHaveBeenCalledTimes(2);
  });

  test("書き込みに失敗したら覚えず、同じ値でも次の set で書き直す", () => {
    const { inner, setItem } = fakeInner();
    setItem.mockImplementationOnce(() => {
      throw new DOMException("full", "QuotaExceededError");
    });
    const st = skipUnchangedStorage(inner);
    const fields = ["a"];
    expect(() => st.setItem("k", { state: { fields }, version: 1 })).toThrow("full");
    st.setItem("k", { state: { fields }, version: 1 });
    expect(setItem).toHaveBeenCalledTimes(2);
    // 成功した後は同じ値なら省く
    st.setItem("k", { state: { fields }, version: 1 });
    expect(setItem).toHaveBeenCalledTimes(2);
  });

  test("前回成功した値の後で失敗したら、その値に戻しても書き直す", () => {
    const { inner, setItem } = fakeInner();
    const st = skipUnchangedStorage(inner);
    const a = { state: { n: 1 }, version: 1 };
    st.setItem("k", a);
    setItem.mockImplementationOnce(() => {
      throw new Error("quota");
    });
    expect(() => st.setItem("k", { state: { n: 2 }, version: 1 })).toThrow("quota");
    st.setItem("k", { state: { n: 2 }, version: 1 });
    expect(setItem).toHaveBeenCalledTimes(3);
  });
});
