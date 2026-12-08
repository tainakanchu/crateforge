// @vitest-environment jsdom
/**
 * コマンドパレット (#130) を <App /> に組み込んだ状態で確かめる。
 * - パレットでの打鍵・↑↓・ホバーで App / 一覧 / サイドバーが描き直されない (renderCounts.test.tsx と同じ数え方)
 * - パレットの入力欄以外を押してもフォーカスが入力欄に残り、Esc で閉じられる。Triage のキー処理へ漏れない
 * - 実際の getCommandContext と、Toolbar / Sidebar が登録した実処理を通して実行できる (配線の確認)
 * - 開いている間にストアのプレイリストが増えたら、候補に反映される
 */
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { act, type ComponentType } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { Track } from "../../src/types";

const renderCounts = vi.hoisted(() => ({}) as Record<string, number>);

const counted = vi.hoisted(() => {
  return (name: string, orig: unknown): unknown => {
    const o = orig as { $$typeof?: symbol; type?: unknown; compare?: unknown } & ((p: unknown) => unknown);
    const inner = typeof o === "function" ? o : (o.type as (p: unknown) => unknown);
    const Counted = (props: unknown) => {
      renderCounts[name] = (renderCounts[name] ?? 0) + 1;
      return inner(props);
    };
    Object.defineProperty(Counted, "name", { value: name });
    if (typeof o === "function") return Counted;
    return { ...o, type: Counted };
  };
});

function countModule(names: string[]) {
  return async (importOriginal: () => Promise<Record<string, unknown>>) => {
    const mod = await importOriginal();
    const out: Record<string, unknown> = { ...mod };
    for (const n of names) {
      if (n in mod) out[n] = counted(n, mod[n]);
    }
    return out;
  };
}

vi.mock("../../src/components/Sidebar", countModule(["Sidebar"]));
vi.mock("../../src/components/Toolbar", countModule(["Toolbar"]));
vi.mock("../../src/components/TrackTable", countModule(["TrackTable"]));
vi.mock("../../src/components/TriagePanel", countModule(["TriagePanel"]));
vi.mock("../../src/components/RightRail", countModule(["RightRail"]));
vi.mock("../../src/components/PlayerBar", countModule(["PlayerBar"]));
vi.mock("../../src/App", async (importOriginal) => {
  const mod = (await importOriginal()) as { default: unknown };
  return { ...mod, default: counted("App", mod.default) };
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

async function settle(ms = 20) {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms));
  });
}

async function mountApp() {
  const { default: App } = (await import("../../src/App")) as { default: ComponentType };
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(<App />);
  });
  await settle();
}

function resetCounts() {
  for (const k of Object.keys(renderCounts)) delete renderCounts[k];
}

async function key(target: EventTarget, k: string, init: KeyboardEventInit = {}) {
  let ev!: KeyboardEvent;
  await act(async () => {
    ev = new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...init });
    target.dispatchEvent(ev);
  });
  return ev;
}

async function openPalette() {
  await key(document.body, "k", { ctrlKey: true });
  const input = document.querySelector<HTMLInputElement>(".cmdk-input");
  expect(input, "palette input").not.toBeNull();
  return input!;
}

/** React の onChange に届くように、入力欄の値を書き換えて input イベントを送る。 */
async function typeInto(input: HTMLInputElement, value: string) {
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setter.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function mouseDown(target: Element) {
  let ev!: MouseEvent;
  await act(async () => {
    ev = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    target.dispatchEvent(ev);
  });
  return ev;
}

const itemLabels = () =>
  Array.from(document.querySelectorAll(".cmdk-item .cmdk-label")).map((el) => el.textContent);

beforeEach(async () => {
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
    playlists: [],
    recentPlaylistIds: [],
  });
});

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
  resetCounts();
});

