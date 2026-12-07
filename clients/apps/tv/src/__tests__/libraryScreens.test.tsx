// TV のライブラリ画面（アルバム / アーティスト / 検索）の配線テスト。
// 一覧の並び順と、検索語の最小長（CJK は 1 文字から）を画面レベルで固定する。

import React, { type ReactNode } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, waitFor } from "@testing-library/react-native";

import { type Album, type Artist, ApiClient, useConnection } from "@crateforge/core";

// Focusable は reanimated に依存するので、ラベルを持つだけの View に差し替える。
/* eslint-disable @typescript-eslint/no-require-imports */
jest.mock("@/components/focus", () => {
  const React = require("react");
  const { View } = require("react-native");
  return {
    Focusable: ({
      children,
      accessibilityLabel,
      onSelect,
    }: {
      children: ReactNode;
      accessibilityLabel?: string;
      onSelect?: () => void;
    }) => React.createElement(View, { accessibilityLabel, accessible: true, onPress: onSelect }, children),
  };
});

import AlbumsScreen from "../app/albums";
import ArtistsScreen from "../app/artists";
import SearchScreen from "../app/search";

/** URL のパスごとに応答を返す fetch モック。呼ばれた URL を記録する。 */
function mockApi(routes: Record<string, unknown>) {
  const urls: string[] = [];
  jest.spyOn(global, "fetch").mockImplementation((input) => {
    const url = String(input);
    urls.push(url);
    const path = new URL(url).pathname;
    const body = routes[path] ?? [];
    return Promise.resolve({
      ok: true,
      status: 200,
      json: () => Promise.resolve(body),
      text: () => Promise.resolve(JSON.stringify(body)),
    } as Response);
  });
  return urls;
}

function renderScreen(ui: React.ReactElement) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
  return render(<QueryClientProvider client={qc}>{ui}</QueryClientProvider>);
}

const album = (name: string, albumArtist: string | null, id: number): Album => ({
  album: name,
  albumArtist,
  trackCount: 1,
  sampleTrackId: id,
});

const artist = (name: string, id: number): Artist => ({ artist: name, trackCount: 1, sampleTrackId: id });

/** 「…, N曲」というラベルの行（アルバム行 / アーティスト行）の名前を表示順に返す。 */
function rowNames(screen: Awaited<ReturnType<typeof render>>): string[] {
  return screen
    .getAllByLabelText(/曲$/)
    .map((el) => String(el.props.accessibilityLabel).replace(/, .*$/, ""));
}

beforeEach(() => {
  useConnection.setState({
    client: new ApiClient({ baseUrl: "http://host:8787", token: null }),
    status: "connected",
  });
});

afterEach(() => {
  jest.restoreAllMocks();
  useConnection.setState({ client: null, status: "idle", baseUrl: null, errorKind: null });
});

describe("TV アルバム一覧の並び順", () => {
  test("名前の自然順（mobile と同じ）。不明なアルバムは末尾", async () => {
    mockApi({
      "/api/albums": [
        album("Zeta", "Alpha", 1),
        album("", null, 2),
        album("Beta", "Bravo", 3),
        album("Alpha LP", "Alpha", 4),
        album("Middle", null, 5),
        album("Track 10", "Zed", 6),
        album("track 2", "Zed", 7),
      ],
    });
    const screen = await renderScreen(<AlbumsScreen />);
    await waitFor(() => expect(screen.getByText("Zeta")).toBeTruthy());
    expect(rowNames(screen)).toEqual([
      "Alpha LP",
      "Beta",
      "Middle",
      "track 2",
      "Track 10",
      "Zeta",
      "不明なアルバム",
    ]);
  });
});

describe("TV アルバム一覧: 同名のアルバム", () => {
  test("同名どうしはアルバムアーティスト順（mobile と同じ core の比較）", async () => {
    mockApi({
      "/api/albums": [
        album("Greatest Hits", "Queen", 1),
        album("Another", "Zed", 2),
        album("Greatest Hits", "ABBA", 3),
      ],
    });
    const screen = await renderScreen(<AlbumsScreen />);
    await waitFor(() => expect(screen.getByText("Another")).toBeTruthy());
    expect(screen.getAllByLabelText(/曲$/).map((el) => String(el.props.accessibilityLabel))).toEqual([
      "Another, Zed ・ 1曲",
      "Greatest Hits, ABBA ・ 1曲",
      "Greatest Hits, Queen ・ 1曲",
    ]);
  });
});

