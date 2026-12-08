// サーバー一覧画面（#92）のテスト: 表示・切替・再生中の確認・失敗表示・名前の変更・削除の確認・
/* eslint-disable import/first -- jest.mock の後に import する（モック対象を先に差し替えるため） */
// 近くの未登録サーバー・追加導線。

import { Alert } from "react-native";
import { act, fireEvent, render, screen } from "@testing-library/react-native";
import { router } from "expo-router";

jest.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
// mDNS ネイティブがある端末として扱う（探索自体は何もしない）。
jest.mock("expo-crateforge-mdns", () => ({
  isAvailable: () => true,
  startDiscovery: jest.fn(),
  stopDiscovery: jest.fn(),
  addServiceFoundListener: () => ({ remove: () => {} }),
  addServiceLostListener: () => ({ remove: () => {} }),
}));

import { type ServerEntry, type Track, useConnection, useDownloads, usePlayer } from "@crateforge/core";
import ServersScreen from "@/app/servers";
import { useActionSheet } from "@/components/ActionSheet";
import { resetDiscovery } from "@/lib/mdnsDiscovery";
import { resetTestState } from "@/test-utils";

const A = "AAAAAAAAAAAAAAAA";
const B = "BBBBBBBBBBBBBBBB";

function entry(id: string, baseUrl: string, over: Partial<ServerEntry> = {}): ServerEntry {
  return { id, name: null, alias: null, baseUrl, hasToken: true, lastConnectedAt: 1, addedAt: 1, ...over };
}

function seed() {
  useConnection.setState({
    servers: {
      [A]: entry(A, "http://10.0.0.1:8787", { name: "母艦", lastConnectedAt: 200 }),
      [B]: entry(B, "http://10.0.0.2:8787", { name: "持ち出し", alias: "ノート", lastConnectedAt: 100 }),
    },
    activeServerId: A,
    status: "connected",
    baseUrl: "http://10.0.0.1:8787",
  });
}

let alertSpy: jest.SpyInstance;

// ストアの操作は setState で差し替える（getState() への spyOn は set のたびに新しい state へ
// コピーされて復元されないため）。各テストの前に元へ戻す。
const original = (() => {
  const s = useConnection.getState();
  return {
    switchServer: s.switchServer,
    removeServer: s.removeServer,
    renameServer: s.renameServer,
    forgetServerUrl: s.forgetServerUrl,
  };
})();
function stub<K extends keyof typeof original>(name: K, impl: jest.Mock): jest.Mock {
  useConnection.setState({ [name]: impl } as never);
  return impl;
}

beforeEach(() => {
  resetTestState();
  resetDiscovery();
  useActionSheet.setState({ current: null });
  (router.push as jest.Mock).mockClear();
  (router.replace as jest.Mock).mockClear();
  (router.canGoBack as jest.Mock).mockReturnValue(true);
  alertSpy = jest.spyOn(Alert, "alert").mockImplementation(() => {});
  useConnection.setState(original);
  seed();
});

afterEach(() => {
  alertSpy.mockRestore();
  jest.restoreAllMocks();
});

/** Alert の指定ボタンを押す。 */
function pressAlertButton(text: string) {
  const buttons = alertSpy.mock.calls.at(-1)?.[2] as { text: string; onPress?: () => void }[];
  buttons.find((b) => b.text === text)?.onPress?.();
}

it("表示名（別名 > サーバー名）と接続中の印を出す", async () => {
  await render(<ServersScreen />);
  expect(screen.getByLabelText("母艦")).toBeTruthy();
  expect(screen.getByLabelText("ノート")).toBeTruthy();
  expect(screen.getByText("接続中")).toBeTruthy();
  expect(screen.getByLabelText("母艦").props.accessibilityState).toMatchObject({ selected: true });
});

it("キューが無ければ確認なしで切り替える", async () => {
  const sw = stub("switchServer", jest.fn().mockResolvedValue({ ok: true }));
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("ノート"));
  });
  expect(alertSpy).not.toHaveBeenCalled();
  expect(sw).toHaveBeenCalledWith(B);
});

it("再生中（キューあり）は確認し、キャンセルなら切り替えない", async () => {
  usePlayer.setState({ queue: [{ trackId: 1 } as Track], isPlaying: true });
  const sw = stub("switchServer", jest.fn().mockResolvedValue({ ok: true }));
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("ノート"));
  });
  expect(alertSpy).toHaveBeenCalledWith(
    "サーバーを切り替えますか？",
    "再生中のキューは消えます",
    expect.any(Array),
    expect.any(Object),
  );
  await act(async () => pressAlertButton("キャンセル"));
  expect(sw).not.toHaveBeenCalled();

  await act(async () => {
    await fireEvent.press(screen.getByLabelText("ノート"));
  });
  await act(async () => pressAlertButton("切り替える"));
  expect(sw).toHaveBeenCalledWith(B);
});

