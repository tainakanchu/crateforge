// @vitest-environment jsdom
/**
 * App のキーボードショートカット (#1) が、パレットと同じコマンド (commands/actions.ts の runCommand) の
 * どれを呼ぶかを固定する (#130 でキー処理をコマンド経由に書き換えたため)。
 * - runCommand を「呼ばれた id を記録する」関数に差し替え、<App /> にキーを送る
 * - 再生系 (Space / Enter / J / K) は Tauri のときだけ効くので、キーを送る間だけ isTauri を true にする
 * - パレットが開いている間は、Ctrl/Cmd 系も含めてショートカットを効かせない
 */
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { act, type ComponentType } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { Track } from "../../src/types";

const calls = vi.hoisted(() => ({ ids: [] as string[], through: false }));
const env = vi.hoisted(() => ({ tauri: false }));

vi.mock("../../src/commands/actions", async (importOriginal) => {
  const mod = (await importOriginal()) as typeof import("../../src/commands/actions");
  return {
    ...mod,
    runCommand: (id: Parameters<typeof mod.runCommand>[0], ctx: Parameters<typeof mod.runCommand>[1]) => {
      calls.ids.push(id);
      return calls.through ? mod.runCommand(id, ctx) : undefined;
    },
  };
});

vi.mock("../../src/lib/env", async (importOriginal) => {
  const mod = (await importOriginal()) as Record<string, unknown>;
  return {
    ...mod,
    get isTauri() {
      return env.tauri;
    },
  };
});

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
  Object.defineProperty(window, "innerWidth", { configurable: true, value: 1600 });
});

const TRACK = {
  trackId: 1,
  name: "Test Song",
  artist: "Test Artist",
  album: "Test Album",
  fileExists: false,
  locationPath: null,
} as unknown as Track;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

async function mountApp() {
  const { default: App } = (await import("../../src/App")) as { default: ComponentType };
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(<App />);
  });
  await act(async () => {
    await new Promise((r) => setTimeout(r, 20));
  });
}

async function key(target: EventTarget, k: string, init: KeyboardEventInit = {}) {
  const ev = new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...init });
  await act(async () => {
    target.dispatchEvent(ev);
  });
  return ev;
}

/** Tauri のときだけ効くキーを送る間だけ isTauri を true にする (マウント時の処理は非 Tauri のまま)。 */
async function keyAsTauri(target: EventTarget, k: string, init: KeyboardEventInit = {}) {
  env.tauri = true;
  try {
    await key(target, k, init);
  } finally {
    env.tauri = false;
  }
}

beforeEach(async () => {
  calls.ids.length = 0;
  calls.through = false;
  env.tauri = false;
  const { useStore } = await import("../../src/store/useStore");
  const { usePaletteStore } = await import("../../src/store/paletteStore");
  usePaletteStore.setState({ open: false });
  useStore.setState({
    tracks: [TRACK],
    viewMode: "library",
    displayMode: "list",
    triageMode: false,
    rightRailVisible: true,
    selectedTrackIds: new Set(),
  });
});

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

// [キー, 修飾キー, 呼ぶコマンド, Tauri のときだけ効くか]
const CASES: [string, KeyboardEventInit, string, boolean][] = [
  ["f", { ctrlKey: true }, "focusSearch", false],
  ["f", { metaKey: true }, "focusSearch", false],
  ["l", { ctrlKey: true }, "goLibrary", false],
  ["i", { ctrlKey: true }, "getInfo", false],
  [",", { ctrlKey: true }, "openSettings", false],
  ["]", { ctrlKey: true }, "toggleRightPane", false],
  ["1", { ctrlKey: true }, "railNow", false],
  ["2", { metaKey: true }, "railNext", false],
  ["3", { ctrlKey: true }, "railCrate", false],
  ["4", { ctrlKey: true }, "railSimilar", false],
  ["S", { ctrlKey: true, shiftKey: true }, "findSimilar", false],
  ["C", { ctrlKey: true, shiftKey: true }, "addToCrate", false],
  ["/", {}, "focusSearch", false],
  ["a", {}, "toggleAudition", false],
  ["s", {}, "toggleShuffle", false],
  ["r", {}, "cycleRepeat", false],
  [" ", {}, "togglePlay", true],
  ["Enter", {}, "play", true],
  ["j", {}, "prevTrack", true],
  ["k", {}, "nextTrack", true],
];