describe("コマンドパレット × App", () => {
  test("開く・打鍵・↑↓・ホバーで App / TrackTable / Sidebar などが描き直されない", async () => {
    await mountApp();
    for (const name of ["App", "Sidebar", "Toolbar", "TrackTable", "RightRail", "PlayerBar"]) {
      expect(renderCounts[name] ?? 0, name).toBeGreaterThan(0);
    }
    resetCounts();

    const input = await openPalette();
    await typeInto(input, "s");
    await typeInto(input, "si");
    await typeInto(input, "sim");
    await key(input, "ArrowDown");
    await key(input, "ArrowUp");
    await typeInto(input, "");
    const items = document.querySelectorAll(".cmdk-item");
    expect(items.length).toBeGreaterThan(2);
    await act(async () => {
      items[2].dispatchEvent(new MouseEvent("mousemove", { bubbles: true }));
    });
    // パレットの中身は更新されている (数え漏れではない)。
    expect(document.querySelectorAll(".cmdk-item")[2].getAttribute("data-active")).toBe("true");

    const after = { ...renderCounts };
    console.info("[render counts / palette typing]", JSON.stringify(after));
    for (const name of ["App", "Sidebar", "Toolbar", "TrackTable", "RightRail", "PlayerBar"]) {
      expect(after[name] ?? 0, name).toBe(0);
    }
  }, 30_000);

  test("入力欄以外 (虫眼鏡・該当なし・候補) を押してもフォーカスは入力欄に残る", async () => {
    await mountApp();
    const input = await openPalette();
    expect(document.activeElement).toBe(input);

    const icon = document.querySelector(".cmdk-head svg")!;
    expect((await mouseDown(icon)).defaultPrevented).toBe(true);
    expect((await mouseDown(document.querySelector(".cmdk-head")!)).defaultPrevented).toBe(true);
    expect((await mouseDown(document.querySelector(".cmdk-item")!)).defaultPrevented).toBe(true);
    await typeInto(input, "zzzzqqqxx");
    const empty = document.querySelector(".cmdk-empty")!;
    expect(empty).not.toBeNull();
    expect((await mouseDown(empty)).defaultPrevented).toBe(true);
    // 入力欄そのものは既定の動作 (カーソル位置・選択) のまま。
    expect((await mouseDown(input)).defaultPrevented).toBe(false);
  }, 30_000);

  test("ダイアログ自体にフォーカスがあっても Esc で閉じる", async () => {
    await mountApp();
    await openPalette();
    const dialog = document.querySelector<HTMLElement>(".cmdk")!;
    act(() => dialog.focus());
    await key(dialog, "Escape");
    const { isPaletteOpen } = await import("../../src/store/paletteStore");
    expect(isPaletteOpen()).toBe(false);
    expect(document.querySelector(".cmdk")).toBeNull();
  }, 30_000);

  test("Triage の上で開いている間は、キーが Triage (capture) に漏れない", async () => {
    const { useStore } = await import("../../src/store/useStore");
    useStore.setState({ viewMode: "inbox", triageMode: true });
    await mountApp();
    expect(renderCounts.TriagePanel ?? 0).toBeGreaterThan(0);
    await openPalette();
    const dialog = document.querySelector<HTMLElement>(".cmdk")!;
    act(() => dialog.focus());
    // ダイアログ (入力欄の外) で D / Esc を押しても Triage は抜けない・処理しない。
    await key(dialog, "d");
    expect(useStore.getState().triageMode).toBe(true);
    await key(dialog, "Escape");
    expect(useStore.getState().triageMode).toBe(true);
    // Esc はパレットが受けて閉じる。
    expect(document.querySelector(".cmdk")).toBeNull();
  }, 30_000);

  test("IME 変換の確定 (keyCode 229 / compositionstart〜end) の Enter では実行しない", async () => {
    await mountApp();
    const input = await openPalette();
    await typeInto(input, "キーボードショートカット一覧");
    // WebKit: isComposing = false・keyCode 229
    await key(input, "Enter", { keyCode: 229 } as KeyboardEventInit);
    expect(document.querySelector(".cmdk")).not.toBeNull();
    // compositionstart〜compositionend の間 (isComposing を立てない WebView)
    await act(async () => {
      input.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    });
    await key(input, "Enter");
    expect(document.querySelector(".cmdk")).not.toBeNull();
    await act(async () => {
      input.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true }));
    });
    await key(input, "Enter");
    expect(document.querySelector(".cmdk")).toBeNull();
  }, 30_000);

  test("実際の配線: ツールバー / サイドバーの登録済み処理が有効で、パレットから実行できる", async () => {
    const { command } = await import("../../src/commands/registry");
    await mountApp();
    await openPalette();
    // 実処理を Toolbar / Sidebar が登録するコマンド。登録が無いと「いまは使えません」で無効になる。
    const viaHandler = [
      "newPlaylist",
      "newFolder",
      "importFiles",
      "importFolders",
      "importItunesXml",
      "restoreSmart",
      "exportItunesXml",
      "rescanFiles",
    ] as const;
    const items = Array.from(document.querySelectorAll<HTMLElement>(".cmdk-item"));
    for (const id of viaHandler) {
      const label = command(id).label;
      const li = items.find((el) => el.querySelector(".cmdk-label")?.textContent === label);
      expect(li, label).toBeDefined();
      expect(li!.classList.contains("disabled"), `${label} is enabled`).toBe(false);
    }

    // 新規プレイリスト → Sidebar のインライン入力が開く (registerCommandHandler → startCreate)。
    const input = document.querySelector<HTMLInputElement>(".cmdk-input")!;
    await typeInto(input, command("newPlaylist").label);
    expect(itemLabels()[0]).toBe(command("newPlaylist").label);
    await key(input, "Enter");
    await settle();
    expect(document.querySelector(".cmdk")).toBeNull();
    expect(document.querySelector('input.cb-rename[placeholder="新規プレイリスト…"]')).not.toBeNull();
  }, 30_000);

  test("実際の配線: ショートカット一覧 → App の getCommandContext を通ってダイアログが開く", async () => {
    const { command } = await import("../../src/commands/registry");
    await mountApp();
    const input = await openPalette();
    await typeInto(input, command("openShortcutHelp").label);
    expect(itemLabels()[0]).toBe(command("openShortcutHelp").label);
    await key(input, "Enter");
    await settle();
    expect(document.querySelector(".shortcut-help")).not.toBeNull();
  }, 30_000);

  test("開いている間にプレイリストが増えたら、候補と有効・無効が更新される", async () => {
    const { useStore } = await import("../../src/store/useStore");
    const { command } = await import("../../src/commands/registry");
    await mountApp();
    const input = await openPalette();
    const label = command("openPlaylist").label;
    const find = () =>
      Array.from(document.querySelectorAll<HTMLElement>(".cmdk-item")).find(
        (el) => el.querySelector(".cmdk-label")?.textContent === label,
      );
    expect(find()!.classList.contains("disabled")).toBe(true);
    // ローカル API などでプレイリストが作られた (パレットは開いたまま)。
    await act(async () => {
      useStore.setState({
        playlists: [
          {
            id: 9,
            playlistId: 9,
            persistentId: "P9",
            parentPersistentId: null,
            name: "Summer Mix",
            isFolder: false,
            isSmart: false,
            isUserCreated: true,
            trackCount: 0,
          },
        ] as never,
      });
    });
    expect(find()!.classList.contains("disabled")).toBe(false);
    // 最初の Enter で次の段へ進み、増えたプレイリストが出る。
    await typeInto(input, label);
    await key(input, "Enter");
    expect(itemLabels()).toContain("Summer Mix");
  }, 30_000);
});