it("切替に失敗したら短いエラーを行に出し、今のサーバーに留まる", async () => {
  stub("switchServer", jest.fn().mockResolvedValue({ ok: false, error: "デスクトップに接続できません", errorKind: "network" }));
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("ノート"));
  });
  expect(screen.getByText("届きません")).toBeTruthy();
  expect(screen.getByLabelText("ノート").props.accessibilityHint).toBe("デスクトップに接続できません");
  expect(useConnection.getState().activeServerId).toBe(A);
});

it("接続中の行を押しても何もしない", async () => {
  const sw = stub("switchServer", jest.fn().mockResolvedValue({ ok: true }));
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("母艦"));
  });
  expect(sw).not.toHaveBeenCalled();
});

it("切替中は「切替中…」を出す", async () => {
  useConnection.setState({ switchingTo: B });
  await render(<ServersScreen />);
  expect(screen.getByText("切替中…")).toBeTruthy();
});

it("削除は確認してから", async () => {
  const rm = stub("removeServer", jest.fn().mockResolvedValue(undefined));
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("ノート のメニュー"));
  });
  const actions = useActionSheet.getState().current?.actions ?? [];
  expect(actions.map((a) => a.label)).toEqual(["名前を変更", "削除"]);
  await act(async () => actions.find((a) => a.label === "削除")?.onPress?.());
  expect(alertSpy).toHaveBeenCalledWith("サーバーを削除しますか？", "ノート", expect.any(Array), expect.any(Object));
  expect(rm).not.toHaveBeenCalled();
  await act(async () => pressAlertButton("削除"));
  expect(rm).toHaveBeenCalledWith(B);
});

it("他に覚えているアドレスはメニューから忘れさせられる（最後につながったアドレスは出さない）", async () => {
  const forget = stub("forgetServerUrl", jest.fn().mockResolvedValue(undefined));
  useConnection.setState((st) => ({
    servers: {
      ...st.servers,
      [A]: { ...st.servers[A], urls: ["http://10.0.0.1:8787", "http://vpn.example:8787"] },
    },
  }));
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("母艦 のメニュー"));
  });
  const sheet = useActionSheet.getState().current;
  expect(sheet?.subtitle).toBe("http://10.0.0.1:8787");
  const actions = sheet?.actions ?? [];
  expect(actions.map((a) => a.label)).toEqual(["名前を変更", "vpn.example:8787 を忘れる", "削除"]);
  await act(async () => actions.find((a) => a.label === "vpn.example:8787 を忘れる")?.onPress?.());
  expect(forget).toHaveBeenCalledWith(A, "http://vpn.example:8787");
});

it("長押しでもメニューを開ける", async () => {
  await render(<ServersScreen />);
  await fireEvent(screen.getByLabelText("母艦"), "longPress");
  expect(useActionSheet.getState().current?.title).toBe("母艦");
});

it("名前を変更する（空にすると別名を外す）", async () => {
  const rn = stub("renameServer", jest.fn().mockResolvedValue(undefined));
  await render(<ServersScreen />);
  await fireEvent.press(screen.getByLabelText("母艦 のメニュー"));
  await act(async () => {
    useActionSheet.getState().current?.actions.find((a) => a.label === "名前を変更")?.onPress?.();
  });
  const input = screen.getByLabelText("サーバーの名前");
  expect(input.props.value).toBe("母艦");
  await act(async () => {
    await fireEvent.changeText(input, "リビング");
  });
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("保存"));
  });
  expect(rn).toHaveBeenCalledWith(A, "リビング");

  await fireEvent.press(screen.getByLabelText("ノート のメニュー"));
  await act(async () => {
    useActionSheet.getState().current?.actions.find((a) => a.label === "名前を変更")?.onPress?.();
  });
  await act(async () => {
    await fireEvent.changeText(screen.getByLabelText("サーバーの名前"), "  ");
  });
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("保存"));
  });
  expect(rn).toHaveBeenLastCalledWith(B, null);
});

