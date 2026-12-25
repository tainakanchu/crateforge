// @vitest-environment jsdom
/**
 * 曲を出す画面 (曲の一覧・カード・アルバム・アーティスト) を 1 つずつ描画して確かめる。
 * - 再生に失敗したときのエラートースト (docs/ui-spec.md §4.4)
 * - 展開したアルバムの曲一覧で、キーで開いたメニューの対象 (同 §3.10)
 * - 列見出しで選んだ並び順 (ユーザーガイド customize.md「並べ替え（ソート）」)
 */
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { covers } from "behoove";
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { AlbumsView } from "../../src/components/AlbumsView";
import { ArtistsView } from "../../src/components/ArtistsView";
import { TracksView } from "../../src/components/TracksView";
import { TrackTable } from "../../src/components/TrackTable";
import { useStore } from "../../src/store/useStore";
import type { Track } from "../../src/types";
import { albumsGrid } from "./albumsGrid.test-stories.ts";
import { trackActions } from "./trackActions.test-stories.ts";
import { trackList } from "./trackList.test-stories.ts";

const playTrack = vi.hoisted(() => vi.fn<(trackId: number) => Promise<void>>());
vi.mock("../../src/api/playback", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/api/playback")>()),
  getPreviewMode: async () => false,
  setQueue: async () => {},
  playTrack,
}));

// アーティストの画面だけは一覧をバックエンドから取る。ストアの曲を、1 人のアーティストの 1 枚のアルバムとして返す。
vi.mock("../../src/lib/env", () => ({ isTauri: true }));
vi.mock("../../src/api/library", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/api/library")>()),
  countArtists: async () => 1,
  getArtists: async () => [{ name: "Artist", albumCount: 1, trackCount: 1 }],
  getArtistAlbums: async () => [{ albumKey: "album", album: "Album", trackCount: 1, totalTimeMs: 0 }],
  getAlbumTracks: async () => useStore.getState().tracks,
}));

beforeAll(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  Element.prototype.scrollIntoView = () => {};
  // jsdom は大きさを返さないので、行が描かれるように高さを決めておく。
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, value: 800 });
});

const SONG_A = {
  trackId: 1,
  name: "Song A",
  artist: "Artist",
  album: "Album",
  trackNumber: 1,
  fileExists: true,
  locationPath: null,
} as Track;
const SONG_B = { ...SONG_A, trackId: 2, name: "Song B", trackNumber: 2 };
const SONG_C = { ...SONG_A, trackId: 3, name: "Song C", trackNumber: 3 };

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function unmount() {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
}

async function settle(ms = 20) {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms));
  });
}

async function render(view: ReactElement) {
  unmount();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(view);
  });
  await settle();
}

/** selector に合う最初の要素をクリック / ダブルクリックする。 */
async function mouse(type: "click" | "dblclick", selector: string, init: MouseEventInit = {}) {
  await act(async () => {
    container!.querySelector(selector)!.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, ...init }));
  });
  await settle();
}

async function press(key: string, init: KeyboardEventInit = {}) {
  await act(async () => {
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }));
  });
  await settle();
}

const callbacks = { onTracksChanged: () => {}, onEditTrack: () => {}, onConvert: () => {} };

beforeEach(() => {
  // 「最近再生した曲」はストアの tracks をそのまま一覧にする (バックエンドが要らない)。
  useStore.setState({ viewMode: "recent", tracks: [SONG_A, SONG_B, SONG_C], selectedTrackIds: new Set() });
});

afterEach(unmount);

