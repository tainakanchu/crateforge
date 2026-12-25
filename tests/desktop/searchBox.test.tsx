// @vitest-environment jsdom
/**
 * 検索欄に打った語の効き方を、<App /> に組み込んだ状態で確かめる。
 * 検索欄は打ち終わってから少し待って (いまは 300 ms) 検索を始めるので、その待ちは偽のタイマーで進める。
 */
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { covers } from "behoove";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { goView } from "../../src/lib/navigation.ts";
import { resolveTrackListQuery } from "../../src/lib/trackListQuery.ts";
import { useStore } from "../../src/store/useStore";
import { search } from "./search.test-stories.ts";
import { shortcuts } from "./shortcuts.test-stories.ts";

beforeAll(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  window.matchMedia = ((q: string) => ({
    matches: false,
    media: q,
    onchange: null,
    addEventListener() {},
    removeEventListener() {},
    addListener() {},
    removeListener() {},
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
  HTMLCanvasElement.prototype.getContext = (() => null) as never;
});

let root: Root | null = null;
let container: HTMLDivElement | null = null;

beforeEach(async () => {
  useStore.setState({ viewMode: "library", displayMode: "list", searchQuery: "", filterTags: [] });
  const { default: App } = await import("../../src/App");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(<App />);
  });
  await act(async () => {
    await new Promise((r) => setTimeout(r, 20));
  });
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
}, 30_000);

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
  vi.useRealTimers();
});

const searchInput = () => document.querySelector<HTMLInputElement>("#search-input")!;

/** 検索欄にフォーカスして value まで打つ (検索はまだ始まらない)。 */
async function typeSearch(value: string) {
  await act(async () => {
    searchInput().focus();
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setter.call(searchInput(), value);
    searchInput().dispatchEvent(new Event("input", { bubbles: true }));
  });
}

/** 検索が始まるはずの時間まで進める。 */
async function waitForSearch() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
}

async function press(k: string, init: KeyboardEventInit = {}) {
  await act(async () => {
    searchInput().dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...init }));
  });
}

describe("検索結果の一覧", () => {
  /** 画面を開いて検索したとき、曲の一覧 (TrackTable) に出るもの。一覧が出ていなければ null。 */
  async function listAfterSearch(view: Parameters<typeof goView>[1]) {
    await act(async () => goView(useStore.getState(), view));
    await typeSearch("house");
    await waitForSearch();
    if (!container!.querySelector(".cb-list")) return null;
    return resolveTrackListQuery({ ...useStore.getState(), playlistIsSmart: false });
  }
  const RESULTS = expect.objectContaining({ kind: "library", query: "house" });

  test("仕様: 「すべての曲」で検索すると、検索結果の一覧になる", async () => {
    covers(search.stories.searchShowsResultsInEveryView);
    expect(await listAfterSearch("library")).toEqual(RESULTS);
  }, 30_000);

  // いまは検索語を見ず、元の一覧 (セット履歴は履歴の画面) のまま変わらない。
  // 直したら .fails とストーリーの deviation を外す。
  test.fails("仕様: Inbox・最近再生した曲・セット履歴で検索しても、検索結果の一覧になる", async () => {
    covers(search.stories.searchShowsResultsInEveryView);
    const shown = {
      inbox: await listAfterSearch("inbox"),
      recent: await listAfterSearch("recent"),
      history: await listAfterSearch("history"),
    };
    expect(shown).toEqual({ inbox: RESULTS, recent: RESULTS, history: RESULTS });
  }, 30_000);
});

describe("検索の解除", () => {
  const current = () => ({ query: useStore.getState().searchQuery, input: searchInput().value });
  const CLEARED = { query: "", input: "" };

  test("仕様: 検索中に Esc か Ctrl+L を押すと、検索が解除される (Esc は検索欄を抜け、Ctrl+L は「すべての曲」へ移る)", async () => {
    covers(shortcuts.stories.clearsSearch);
    await typeSearch("house");
    await waitForSearch();
    expect(current()).toEqual({ query: "house", input: "house" });
    await press("Escape");
    expect(current()).toEqual(CLEARED);
    expect(document.activeElement).not.toBe(searchInput());

    await act(async () => goView(useStore.getState(), "artists"));
    await typeSearch("house");
    await waitForSearch();
    await press("l", { ctrlKey: true });
    expect(current()).toEqual(CLEARED);
    expect(useStore.getState().viewMode).toBe("library");
  }, 30_000);

  // いまは打ったあとの待ちが取り消されず、どちらのキーでも、押したあとに打った語で検索が始まる。
  // 直したら .fails とストーリーの deviation を外す。
  test.fails("仕様: 打ってすぐ、検索が始まる前に Esc か Ctrl+L を押しても、検索が解除される", async () => {
    covers(shortcuts.stories.clearsSearch);
    async function pressRightAfterTyping(k: string, init?: KeyboardEventInit) {
      await act(async () => useStore.getState().setSearchQuery(""));
      await typeSearch("house");
      await press(k, init);
      await waitForSearch();
      return current();
    }
    const after = {
      esc: await pressRightAfterTyping("Escape"),
      ctrlL: await pressRightAfterTyping("l", { ctrlKey: true }),
    };
    expect(after).toEqual({ esc: CLEARED, ctrlL: CLEARED });
  }, 30_000);
});
