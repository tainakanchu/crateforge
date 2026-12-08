// ルーティングのゲート（_layout の Gate）のテスト。複数サーバー（#92）での振り分けを含む。

/* eslint-disable @typescript-eslint/no-require-imports */
import { render } from "@testing-library/react-native";
import { router } from "expo-router";

import { type ServerEntry, useConnection } from "@crateforge/core";
import { Gate } from "@/app/_layout";
import { resetTestState } from "@/test-utils";

const { useSegments, useGlobalSearchParams } = require("expo-router") as {
  useSegments: jest.Mock;
  useGlobalSearchParams: jest.Mock;
};

const entry = (id: string): ServerEntry => ({
  id,
  name: null,
  alias: null,
  baseUrl: `http://${id}:8787`,
  hasToken: true,
  lastConnectedAt: 1,
  addedAt: 1,
});

beforeEach(() => {
  resetTestState();
  (router.replace as jest.Mock).mockClear();
  useSegments.mockReturnValue([]);
  useGlobalSearchParams.mockReturnValue({});
});

afterEach(() => {
  useSegments.mockReturnValue([]);
  useGlobalSearchParams.mockReturnValue({});
});

it("何も無ければ接続画面へ", async () => {
  useConnection.setState({ hydrated: true, status: "idle", servers: {} });
  await render(<Gate />);
  expect(router.replace).toHaveBeenCalledWith("/connect");
});

it("アクティブ無しで登録済みサーバーがあればサーバー一覧へ", async () => {
  useConnection.setState({ hydrated: true, status: "idle", servers: { a: entry("a") }, activeServerId: null });
  await render(<Gate />);
  expect(router.replace).toHaveBeenCalledWith("/servers");
});

it("サーバー一覧・接続画面にいる間はそのまま", async () => {
  useConnection.setState({ hydrated: true, status: "idle", servers: { a: entry("a") }, activeServerId: null });
  useSegments.mockReturnValue(["servers"]);
  await render(<Gate />);
  useSegments.mockReturnValue(["connect"]);
  await render(<Gate />);
  expect(router.replace).not.toHaveBeenCalled();
});

it("一覧にいて最後のサーバーを消したら接続画面へ", async () => {
  useConnection.setState({ hydrated: true, status: "idle", servers: {}, activeServerId: null });
  useSegments.mockReturnValue(["servers"]);
  await render(<Gate />);
  expect(router.replace).toHaveBeenCalledWith("/connect");
});

it("接続できたら接続画面から / へ。追加モードでは戻さない", async () => {
  useConnection.setState({ hydrated: true, status: "connected", baseUrl: "http://a:8787" });
  useSegments.mockReturnValue(["connect"]);
  useGlobalSearchParams.mockReturnValue({ add: "1" });
  await render(<Gate />);
  expect(router.replace).not.toHaveBeenCalled();

  useGlobalSearchParams.mockReturnValue({});
  await render(<Gate />);
  expect(router.replace).toHaveBeenCalledWith("/");
});