describe("再生の失敗の知らせ方", () => {
  beforeEach(() => {
    vi.spyOn(console, "error").mockImplementation(() => {});
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  /** 各画面で Song A を (album と artist はその全曲を) 再生する操作。 */
  const PLAY = {
    list: async () => {
      await render(<TrackTable {...callbacks} />);
      await mouse("dblclick", ".cb-row");
    },
    listEnter: async () => {
      await render(<TrackTable {...callbacks} />);
      await mouse("click", ".cb-row");
      await press("Enter");
    },
    card: async () => {
      await render(<TracksView {...callbacks} />);
      await mouse("dblclick", ".cb-card");
    },
    album: async () => {
      await render(<AlbumsView reloadKey={0} {...callbacks} />);
      await mouse("dblclick", ".cb-card");
    },
    albumTrack: async () => {
      await render(<AlbumsView reloadKey={0} {...callbacks} />);
      await mouse("click", ".cb-card");
      await mouse("dblclick", ".cov-trk");
    },
    artist: async () => {
      await render(<ArtistsView reloadKey={0} />);
      await mouse("dblclick", ".cb-card");
    },
    artistTrack: async () => {
      await render(<ArtistsView reloadKey={0} />);
      await mouse("click", ".cb-card");
      await mouse("click", ".art-alb-head");
      await mouse("dblclick", ".cov-trk");
    },
  };

  async function errorToasts(play: () => Promise<void>): Promise<string[]> {
    useStore.setState({ toasts: [] });
    await play();
    return useStore
      .getState()
      .toasts.filter((t) => t.kind === "error")
      .map((t) => t.message);
  }

  test("仕様: どの画面からの再生も、失敗したら理由つきのエラートーストを出す", async () => {
    covers(trackActions.stories.failureToastHasReason);
    playTrack.mockRejectedValue(new Error("device busy"));
    for (const [name, play] of Object.entries(PLAY)) {
      expect(await errorToasts(play), name).toEqual([expect.stringMatching(/.+: device busy$/)]);
    }
  }, 30_000);

  // いまは曲の一覧の Enter と、アルバム・アーティストの曲の行では、曲名の無い「再生に失敗しました: …」になる。
  // 直したら .fails とストーリーの deviation を外す。
  test.fails("仕様: 曲を選んで再生したときは、失敗のトーストに曲名を添える", async () => {
    covers(trackActions.stories.playFailureNamesTrack);
    playTrack.mockRejectedValue(new Error("device busy"));
    const named = ["『Song A』を再生できませんでした: device busy"];
    const toasts = {
      list: await errorToasts(PLAY.list),
      listEnter: await errorToasts(PLAY.listEnter),
      card: await errorToasts(PLAY.card),
      albumTrack: await errorToasts(PLAY.albumTrack),
      artistTrack: await errorToasts(PLAY.artistTrack),
    };
    expect(toasts).toEqual({ list: named, listEnter: named, card: named, albumTrack: named, artistTrack: named });
  }, 30_000);

  // いまはカード以外では何も知らせず、アルバム・アーティストの曲の行では代わりに別の曲を鳴らす。
  // 直したら .fails とストーリーの deviation を外す。
  test.fails("仕様: ファイルが見つからない曲の再生も、どの画面でもエラートーストで知らせる", async () => {
    covers(trackActions.stories.missingFilePlayNotified);
    playTrack.mockImplementation(async (trackId) => {
      if (trackId === SONG_A.trackId) throw "ファイルが見つかりません: /a.mp3";
    });
    const missing = { ...SONG_A, fileExists: false };
    const count = async (play: () => Promise<void>) => (await errorToasts(play)).length;

    // 曲を選んで再生する (同じアルバムの Song B は再生できる)。一覧の Enter は、アプリ全体の
    // ショートカットも同じ曲を再生しようとして知らせるので、ここでは見ない。
    useStore.setState({ tracks: [missing, SONG_B] });
    const one = {
      list: await count(PLAY.list),
      card: await count(PLAY.card),
      albumTrack: await count(PLAY.albumTrack),
      artistTrack: await count(PLAY.artistTrack),
    };
    // アルバム・アーティストごと再生する (再生できる曲が 1 曲も無い)。
    useStore.setState({ tracks: [missing] });
    const all = { album: await count(PLAY.album), artist: await count(PLAY.artist) };
    expect({ ...one, ...all }).toEqual({ list: 1, card: 1, albumTrack: 1, artistTrack: 1, album: 1, artist: 1 });
  }, 30_000);
});

describe("展開したアルバムの曲一覧で、アプリケーションキーでメニューを開く", () => {
  const row = (index: number) => `.cov-trk[data-track-index="${index}"]`;
  const ctrl = { ctrlKey: true };

  /** メニューを開いて見出し (「N 曲を選択中」か曲名) を読み、閉じる。 */
  async function menuHeader(key = "ContextMenu", init?: KeyboardEventInit) {
    await press(key, init);
    const header = document.querySelector(".context-menu-header")?.textContent;
    await press("Escape");
    return header;
  }

  beforeEach(async () => {
    await render(<AlbumsView reloadKey={0} {...callbacks} />);
    await mouse("click", ".cb-card");
    await mouse("click", row(0));
    await mouse("click", row(2), ctrl);
  });

  test("仕様: 選択中の曲にカーソルがあれば選択中の曲が、何も選んでいなければカーソルの曲が対象になる (Shift+F10 も同じ)", async () => {
    covers(albumsGrid.stories.menuKeyTargetsSelection);
    expect(await menuHeader()).toBe("2 曲を選択中");
    expect(await menuHeader("F10", { shiftKey: true })).toBe("2 曲を選択中");
    await mouse("click", row(0), ctrl);
    await mouse("click", row(2), ctrl);
    expect(await menuHeader()).toBe("Song C");
  });

  // いまは、カーソルの曲が選択に入っていないと、ほかに選択中の曲があってもカーソルの曲だけになる。
  // 直したら .fails とストーリーの deviation を外す。
  test.fails("仕様: カーソルの曲が選択から外れていても、選択中の曲が対象になる", async () => {
    covers(albumsGrid.stories.menuKeyTargetsSelection);
    await mouse("click", row(1), ctrl);
    await mouse("click", row(1), ctrl);
    expect(await menuHeader()).toBe("2 曲を選択中");
  });
});

describe("列見出しで並べ替える", () => {
  /** 曲名の見出しを 2 回押し、そのたびに並び順の向きと行の順を読む。 */
  async function sortByName(viewMode: "inbox" | "recent") {
    useStore.setState({ viewMode, tracks: [SONG_B, SONG_A, SONG_C], sortField: "artist", sortOrder: "asc" });
    await render(<TrackTable {...callbacks} />);
    const orders: Record<string, (string | undefined)[]> = {};
    for (let i = 0; i < 2; i++) {
      await mouse("click", ".cb-h-id");
      const { sortField, sortOrder } = useStore.getState();
      const rows = [...container!.querySelectorAll<HTMLElement>(".cb-row[data-track-id]")];
      orders[`${sortField} ${sortOrder}`] = rows.map((r) => r.dataset.trackId);
    }
    return orders;
  }

  // いまは見出しの矢印だけが変わり、行は元の順 (B, A, C) のまま。直したら .fails とストーリーの deviation を外す。
  test.fails("仕様: Inbox と最近再生した曲でも、選んだ並び順のとおりに曲が並ぶ", async () => {
    covers(trackList.stories.memoryListsFollowSortOrder);
    const sorted = { "name asc": ["1", "2", "3"], "name desc": ["3", "2", "1"] };
    expect({ inbox: await sortByName("inbox"), recent: await sortByName("recent") }).toEqual({
      inbox: sorted,
      recent: sorted,
    });
  });
});