describe("TV アルバム一覧: 不明なアルバムの分割（#281）", () => {
  test("アーティストごと / フォルダごとの行が末尾に並び、詳細は albumKey でその行の曲だけ", async () => {
    const urls = mockApi({
      "/api/albums": [
        { album: "", albumArtist: null, trackCount: 2, sampleTrackId: 7, albumKey: "unkd:c:/rips/disc", folderPath: "C:\\Rips\\Disc" },
        { album: "", albumArtist: "Kumo", trackCount: 1, sampleTrackId: 8, albumKey: "unka:kumo" },
        album("Blue", "Aoi", 1),
      ],
      // 古いホストのように不明なアルバムの曲を全部返しても、キーで絞る。
      "/api/tracks": [
        { trackId: 11, id: 11, name: "Folder Song", album: null, artist: null, albumArtist: null, compilation: false, locationPath: "C:\\Rips\\Disc\\1.mp3" },
        { trackId: 12, id: 12, name: "Kumo Song", album: "", artist: "Kumo", albumArtist: null, compilation: false, locationPath: "C:\\Rips\\Disc\\2.mp3" },
      ],
    });
    const screen = await renderScreen(<AlbumsScreen />);
    await waitFor(() => expect(screen.getByText("Blue")).toBeTruthy());
    expect(screen.getAllByLabelText(/曲$/).map((el) => String(el.props.accessibilityLabel))).toEqual([
      "Blue, Aoi ・ 1曲",
      "不明なアルバム, Kumo ・ 1曲",
      "不明なアルバム, Disc ・ 2曲",
    ]);

    await act(async () => {
      fireEvent.press(screen.getByLabelText("不明なアルバム, Disc ・ 2曲"));
    });
    await waitFor(() => expect(screen.getByText("Folder Song")).toBeTruthy());
    expect(screen.queryByText("Kumo Song")).toBeNull();
    expect(urls.some((u) => u.includes("albumKey=unkd%3Ac%3A%2Frips%2Fdisc"))).toBe(true);
  });
});

describe("TV アーティスト一覧の並び順", () => {
  test("名前の自然順（mobile と同じ）。不明なアーティストは末尾", async () => {
    mockApi({
      "/api/artists": [artist("Zed", 1), artist("", 2), artist("abba", 3), artist("Artist 10", 4), artist("Artist 2", 5)],
    });
    const screen = await renderScreen(<ArtistsScreen />);
    await waitFor(() => expect(screen.getByText("Zed")).toBeTruthy());
    expect(rowNames(screen)).toEqual(["abba", "Artist 2", "Artist 10", "Zed", "不明なアーティスト"]);
  });
});

describe("TV: デスクトップに届かない間の空表示", () => {
  test("データが無いときは「ありません」ではなく接続待ちと出す", async () => {
    const urls = mockApi({});
    useConnection.setState({ client: null, status: "error", baseUrl: "http://host:8787", errorKind: "network" });
    const screen = await renderScreen(<AlbumsScreen />);
    expect(screen.getByText("デスクトップへの接続を待っています…")).toBeTruthy();
    expect(screen.queryByText(/ありません/)).toBeNull();
    expect(urls).toEqual([]);
  });

  test("接続中で本当に 0 件なら従来どおりの空表示", async () => {
    mockApi({ "/api/albums": [] });
    const screen = await renderScreen(<AlbumsScreen />);
    await waitFor(() => expect(screen.queryByText("デスクトップへの接続を待っています…")).toBeNull());
    await waitFor(() => expect(screen.getByText(/ありません/)).toBeTruthy());
  });
});

describe("TV 検索の最小長", () => {
  const DEBOUNCE_MS = 300;
  const wait = (ms: number) => act(async () => new Promise<void>((r) => setTimeout(r, ms)));

  async function type(text: string) {
    const urls = mockApi({ "/api/tracks": [] });
    const screen = await renderScreen(<SearchScreen />);
    await act(async () => {
      fireEvent.changeText(screen.getByLabelText("検索"), text);
    });
    await wait(DEBOUNCE_MS + 100);
    return { urls, screen };
  }

  test("CJK は 1 文字で問い合わせる", async () => {
    const { urls } = await type("あ");
    expect(urls).toHaveLength(1);
    expect(urls[0]).toContain("/api/tracks");
    expect(new URL(urls[0]).searchParams.get("q")).toBe("あ");
  });

  test("英数字 1 文字では問い合わせない（案内のまま）", async () => {
    const { urls, screen } = await type("a");
    expect(urls).toEqual([]);
    expect(screen.getByText("曲名・アーティスト名で検索してください")).toBeTruthy();
  });

  test("英数字は 2 文字から問い合わせる", async () => {
    const { urls } = await type("ab");
    expect(urls).toHaveLength(1);
    expect(new URL(urls[0]).searchParams.get("q")).toBe("ab");
  });
});
