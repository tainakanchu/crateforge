// TV 接続画面のサーバー追加モード（#92）: ペアリング承認後は connect ではなく addServer で
// 今の接続を保ったまま登録・切替する。失敗しても今の接続は変えずにエラーを出す。

/* eslint-disable @typescript-eslint/no-require-imports */
import React from "react";
import { act, render, waitFor } from "@testing-library/react-native";
import { router } from "expo-router";

jest.mock("react-native-safe-area-context", () => {
  const React = require("react");
  const { View } = require("react-native");
  return {
    SafeAreaView: ({ children, ...props }: Record<string, unknown>) => React.createElement(View, props, children),
    useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
  };
});

import { resetConnection, resetPlayer, useConnection } from "@crateforge/core";
import ConnectScreen from "../app/connect";

const { useLocalSearchParams } = require("expo-router") as { useLocalSearchParams: jest.Mock };

const originalConnect = useConnection.getState().connect;
const originalAdd = useConnection.getState().addServer;

function mockPairingApproved() {
  const responses = [
    { session: "sess-ok", code: "111222" },
    { status: "approved", token: "tok-abc" },
  ];
  let i = 0;
  return jest.spyOn(global, "fetch").mockImplementation(() => {
    const body = responses[Math.min(i++, responses.length - 1)];
    return Promise.resolve({
      ok: true,
      status: 200,
      json: () => Promise.resolve(body),
      text: () => Promise.resolve(JSON.stringify(body)),
    } as Response);
  });
}

async function approve() {
  await act(async () => {
    jest.advanceTimersByTime(2500);
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

beforeEach(() => {
  resetConnection();
  resetPlayer();
  jest.restoreAllMocks();
  (router.back as jest.Mock).mockClear();
  (router.canGoBack as jest.Mock).mockReturnValue(true);
  useConnection.setState({
    connect: originalConnect,
    addServer: originalAdd,
    servers: {
      HOME: { id: "HOME", name: "母艦", alias: null, baseUrl: "http://10.0.0.1:8787", hasToken: true, lastConnectedAt: 1, addedAt: 1 },
    },
    activeServerId: "HOME",
    status: "connected",
  });
  // 近くのサーバーから来た（アドレス入り・そのままペアリング開始）。
  useLocalSearchParams.mockReturnValue({ add: "1", address: "10.0.0.9:8787", pair: "1" });
});

afterEach(() => {
  useLocalSearchParams.mockReturnValue({});
  jest.useRealTimers();
});

test("承認されたら addServer で追加し、前の画面へ戻る（connect は使わない）", async () => {
  jest.useFakeTimers();
  const connect = jest.fn(async () => true);
  const addServer = jest.fn(async () => ({ ok: true as const }));
  useConnection.setState({ connect, addServer });
  mockPairingApproved();
  const screen = await render(<ConnectScreen />);
  expect(screen.getByText("サーバーを追加")).toBeTruthy();
  await waitFor(() => expect(screen.getByText("111222")).toBeTruthy());
  await approve();
  await waitFor(() => expect(addServer).toHaveBeenCalledWith("10.0.0.9:8787", "tok-abc"));
  expect(connect).not.toHaveBeenCalled();
  await waitFor(() => expect(router.back).toHaveBeenCalled());
});

test("addServer が失敗したら今の接続のままエラーを出す", async () => {
  jest.useFakeTimers();
  const addServer = jest.fn(async () => ({
    ok: false as const,
    error: "デスクトップに接続できません",
    errorKind: "network" as const,
  }));
  useConnection.setState({ addServer });
  mockPairingApproved();
  const screen = await render(<ConnectScreen />);
  await waitFor(() => expect(screen.getByText("111222")).toBeTruthy());
  await approve();
  await waitFor(() => expect(screen.getByText("デスクトップに接続できません")).toBeTruthy());
  expect(useConnection.getState().activeServerId).toBe("HOME");
  expect(router.back).not.toHaveBeenCalled();
});