describe("App のキーボードショートカット → コマンド", () => {
  test("各キーが対応するコマンドを 1 回だけ呼ぶ", async () => {
    await mountApp();
    for (const [k, init, id, tauriOnly] of CASES) {
      calls.ids.length = 0;
      if (tauriOnly) await keyAsTauri(document.body, k, init);
      else await key(document.body, k, init);
      expect(calls.ids, `${JSON.stringify(init)} ${JSON.stringify(k)}`).toEqual([id]);
    }
  }, 30_000);

  test("Ctrl/Cmd+Z は 1 回押すごとに元に戻す。押しっぱなしの自動リピートでは呼ばない", async () => {
    await mountApp();
    await key(document.body, "z", { ctrlKey: true });
    expect(calls.ids).toEqual(["undo"]);
    calls.ids.length = 0;
    await key(document.body, "z", { ctrlKey: true, repeat: true });
    await key(document.body, "z", { metaKey: true, repeat: true });
    expect(calls.ids).toEqual([]);
  }, 30_000);

  test("再生系 (Space / Enter / J / K) は Tauri でなければ何も呼ばない", async () => {
    await mountApp();
    for (const k of [" ", "Enter", "j", "k"]) await key(document.body, k);
    expect(calls.ids).toEqual([]);
  }, 30_000);

  test("入力欄の中では単独キーは効かず、Ctrl/Cmd 系は効く", async () => {
    await mountApp();
    const search = document.getElementById("search-input")!;
    expect(search).not.toBeNull();
    for (const k of ["/", "a", "s", "r"]) await key(search, k);
    expect(calls.ids).toEqual([]);
    await key(search, "l", { ctrlKey: true });
    expect(calls.ids).toEqual(["goLibrary"]);
  }, 30_000);

  test("パレットが開いている間は、Ctrl/Cmd 系も含めてショートカットを効かせない", async () => {
    await mountApp();
    await key(document.body, "k", { ctrlKey: true });
    const input = document.querySelector<HTMLInputElement>(".cmdk-input")!;
    expect(input).not.toBeNull();
    for (const [k, init] of CASES) {
      if (k === "Enter" || (k === "k" && !init.ctrlKey && !init.metaKey)) continue; // Enter はパレットの実行
      await keyAsTauri(input, k, init);
    }
    expect(calls.ids).toEqual([]);
    // Ctrl/Cmd+K で閉じれば、また効く。
    await key(input, "k", { metaKey: true });
    expect(document.querySelector(".cmdk")).toBeNull();
    await key(document.body, "l", { ctrlKey: true });
    expect(calls.ids).toEqual(["goLibrary"]);
  }, 30_000);

  // WebView が止めなかったキーは、macOS がメニューバーの項目として動かす (同じコマンドが 2 回動く)。
  test("メニューバーと同じキー (Cmd) は、どこで押しても必ず止める", async () => {
    await mountApp();
    const keys = [",", "f", "l", "1", "2", "3", "4"];
    const search = document.getElementById("search-input")!;
    for (const target of [document.body, search]) {
      for (const k of keys) expect((await key(target, k, { metaKey: true })).defaultPrevented, k).toBe(true);
    }
    calls.ids.length = 0;
    await key(document.body, "k", { metaKey: true });
    const input = document.querySelector<HTMLInputElement>(".cmdk-input")!;
    for (const k of keys) {
      expect((await key(input, k, { metaKey: true })).defaultPrevented, `palette ${k}`).toBe(true);
    }
    expect(calls.ids).toEqual([]);
  }, 30_000);

  test("本物のコマンドを通すと: Ctrl+L でライブラリへ、/ で検索欄にフォーカス", async () => {
    const { useStore } = await import("../../src/store/useStore");
    calls.through = true;
    await mountApp();
    await act(async () => {
      useStore.setState({ viewMode: "artists" });
    });
    await key(document.body, "l", { ctrlKey: true });
    expect(useStore.getState().viewMode).toBe("library");
    await key(document.body, "/");
    expect(document.activeElement?.id).toBe("search-input");
  }, 30_000);
});
