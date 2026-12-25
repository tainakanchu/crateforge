// @vitest-environment jsdom
/**
 * コマンドパレット (#130) を <App /> に組み込んだ状態で確かめる。
 * - パレットでの打鍵・↑↓・ホバーで App / 一覧 / サイドバーが描き直されない (renderCounts.test.tsx と同じ数え方)
 * - パレットの入力欄以外を押してもフォーカスが入力欄に残り、Esc で閉じられる。Triage のキー処理へ漏れない
 * - 実際の getCommandContext と、Toolbar / Sidebar が登録した実処理を通して実行できる (配線の確認)
 * - 開いている間にストアのプレイリストが増えたら、候補に反映される
 */
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { covers } from "behoove";
import { act, type ComponentType } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { Track } from "../../src/types";
import { commandPalette } from "./commandPalette.test-stories.ts";
import { shortcuts } from "./shortcuts.test-stories.ts";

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

async function mouseMove(target: Element, clientX: number, clientY: number) {
  await act(async () => {
    target.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, clientX, clientY }));
  });
}

const activeIndex = () =>
  Array.from(document.querySelectorAll(".cmdk-item")).findIndex((el) => el.getAttribute("data-active") === "true");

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
    await mouseMove(items[1], 10, 10);
    await mouseMove(items[2], 10, 40);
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
    covers(commandPalette.stories.choosesByKeyboard);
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
    covers(commandPalette.stories.suspendsPlaybackKeys);
    const { useStore } = await import("../../src/store/useStore");
    const T2 = { ...TRACK, trackId: 2, name: "Second" } as Track;
    useStore.setState({ viewMode: "inbox", triageMode: true });
    await mountApp();
    // 非 Tauri ではマウント時に Inbox の曲が空にされるので、描画後に入れる。
    await act(async () => {
      useStore.setState({ tracks: [TRACK, T2], triageIndex: 0, crate: [] });
    });
    expect(renderCounts.TriagePanel ?? 0).toBeGreaterThan(0);
    // 前提: パレットが閉じていれば、同じキーで Triage が動く (C で Crate に入る)。
    await key(document.body, "c");
    expect(useStore.getState().crate.map((t) => t.trackId)).toEqual([1]);
    useStore.setState({ crate: [] });

    await openPalette();
    const dialog = document.querySelector<HTMLElement>(".cmdk")!;
    act(() => dialog.focus());
    // ダイアログ (入力欄の外) で押しても Triage は処理しない:
    // D (完了: 一覧から外れる)・C (Crate へ)・J (次の曲)・S (あとで: 次の曲)。
    for (const k of ["d", "c", "j", "s", "ArrowDown", " "]) {
      act(() => dialog.focus());
      await key(dialog, k);
    }
    const st = useStore.getState();
    expect(st.tracks.map((t) => t.trackId)).toEqual([1, 2]);
    expect(st.crate).toEqual([]);
    expect(st.triageIndex).toBe(0);
    // Esc はパレットが受けて閉じ、Triage は抜けない。
    act(() => dialog.focus());
    await key(dialog, "Escape");
    expect(useStore.getState().triageMode).toBe(true);
    expect(document.querySelector(".cmdk")).toBeNull();
  }, 30_000);

  test("「戻る」ボタンにフォーカスがあるときの Enter / Space は戻る操作に任せ、候補を実行しない", async () => {
    const { useStore } = await import("../../src/store/useStore");
    const { command } = await import("../../src/commands/registry");
    await mountApp();
    // 一覧の切り替えで選択が消えるので、描画後に選ぶ。
    await act(async () => {
      useStore.setState({ selectedTrackIds: new Set([1]) });
    });
    const input = await openPalette();
    await typeInto(input, command("rate").label);
    expect(itemLabels()[0]).toBe(command("rate").label);
    await key(input, "Enter");
    const crumb = document.querySelector<HTMLButtonElement>(".cmdk-crumb")!;
    expect(crumb).not.toBeNull();
    const before = itemLabels();
    act(() => crumb.focus());
    for (const k of ["Enter", " "]) {
      const ev = await key(crumb, k);
      // 既定動作 (ボタンのクリック = 戻る) を止めない。
      expect(ev.defaultPrevented, k).toBe(false);
      // 候補は実行されず、パレットは同じ段のまま。
      expect(document.querySelector(".cmdk")).not.toBeNull();
      expect(itemLabels()).toEqual(before);
    }
    // クリック (Enter / Space の既定動作) で戻る。
    await act(async () => crumb.click());
    expect(document.querySelector(".cmdk-crumb")).toBeNull();
  }, 30_000);

  test("位置の変わらない mousemove (スクロールで行がカーソルの下に来ただけ) では選択を動かさない", async () => {
    await mountApp();
    const input = await openPalette();
    const items = () => document.querySelectorAll(".cmdk-item");
    // 開いて最初の mousemove は位置を覚えるだけ。
    await mouseMove(items()[3], 50, 50);
    expect(activeIndex()).toBe(0);
    // 実際に動かせば選ぶ。
    await mouseMove(items()[2], 50, 60);
    expect(activeIndex()).toBe(2);
    // キーで動かしたあと、同じ位置のまま別の行に mousemove が来ても選択はキーのまま。
    await key(input, "ArrowDown");
    await key(input, "ArrowDown");
    expect(activeIndex()).toBe(4);
    await mouseMove(items()[1], 50, 60);
    expect(activeIndex()).toBe(4);
  }, 30_000);

  test("IME 変換の確定 (keyCode 229 / compositionstart〜end) の Enter では実行しない", async () => {
    covers(commandPalette.stories.choosesByKeyboard);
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
      "importM3u",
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
    covers(commandPalette.stories.choosesByKeyboard);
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
    covers(commandPalette.stories.goesThroughSecondStep);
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

  test("閉じると元の要素へフォーカスが戻り、選んだ処理はその後に走る (検索にフォーカス)", async () => {
    const { command } = await import("../../src/commands/registry");
    await mountApp();
    const origin = document.createElement("button");
    document.body.appendChild(origin);
    act(() => origin.focus());

    // Esc で閉じたら元の要素へ。
    let input = await openPalette();
    expect(document.activeElement).toBe(input);
    await key(input, "Escape");
    expect(document.activeElement).toBe(origin);

    // 「検索にフォーカス」: 閉じたときの復帰のあとで実行するので、検索欄にフォーカスが残る。
    input = await openPalette();
    await typeInto(input, command("focusSearch").label);
    expect(itemLabels()[0]).toBe(command("focusSearch").label);
    await key(input, "Enter");
    await settle();
    expect(document.activeElement?.id).toBe("search-input");
    origin.remove();
  }, 30_000);

  test("パレットから開いたジャンルタグのダイアログ: 入力で App を描き直さず、キャンセルしても書きかけが残る", async () => {
    const { useStore } = await import("../../src/store/useStore");
    const { command } = await import("../../src/commands/registry");
    await mountApp();
    // 一覧の切り替えで選択が消えるので、描画後に選ぶ。
    await act(async () => {
      useStore.setState({ selectedTrackIds: new Set([1]) });
    });
    const open = async () => {
      const input = await openPalette();
      await typeInto(input, command("addTag").label);
      expect(itemLabels()[0]).toBe(command("addTag").label);
      await key(input, "Enter");
      await settle();
      const tagInput = document.querySelector<HTMLInputElement>(".modal input.rip-input");
      expect(tagInput, "tag input").not.toBeNull();
      return tagInput!;
    };
    const tagInput = await open();
    resetCounts();
    await typeInto(tagInput, "D");
    await typeInto(tagInput, "De");
    expect(tagInput.value).toBe("De");
    expect(renderCounts.App ?? 0).toBe(0);
    // キャンセルして開き直すと書きかけが残る。
    const cancel = Array.from(document.querySelectorAll<HTMLButtonElement>(".modal button.toolbar-btn")).find(
      (b) => !b.classList.contains("primary"),
    )!;
    await act(async () => cancel.click());
    expect(document.querySelector(".modal input.rip-input")).toBeNull();
    expect((await open()).value).toBe("De");
  }, 30_000);

  test("ほかのダイアログ (ショートカット一覧) が開いている間は Ctrl+K で開かない", async () => {
    covers(commandPalette.stories.staysClosedOverDialogs, shortcuts.stories.openPanelKeys);
    await mountApp();
    await key(document.body, "?");
    expect(document.querySelector(".shortcut-help")).not.toBeNull();
    await key(document.body, "k", { ctrlKey: true });
    expect(document.querySelector(".cmdk")).toBeNull();
  }, 30_000);
});
