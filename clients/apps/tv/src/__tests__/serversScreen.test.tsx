// TV のサーバー一覧（#92）と切替時のキャッシュ消去のテスト。

/* eslint-disable @typescript-eslint/no-require-imports */
import React from "react";
import { Alert } from "react-native";
import { act, fireEvent, render, screen } from "@testing-library/react-native";
import { router } from "expo-router";

jest.mock("react-native-safe-area-context", () => {
  const React = require("react");
  const { View } = require("react-native");
  return {
    SafeAreaView: ({ children, ...props }: Record<string, unknown>) => React.createElement(View, props, children),
    useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
  };
});
const mockFound = new Set<(svc: unknown) => void>();
jest.mock("expo-crateforge-mdns", () => ({
  isAvailable: () => true,
  startDiscovery: jest.fn(),
  stopDiscovery: jest.fn(),
  addServiceFoundListener: (l: (svc: unknown) => void) => {
    mockFound.add(l);
    return { remove: () => mockFound.delete(l) };
  },
  addServiceLostListener: () => ({ remove: () => {} }),
}));

import {
  type ServerEntry,
  type Track,
  resetConnection,
  resetPlayer,
  useConnection,
  usePlayer,
} from "@crateforge/core";
import ServersScreen from "../app/servers";
import { queryClient } from "@/lib/queryClient";
import { installServerScope } from "@/lib/serverScope";
import { resetDiscovery } from "@/lib/mdnsDiscovery";

const A = "AAAAAAAAAAAAAAAA";
const B = "BBBBBBBBBBBBBBBB";

function entry(id: string, baseUrl: string, over: Partial<ServerEntry> = {}): ServerEntry {
  return { id, name: null, alias: null, baseUrl, hasToken: true, lastConnectedAt: 1, addedAt: 1, ...over };
}

const original = (() => {
  const s = useConnection.getState();
  return { switchServer: s.switchServer, removeServer: s.removeServer, renameServer: s.renameServer };
})();

let alertSpy: jest.SpyInstance;

beforeEach(() => {
  resetConnection();
  resetPlayer();
  resetDiscovery();
  mockFound.clear();
  (router.push as jest.Mock).mockClear();
  (router.replace as jest.Mock).mockClear();
  alertSpy = jest.spyOn(Alert, "alert").mockImplementation(() => {});
  useConnection.setState({
    ...original,
    servers: {
      [A]: entry(A, "http://10.0.0.1:8787", { name: "母艦", lastConnectedAt: 200 }),
      [B]: entry(B, "http://10.0.0.2:8787", { name: "持ち出し", lastConnectedAt: 100 }),
    },
    activeServerId: A,
    status: "connected",
    hydrated: true,
  });
});

afterEach(() => {
  alertSpy.mockRestore();
});

function pressAlertButton(text: string) {
  const buttons = alertSpy.mock.calls.at(-1)?.[2] as { text: string; onPress?: () => void }[];
  buttons.find((b) => b.text === text)?.onPress?.();
}

test("サーバー名と接続中を表示し、別サーバーを選ぶと切り替えてホームへ", async () => {
  const sw = jest.fn(async () => ({ ok: true as const }));
  useConnection.setState({ switchServer: sw });
  await render(<ServersScreen />);
  expect(screen.getByText("母艦")).toBeTruthy();
  expect(screen.getByText("接続中")).toBeTruthy();
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("持ち出し"));
  });
  expect(sw).toHaveBeenCalledWith(B);
  expect(router.replace).toHaveBeenCalledWith("/");
});

test("再生中は確認し、キャンセルなら切り替えない", async () => {
  const sw = jest.fn(async () => ({ ok: true as const }));
  useConnection.setState({ switchServer: sw });
  usePlayer.setState({ queue: [{ trackId: 1 } as Track], isPlaying: true });
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("持ち出し"));
  });
  expect(alertSpy).toHaveBeenCalledWith(
    "サーバーを切り替えますか？",
    "再生中のキューは消えます",
    expect.any(Array),
    expect.any(Object),
  );
  await act(async () => pressAlertButton("キャンセル"));
  expect(sw).not.toHaveBeenCalled();
});

test("切替に失敗したら短いエラーを出す", async () => {
  useConnection.setState({
    switchServer: jest.fn(async () => ({ ok: false as const, error: "x", errorKind: "timeout" as const })),
  });
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("持ち出し"));
  });
  expect(screen.getByText("届きません")).toBeTruthy();
  expect(router.replace).not.toHaveBeenCalled();
});

test("削除は別ボタンで、確認してから", async () => {
  const rm = jest.fn(async () => undefined);
  useConnection.setState({ removeServer: rm });
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("持ち出し を削除"));
  });
  expect(alertSpy).toHaveBeenCalledWith("サーバーを削除しますか？", "持ち出し", expect.any(Array), expect.any(Object));
  expect(rm).not.toHaveBeenCalled();
  await act(async () => pressAlertButton("削除"));
  expect(rm).toHaveBeenCalledWith(B);
});

test("名前を変更する", async () => {
  const rn = jest.fn(async () => undefined);
  useConnection.setState({ renameServer: rn });
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("母艦 の名前を変更"));
  });
  await act(async () => {
    await fireEvent.changeText(screen.getByLabelText("サーバーの名前"), "リビング");
  });
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("保存"));
  });
  expect(rn).toHaveBeenCalledWith(A, "リビング");
});

