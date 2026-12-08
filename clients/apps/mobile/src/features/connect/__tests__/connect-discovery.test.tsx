// 接続画面の「近くのサーバー」（#92）: 登録済みのサーバーもペアリングし直し用に出す。
/* eslint-disable import/first -- jest.mock の後に import する（モック対象を先に差し替えるため） */

import { act, render, screen } from "@testing-library/react-native";
import { useLocalSearchParams } from "expo-router";

jest.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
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

import { type ServerEntry, useConnection } from "@crateforge/core";
import ConnectScreen from "@/app/connect";
import { resetDiscovery } from "@/lib/mdnsDiscovery";
import { resetTestState } from "@/test-utils";

const A = "AAAAAAAAAAAAAAAA";
const B = "BBBBBBBBBBBBBBBB";

function entry(id: string, baseUrl: string, over: Partial<ServerEntry> = {}): ServerEntry {
  return { id, name: null, alias: null, baseUrl, hasToken: true, lastConnectedAt: 1, addedAt: 1, ...over };
}

function emitFound() {
  mockFound.forEach((l) => l({ name: "母艦", host: "10.0.0.1", port: 8787, serverId: A }));
  mockFound.forEach((l) => l({ name: "持ち出し", host: "10.0.0.2", port: 8787, serverId: B }));
  mockFound.forEach((l) => l({ name: "スタジオ", host: "10.0.0.9", port: 8787, serverId: "CCCCCCCCCCCCCCCC" }));
}

beforeEach(() => {
  resetTestState();
  resetDiscovery();
  mockFound.clear();
  useConnection.setState({
    servers: {
      [A]: entry(A, "http://10.0.0.1:8787", { name: "母艦" }),
      [B]: entry(B, "http://10.0.0.2:8787", { name: "持ち出し" }),
    },
    activeServerId: A,
    baseUrl: "http://10.0.0.1:8787",
    status: "error",
    errorKind: "unauthorized",
  });
});

afterEach(() => {
  (useLocalSearchParams as jest.Mock).mockReturnValue({});
});

it("再接続（トークン入れ直し）では登録済みのサーバーも「登録済み」として出す", async () => {
  (useLocalSearchParams as jest.Mock).mockReturnValue({ reauth: "1" });
  await render(<ConnectScreen />);
  await act(async () => emitFound());
  expect(screen.getByLabelText("母艦 (10.0.0.1:8787) に接続")).toBeTruthy();
  expect(screen.getByLabelText("持ち出し (10.0.0.2:8787) に接続")).toBeTruthy();
  expect(screen.getByLabelText("スタジオ (10.0.0.9:8787) に接続")).toBeTruthy();
  expect(screen.getAllByText("登録済み")).toHaveLength(2);
});

it("追加モードでは、ペアリングし直しが要る登録済みサーバーだけを出す", async () => {
  (useLocalSearchParams as jest.Mock).mockReturnValue({ add: "1" });
  await render(<ConnectScreen />);
  await act(async () => emitFound());
  // A はアクティブで 401 → 出す。B はトークンが使える → 出さない。
  expect(screen.getByLabelText("母艦 (10.0.0.1:8787) に接続")).toBeTruthy();
  expect(screen.queryByLabelText("持ち出し (10.0.0.2:8787) に接続")).toBeNull();
  expect(screen.getByLabelText("スタジオ (10.0.0.9:8787) に接続")).toBeTruthy();
});
