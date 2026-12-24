// @vitest-environment jsdom
/**
 * 画面を開いたときの並び順を確かめる。並び順はストアが画面ごとに覚えていて、
 * 開いた画面のものが一覧の取得 (lib/trackListQuery.ts) に渡る。
 */
import { beforeEach, describe, expect, test } from "vitest";
import { covers } from "behoove";
import { goView, openPlaylist } from "../../src/lib/navigation.ts";
import { resolveTrackListQuery } from "../../src/lib/trackListQuery.ts";
import { useStore } from "../../src/store/useStore";
import type { DisplayMode, Playlist, SortField } from "../../src/types";
import { smartPlaylist } from "./smartPlaylist.test-stories.ts";
import { trackList } from "./trackList.test-stories.ts";

const playlist = (playlistId: number, isSmart: boolean) =>
  ({ playlistId, name: `Playlist ${playlistId}`, isSmart, isFolder: false }) as Playlist;
const [NORMAL, OTHER, SMART] = [playlist(1, false), playlist(2, false), playlist(3, true)];

beforeEach(() => {
  useStore.setState({ playlists: [NORMAL, OTHER, SMART], sortByScope: {}, displayMode: "list" });
  goView(useStore.getState(), "library");
});

describe("画面ごとに並び順を覚える", () => {
  test("仕様: ライブラリ・Inbox・最近再生・アーティスト・プレイリストは、並び順を別々に覚える", () => {
    covers(trackList.stories.sortRememberedPerView);
    const st = useStore.getState();
    const views: [open: () => void, field: SortField][] = [
      [() => goView(st, "library"), "bpm"],
      [() => goView(st, "inbox"), "year"],
      [() => goView(st, "recent"), "rating"],
      [() => goView(st, "artists"), "trackCount"],
      [() => openPlaylist(st, NORMAL.playlistId), "genre"],
      [() => openPlaylist(st, OTHER.playlistId), "artist"],
    ];
    for (const [open, field] of views) {
      open();
      st.toggleSort(field);
    }
    for (const [open, field] of views) {
      open();
      expect(useStore.getState().sortField).toBe(field);
    }
  });

  // いまはアルバム表示とリスト表示が同じ並び順を共有し、アルバム表示を年順にするとリスト表示も年順になる。
  // 直したら .fails とストーリーの deviation を外す。
  test.fails("仕様: アルバム表示は、並び順をリスト表示とは別に覚える", () => {
    covers(trackList.stories.sortRememberedPerView);
    const st = useStore.getState();
    st.toggleSort("bpm");
    st.setDisplayMode("albums");
    st.toggleSort("year");
    const sortIn = (mode: DisplayMode) => {
      st.setDisplayMode(mode);
      return useStore.getState().sortField;
    };
    expect({ list: sortIn("list"), albums: sortIn("albums") }).toEqual({ list: "bpm", albums: "year" });
  });
});

describe("プレイリストを開いたときの並び", () => {
  /** 開いたときに一覧の取得へ渡す並び。 */
  function sortFieldOnOpen(pl: Playlist) {
    openPlaylist(useStore.getState(), pl.playlistId);
    const query = resolveTrackListQuery({ ...useStore.getState(), playlistIsSmart: pl.isSmart });
    return query.kind === "playlist" ? query.sortField : query.kind;
  }
  // 並びを渡さない ("playlistOrder" も同じ) と、バックエンドはプレイリスト自身の順で返す
  // (通常のプレイリストは保存した曲順、スマートプレイリストは条件の「並び替え」)。
  const OWN_ORDER = [undefined, "playlistOrder"];

  test("仕様: 通常のプレイリストは、保存した曲順 (プレイリスト順) で並ぶ", () => {
    expect(OWN_ORDER).toContain(sortFieldOnOpen(NORMAL));
  });

  // いまは曲名の昇順を渡すので、条件の「並び替え」の設定が一覧に効かない。
  // 直したら .fails とストーリーの deviation を外す。
  test.fails("仕様: スマートプレイリストは、条件の「並び替え」で決めた順に並ぶ", () => {
    covers(smartPlaylist.stories.sortDefinesListOrder);
    expect(OWN_ORDER).toContain(sortFieldOnOpen(SMART));
  });
});