test("mDNS の結果を接続ストアへ渡し、未登録の候補だけを出す（押すと追加モードの接続画面へ）", async () => {
  await render(<ServersScreen />);
  expect(screen.getByText("検索中…")).toBeTruthy();
  await act(async () => {
    mockFound.forEach((l) => l({ name: "Crateforge", host: "10.0.0.7", port: 8787, serverId: A, serverName: "母艦" }));
    mockFound.forEach((l) =>
      l({ name: "Crateforge", host: "10.0.0.9", port: 8787, serverId: "CCCCCCCCCCCCCCCC", serverName: "スタジオ" }),
    );
  });
  // reportDiscovered 経由で接続ストアに入っている（登録済みの A は代替 URL として known）。
  expect(useConnection.getState().discovered.map((d) => d.baseUrl)).toEqual([
    "http://10.0.0.7:8787",
    "http://10.0.0.9:8787",
  ]);
  expect(screen.queryByLabelText("母艦 を追加")).toBeNull();
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("スタジオ を追加"));
  });
  expect(router.push).toHaveBeenCalledWith({
    pathname: "/connect",
    params: { add: "1", address: "10.0.0.9:8787", pair: "1" },
  });
});

test("トークン不一致の登録済みサーバーは「近くのサーバー」に出し、押すとペアリングし直す", async () => {
  useConnection.setState({ status: "error", errorKind: "unauthorized" });
  await render(<ServersScreen />);
  await act(async () => {
    mockFound.forEach((l) => l({ name: "Crateforge", host: "10.0.0.7", port: 8787, serverId: A, serverName: "母艦" }));
    mockFound.forEach((l) => l({ name: "Crateforge", host: "10.0.0.2", port: 8787, serverId: B, serverName: "持ち出し" }));
  });
  // トークンが使える B は出さない。
  expect(screen.queryByLabelText("持ち出し をペアリングし直す")).toBeNull();
  expect(screen.getByText("10.0.0.7:8787 ・ 登録済み")).toBeTruthy();
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("母艦 をペアリングし直す"));
  });
  expect(router.push).toHaveBeenCalledWith({
    pathname: "/connect",
    params: { add: "1", address: "10.0.0.7:8787", pair: "1" },
  });
});

test("切替がトークン不一致で失敗したサーバーも「近くのサーバー」に出す", async () => {
  useConnection.setState({
    switchServer: jest.fn(async () => ({ ok: false as const, error: "x", errorKind: "unauthorized" as const })),
  });
  await render(<ServersScreen />);
  await act(async () => {
    mockFound.forEach((l) => l({ name: "Crateforge", host: "10.0.0.2", port: 8787, serverId: B, serverName: "持ち出し" }));
  });
  expect(screen.queryByLabelText("持ち出し をペアリングし直す")).toBeNull();
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("持ち出し"));
  });
  expect(screen.getByLabelText("持ち出し をペアリングし直す")).toBeTruthy();
});

test("ペアリングし直してつながったら、失敗表示と「近くのサーバー」の候補から外す", async () => {
  useConnection.setState({
    switchServer: jest.fn(async () => ({ ok: false as const, error: "x", errorKind: "unauthorized" as const })),
  });
  await render(<ServersScreen />);
  await act(async () => {
    mockFound.forEach((l) => l({ name: "Crateforge", host: "10.0.0.2", port: 8787, serverId: B, serverName: "持ち出し" }));
  });
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("持ち出し"));
  });
  expect(screen.getByLabelText("持ち出し をペアリングし直す")).toBeTruthy();
  await act(async () => {
    useConnection.setState({ activeServerId: B, status: "connected" });
  });
  expect(screen.queryByLabelText("持ち出し をペアリングし直す")).toBeNull();
  expect(screen.queryByText("トークン不一致")).toBeNull();
});

test("「追加」で追加モードの接続画面へ", async () => {
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("サーバーを追加"));
  });
  expect(router.push).toHaveBeenCalledWith({ pathname: "/connect", params: { add: "1" } });
});

describe("切替でキャッシュを消す", () => {
  let net: Record<string, string>;
  beforeEach(() => {
    net = {};
    global.fetch = jest.fn(async (url: string) => {
      const id = net[new URL(url).origin];
      if (!id) throw new TypeError("Network request failed");
      const body = { name: id, version: "1", trackCount: 1, serverId: id };
      return { ok: true, status: 200, json: async () => body, text: async () => "{}" } as unknown as Response;
    }) as unknown as typeof fetch;
  });

  test("別サーバーへ切り替えると QueryClient のキャッシュが消える", async () => {
    resetConnection();
    const off = installServerScope();
    net["http://10.0.0.1:8787"] = A;
    net["http://10.0.0.2:8787"] = B;
    await useConnection.getState().connect("http://10.0.0.1:8787", null);
    queryClient.setQueryData(["albums"], ["home"]);
    await useConnection.getState().connect("http://10.0.0.1:8787", null);
    expect(queryClient.getQueryData(["albums"])).toEqual(["home"]);
    await useConnection.getState().connect("http://10.0.0.2:8787", null);
    expect(queryClient.getQueryData(["albums"])).toBeUndefined();
    off();
  });
});
