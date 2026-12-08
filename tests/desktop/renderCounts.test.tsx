// @vitest-environment jsdom
/**
 * 再生中の位置更新 (playback.positionMs, 250ms ごと) で再レンダーされるのが
 * 再生位置を表示する部品 (SeekBar) だけであることを確かめる (#293)。
 *
 * 各コンポーネントのモジュールを「呼ばれた回数を数えてから本物を呼ぶ」関数に差し替え、
 * <App /> を jsdom に描画したうえでストアの positionMs を進める。
 */
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { act, type ComponentType } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { Track } from "../../src/types";

const renderCounts = vi.hoisted(() => ({}) as Record<string, number>);

// 関数コンポーネント (または memo) を、描画回数を数えるラッパーに置き換える。
// 本物は関数として呼ぶので、hooks はラッパーのものとして動く (挙動は変わらない)。
const counted = vi.hoisted(() => {
  return (name: string, orig: unknown): unknown => {
    const o = orig as { $$typeof?: symbol; type?: unknown; compare?: unknown } & ((p: unknown) => unknown);
    const inner = (typeof o === "function" ? o : (o.type as (p: unknown) => unknown));
    const Counted = (props: unknown) => {
      renderCounts[name] = (renderCounts[name] ?? 0) + 1;
      return inner(props);
    };
    Object.defineProperty(Counted, "name", { value: name });
    if (typeof o === "function") return Counted;
    // memo(Comp, compare) を保つ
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
vi.mock("../../src/components/TracksView", countModule(["TracksView"]));
vi.mock("../../src/components/AlbumsView", countModule(["AlbumsView"]));
vi.mock("../../src/components/ArtistsView", countModule(["ArtistsView"]));
vi.mock("../../src/components/TriagePanel", countModule(["TriagePanel"]));
vi.mock("../../src/components/RightRail", countModule(["RightRail"]));
vi.mock("../../src/components/PlayerBar", countModule(["PlayerBar"]));
vi.mock("../../src/components/SeekBar", countModule(["SeekBar"]));
vi.mock("../../src/App", async (importOriginal) => {
  const mod = (await importOriginal()) as { default: unknown };
  return { ...mod, default: counted("App", mod.default) };
});

// jsdom に無い API の最小スタブ。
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
  // 右ペインが畳まれない幅にする (App は狭いウィンドウで右ペインを隠す)。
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

const PLAYING = {
  isPlaying: true,
  currentTrackId: 1,
  positionMs: 10_000,
  durationMs: 200_000,
  shuffle: false,
  repeat: "off" as const,
  volume: 1,
};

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
  // マウント直後の effect による再描画を落ち着かせる。
  await act(async () => {
    await new Promise((r) => setTimeout(r, 20));
  });
}

async function tick(n: number) {
  const { useStore } = await import("../../src/store/useStore");
  for (let i = 0; i < n; i++) {
    await act(async () => {
      const pb = useStore.getState().playback;
      useStore.getState().setPlayback({ ...pb, positionMs: pb.positionMs + 250 });
    });
  }
}

function resetCounts() {
  for (const k of Object.keys(renderCounts)) delete renderCounts[k];
}

beforeEach(async () => {
  const { useStore } = await import("../../src/store/useStore");
  useStore.setState({
    tracks: [TRACK],
    playback: { ...PLAYING },
    viewMode: "library",
    displayMode: "list",
    triageMode: false,
    rightRailVisible: true,
  });
});

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
  resetCounts();
});

const VIEW_CASES = [
  { label: "list (TrackTable)", state: { displayMode: "list" as const }, view: "TrackTable" },
  { label: "tracks (TracksView)", state: { displayMode: "tracks" as const }, view: "TracksView" },
  { label: "albums (AlbumsView)", state: { displayMode: "albums" as const }, view: "AlbumsView" },
  { label: "artists (ArtistsView)", state: { viewMode: "artists" as const }, view: "ArtistsView" },
  {
    label: "inbox triage (TriagePanel)",
    state: { viewMode: "inbox" as const, triageMode: true },
    view: "TriagePanel",
  },
];

describe("再生位置の更新で再レンダーされる範囲 (#293)", () => {
  for (const c of VIEW_CASES) {
    test(`${c.label}: positionMs の更新は SeekBar だけを描き直す`, async () => {
      const { useStore } = await import("../../src/store/useStore");
      useStore.setState(c.state);
      await mountApp();
      // 描画されていることの確認 (数え漏れで 0 になっていないこと)
      for (const name of ["App", "Sidebar", "Toolbar", "RightRail", "PlayerBar", c.view]) {
        expect(renderCounts[name] ?? 0, name).toBeGreaterThan(0);
      }
      expect(renderCounts.SeekBar ?? 0).toBeGreaterThan(0);

      resetCounts();
      await tick(4);
      const after = { ...renderCounts };
      // 計測値はテスト出力で確認できるように残す。
      console.info(`[render counts / 4 ticks] ${c.label}:`, JSON.stringify(after));

      expect(after.SeekBar).toBe(4);
      // 描画されていたものはすべて 0 回 (SeekBar 以外)。
      expect(Object.keys(after).sort()).toEqual(["SeekBar"]);
      for (const name of ["App", "Sidebar", "Toolbar", "RightRail", "PlayerBar", c.view]) {
        expect(after[name] ?? 0, name).toBe(0);
      }
    }, 30_000);
  }

  test("再生/一時停止の切り替えでは PlayerBar が描き直される (購読の取りこぼしがない)", async () => {
    const { useStore } = await import("../../src/store/useStore");
    await mountApp();
    resetCounts();
    await act(async () => {
      useStore.getState().setPlayback({ ...useStore.getState().playback, isPlaying: false });
    });
    expect(renderCounts.PlayerBar ?? 0).toBeGreaterThan(0);
    expect(container!.querySelector(".cb-seek")?.textContent).toContain("0:10");
  }, 30_000);
});