it("近くの未登録サーバーだけを出し、押すと追加モードの接続画面へ", async () => {
  await render(<ServersScreen />);
  expect(screen.getByText("検索中…")).toBeTruthy();
  await act(async () => {
    useConnection.setState({
      discovered: [
        // 登録済み（TXT の serverId が一致）→ 出さない。
        { baseUrl: "http://10.0.0.5:8787", serverId: A, serverName: "母艦", name: "Crateforge" },
        // 未登録 → 出す。
        { baseUrl: "http://10.0.0.9:8787", serverId: "CCCCCCCCCCCCCCCC", serverName: "スタジオ", name: "Crateforge" },
      ],
    });
  });
  expect(screen.queryByLabelText("母艦 を追加")).toBeNull();
  await fireEvent.press(screen.getByLabelText("スタジオ を追加"));
  expect(router.push).toHaveBeenCalledWith({
    pathname: "/connect",
    params: { add: "1", url: "http://10.0.0.9:8787", pair: "1" },
  });
});

it("トークンの無い登録済みサーバーは「近くのサーバー」に登録済みとして出し、押すとペアリングし直す", async () => {
  useConnection.setState({
    servers: { ...useConnection.getState().servers, [B]: entry(B, "http://10.0.0.2:8787", { alias: "ノート", hasToken: false }) },
  });
  await render(<ServersScreen />);
  await act(async () => {
    useConnection.setState({
      discovered: [
        { baseUrl: "http://10.0.0.5:8787", serverId: A, serverName: "母艦", name: "Crateforge" },
        { baseUrl: "http://10.0.0.2:8787", serverId: B, serverName: "持ち出し", name: "Crateforge" },
      ],
    });
  });
  expect(screen.queryByLabelText("母艦 をペアリングし直す")).toBeNull();
  expect(screen.getByText("登録済み")).toBeTruthy();
  await fireEvent.press(screen.getByLabelText("持ち出し をペアリングし直す"));
  expect(router.push).toHaveBeenCalledWith({
    pathname: "/connect",
    params: { add: "1", url: "http://10.0.0.2:8787", pair: "1" },
  });
});

it("トークン不一致で切替に失敗したサーバーは、ペアリングし直してつながったら失敗表示と候補から外す", async () => {
  stub("switchServer", jest.fn().mockResolvedValue({ ok: false, error: "x", errorKind: "unauthorized" }));
  await render(<ServersScreen />);
  await act(async () => {
    useConnection.setState({
      discovered: [{ baseUrl: "http://10.0.0.2:8787", serverId: B, serverName: "持ち出し", name: "Crateforge" }],
    });
  });
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("ノート"));
  });
  expect(screen.getByLabelText("持ち出し をペアリングし直す")).toBeTruthy();
  expect(screen.getByText("トークン不一致")).toBeTruthy();
  // 接続画面でペアリングし直して戻ってきた（B がアクティブで接続済み）。
  await act(async () => {
    useConnection.setState({ activeServerId: B, status: "connected", baseUrl: "http://10.0.0.2:8787" });
  });
  expect(screen.queryByLabelText("持ち出し をペアリングし直す")).toBeNull();
  expect(screen.queryByText("トークン不一致")).toBeNull();
  expect(screen.getByText("接続中")).toBeTruthy();
});

it("削除の確認に、そのサーバーのダウンロードの容量を出す", async () => {
  const rm = stub("removeServer", jest.fn().mockResolvedValue(undefined));
  const realServerBytes = useDownloads.getState().serverBytes;
  const bytes = jest.fn(() => 3 * 1024 * 1024);
  useDownloads.setState({ serverBytes: bytes });
  await render(<ServersScreen />);
  await act(async () => {
    await fireEvent.press(screen.getByLabelText("ノート のメニュー"));
  });
  await act(async () => useActionSheet.getState().current?.actions.find((a) => a.label === "削除")?.onPress?.());
  expect(bytes).toHaveBeenCalledWith(B);
  const message = alertSpy.mock.calls.at(-1)?.[1] as string;
  expect(message).toMatch(/^ノート\nダウンロード（.+）も削除されます$/);
  await act(async () => pressAlertButton("削除"));
  expect(rm).toHaveBeenCalledWith(B);
  useDownloads.setState({ serverBytes: realServerBytes });
});

it("「追加」で今の接続を切らずに追加モードの接続画面へ", async () => {
  await render(<ServersScreen />);
  await fireEvent.press(screen.getByLabelText("サーバーを追加"));
  expect(router.push).toHaveBeenCalledWith({ pathname: "/connect", params: { add: "1" } });
  expect(useConnection.getState().activeServerId).toBe(A);
});
