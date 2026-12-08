// 他のサーバーのダウンロードの容量表示と削除（#92）: ダウンロード管理・設定。
/* eslint-disable import/first -- jest.mock の後に import する（モック対象を先に差し替えるため） */

import { Alert } from "react-native";
import { act, fireEvent, render, screen } from "@testing-library/react-native";

jest.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));

import { useConnection, useDownloads } from "@crateforge/core";
import DownloadsScreen from "@/app/downloads";
import SettingsScreen from "@/app/(tabs)/settings";
import { useActionSheet } from "@/components/ActionSheet";
import { createQueryWrapper, resetTestState } from "@/test-utils";

const A = "AAAAAAAAAAAAAAAA";
const MB = 1024 * 1024;

let alertSpy: jest.SpyInstance;
const realClearOthers = useDownloads.getState().clearOtherServers;
const realServerBytes = useDownloads.getState().serverBytes;

beforeEach(() => {
  resetTestState();
  useActionSheet.setState({ current: null });
  alertSpy = jest.spyOn(Alert, "alert").mockImplementation(() => {});
});

afterEach(() => {
  alertSpy.mockRestore();
  useDownloads.setState({ clearOtherServers: realClearOthers, serverBytes: realServerBytes });
});

function pressAlertButton(text: string) {
  const buttons = alertSpy.mock.calls.at(-1)?.[2] as { text: string; onPress?: () => void }[];
  buttons.find((b) => b.text === text)?.onPress?.();
}

describe("ダウンロード管理", () => {
  it("他のサーバーの件数・容量を出し、確認してから他のサーバーの分だけを消す", async () => {
    const clearOthers = jest.fn(async () => undefined);
    const clearAll = jest.fn(async () => undefined);
    useDownloads.setState({
      otherServers: { count: 3, bytes: 5 * MB, playlists: 0 },
      clearOtherServers: clearOthers,
      clearAll,
    });
    await render(<DownloadsScreen />);
    expect(screen.getByText(/他のサーバー 3曲 ・ 5(\.0)? MB/)).toBeTruthy();
    await act(async () => {
      await fireEvent.press(screen.getByLabelText("他のサーバーのダウンロードを削除"));
    });
    expect(alertSpy).toHaveBeenCalledWith(
      "他のサーバーのダウンロードを削除しますか？",
      expect.stringMatching(/^3曲 ・ /),
      expect.any(Array),
      expect.any(Object),
    );
    expect(clearOthers).not.toHaveBeenCalled();
    await act(async () => pressAlertButton("削除"));
    expect(clearOthers).toHaveBeenCalled();
    expect(clearAll).not.toHaveBeenCalled();
  });

  it("曲が無くても他のサーバーの保存済みプレイリストがあれば削除できる", async () => {
    useDownloads.setState({ otherServers: { count: 0, bytes: 0, playlists: 1 } });
    await render(<DownloadsScreen />);
    expect(screen.getByLabelText("他のサーバーのダウンロードを削除")).toBeTruthy();
  });

  it("他のサーバーの分が無ければ出さない", async () => {
    await render(<DownloadsScreen />);
    expect(screen.queryByLabelText("他のサーバーのダウンロードを削除")).toBeNull();
  });
});

describe("設定", () => {
  function seedActive() {
    useConnection.setState({
      servers: {
        [A]: { id: A, name: "母艦", alias: null, baseUrl: "http://10.0.0.1:8787", hasToken: true, lastConnectedAt: 1, addedAt: 1 },
      },
      activeServerId: A,
      baseUrl: "http://10.0.0.1:8787",
      status: "idle",
    });
  }

  it("ダウンロード管理の行に他のサーバーの容量を出す", async () => {
    seedActive();
    useDownloads.setState({ otherServers: { count: 2, bytes: 7 * MB, playlists: 0 } });
    await render(<SettingsScreen />, { wrapper: createQueryWrapper() });
    expect(screen.getByText(/（他のサーバー 7(\.0)? MB）/)).toBeTruthy();
  });

  it("「切断して一覧から削除」に一緒に消えるダウンロードの容量を添える", async () => {
    seedActive();
    const bytes = jest.fn(() => 4 * MB);
    useDownloads.setState({ serverBytes: bytes });
    await render(<SettingsScreen />, { wrapper: createQueryWrapper() });
    await act(async () => {
      await fireEvent.press(screen.getByLabelText("切断"));
    });
    expect(bytes).toHaveBeenCalledWith(A);
    const labels = useActionSheet.getState().current?.actions.map((a) => a.label) ?? [];
    expect(labels).toContainEqual(expect.stringMatching(/^切断して一覧から削除（ダウンロード 4(\.0)? MB も削除）$/));
  });
});
