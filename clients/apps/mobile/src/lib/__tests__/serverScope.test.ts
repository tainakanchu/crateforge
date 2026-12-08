// サーバー切替でキャッシュを混ぜない配線（#92）のテスト。
// - 別サーバーへの切替で React Query のキャッシュ（メモリ + 永続化）が消える。
// - 永続化キャッシュは持ち主（serverId）が今のアクティブと一致するときだけ復元する。
// - 合成 id → 本物の serverId の付け替えに編集キューが追従する。

import * as SecureStore from "expo-secure-store";
import type { PersistedClient, Persister } from "@tanstack/react-query-persist-client";

import { SERVERS_STORE_KEYS, resetConnection, useConnection } from "@crateforge/core";

import { queryClient } from "@/lib/queryClient";
import {
  createServerScopedPersister,
  installServerScope,
  queryPersister,
  resetServerScope,
} from "@/lib/serverScope";
import { usePendingEdits } from "@/store/pendingEdits";
import { resetTestState } from "@/test-utils";

const getItem = SecureStore.getItemAsync as jest.Mock;

/** origin → health の serverId。 */
let net: Record<string, string>;
const fetchMock = jest.fn(async (url: string) => {
  const u = new URL(url);
  const id = net[u.origin];
  if (id === undefined) throw new TypeError("Network request failed");
  // 空文字は serverId を返さない旧サーバー。
  const body = { name: id || "old", version: "1", trackCount: 1, ...(id ? { serverId: id } : {}) };
  return { ok: true, status: 200, json: async () => body, text: async () => JSON.stringify(body) } as unknown as Response;
});

type MemoryPersister = Persister & { saved: PersistedClient | undefined; removeClient: jest.Mock };

function memoryPersister(): MemoryPersister {
  const p: MemoryPersister = {
    saved: undefined,
    persistClient: jest.fn(async (c: PersistedClient) => {
      p.saved = c;
    }),
    restoreClient: jest.fn(async (): Promise<PersistedClient | undefined> => p.saved),
    removeClient: jest.fn(async () => {
      p.saved = undefined;
    }),
  };
  return p;
}

const sample = (): PersistedClient => ({
  timestamp: Date.now(),
  buster: "v1",
  clientState: { mutations: [], queries: [] },
});

let uninstall: (() => void) | null = null;

beforeEach(() => {
  resetTestState();
  resetConnection();
  resetServerScope();
  queryClient.clear();
  getItem.mockReset();
  getItem.mockImplementation(async () => null);
  net = {};
  global.fetch = fetchMock as unknown as typeof fetch;
  usePendingEdits.setState({ ops: [], conflicts: [], flushing: false, hydrated: true });
  uninstall = installServerScope();
});

afterEach(() => {
  uninstall?.();
  uninstall = null;
});

describe("切替でキャッシュを消す", () => {
  it("別サーバーへ切り替えると React Query のキャッシュと永続化ファイルが消える", async () => {
    const removeSpy = jest.spyOn(queryPersister, "removeClient");
    net["http://10.0.0.1:8787"] = "AAAAAAAAAAAAAAAA";
    net["http://10.0.0.2:8787"] = "BBBBBBBBBBBBBBBB";
    await useConnection.getState().connect("http://10.0.0.1:8787", null);
    queryClient.setQueryData(["albums"], ["home album"]);

    await useConnection.getState().connect("http://10.0.0.2:8787", null);
    expect(useConnection.getState().activeServerId).toBe("BBBBBBBBBBBBBBBB");
    expect(queryClient.getQueryData(["albums"])).toBeUndefined();
    expect(removeSpy).toHaveBeenCalled();
  });

  it("同じサーバーへの再接続ではキャッシュを消さない", async () => {
    net["http://10.0.0.1:8787"] = "AAAAAAAAAAAAAAAA";
    await useConnection.getState().connect("http://10.0.0.1:8787", null);
    queryClient.setQueryData(["albums"], ["home album"]);
    await useConnection.getState().connect("http://10.0.0.1:8787", null);
    expect(queryClient.getQueryData(["albums"])).toEqual(["home album"]);
  });
});

describe("持ち主付きの永続化", () => {
  it("保存時のアクティブを記録し、同じサーバーなら復元する", async () => {
    const inner = memoryPersister();
    const p = createServerScopedPersister(inner);
    useConnection.setState({ activeServerId: "A" });
    await p.persistClient(sample());
    expect((inner.saved as PersistedClient & { serverId?: string }).serverId).toBe("A");
    await expect(p.restoreClient()).resolves.toBeDefined();
  });

  it("別サーバーのキャッシュは復元せず消す", async () => {
    const inner = memoryPersister();
    const p = createServerScopedPersister(inner);
    useConnection.setState({ activeServerId: "A" });
    await p.persistClient(sample());
    useConnection.setState({ activeServerId: "B" });
    await expect(p.restoreClient()).resolves.toBeUndefined();
    expect(inner.removeClient).toHaveBeenCalled();
  });

  it("起動直後（接続ストア未 hydrate）は保存済みのアクティブ id と突き合わせる", async () => {
    const inner = memoryPersister();
    const p = createServerScopedPersister(inner);
    inner.saved = { ...sample(), serverId: "A" } as PersistedClient;
    getItem.mockImplementation(async (k: string) => (k === SERVERS_STORE_KEYS.activeServerId ? "B" : null));
    await expect(p.restoreClient()).resolves.toBeUndefined();

    inner.saved = { ...sample(), serverId: "B" } as PersistedClient;
    await expect(p.restoreClient()).resolves.toBeDefined();
  });

  it("持ち主の無い旧キャッシュ・切断中（アクティブ無し）は復元しない", async () => {
    const inner = memoryPersister();
    const p = createServerScopedPersister(inner);
    inner.saved = sample();
    useConnection.setState({ activeServerId: "A" });
    await expect(p.restoreClient()).resolves.toBeUndefined();

    inner.saved = { ...sample(), serverId: "A" } as PersistedClient;
    useConnection.setState({ activeServerId: null });
    await expect(p.restoreClient()).resolves.toBeUndefined();
  });

  it("接続確認中（アクティブが一時的に null）の保存も直前のサーバー（データの持ち主）を持ち主にする", async () => {
    net["http://10.0.0.1:8787"] = "AAAAAAAAAAAAAAAA";
    await useConnection.getState().connect("http://10.0.0.1:8787", null);
    const inner = memoryPersister();
    const p = createServerScopedPersister(inner);
    useConnection.setState({ activeServerId: null });
    await p.persistClient(sample());
    expect((inner.saved as PersistedClient & { serverId?: string }).serverId).toBe("AAAAAAAAAAAAAAAA");
  });
});

describe("合成 id の付け替え", () => {
  it("旧サーバーが serverId を返すようになったら（onServerIdRemap）編集キューも付け替える", async () => {
    net["http://10.0.0.1:8787"] = "";
    await useConnection.getState().connect("http://10.0.0.1:8787", null);
    const synth = useConnection.getState().activeServerId;
    expect(synth).toMatch(/^url-/);
    usePendingEdits.getState().enqueue({ kind: "tag-add", trackId: 1, tag: "a" });
    expect(usePendingEdits.getState().ops[0].serverId).toBe(synth);

    net["http://10.0.0.1:8787"] = "AAAAAAAAAAAAAAAA";
    await useConnection.getState().recheck();
    expect(useConnection.getState().activeServerId).toBe("AAAAAAAAAAAAAAAA");
    expect(usePendingEdits.getState().ops[0].serverId).toBe("AAAAAAAAAAAAAAAA");
  });

  it("別サーバーへの切替では付け替えない", async () => {
    net["http://10.0.0.1:8787"] = "";
    net["http://10.0.0.2:8787"] = "BBBBBBBBBBBBBBBB";
    await useConnection.getState().connect("http://10.0.0.1:8787", null);
    const synth = useConnection.getState().activeServerId;
    usePendingEdits.getState().enqueue({ kind: "tag-add", trackId: 1, tag: "a" });
    await useConnection.getState().connect("http://10.0.0.2:8787", null);
    expect(usePendingEdits.getState().ops[0].serverId).toBe(synth);
  });
});

describe("編集の持ち主", () => {
  it("切断中に積んだ編集は直前のサーバー（データの持ち主）のものになる", async () => {
    net["http://10.0.0.1:8787"] = "AAAAAAAAAAAAAAAA";
    await useConnection.getState().connect("http://10.0.0.1:8787", null);
    await useConnection.getState().disconnect({ keepUrl: true, keepToken: true });
    expect(useConnection.getState().activeServerId).toBeNull();
    expect(usePendingEdits.getState().enqueue({ kind: "tag-add", trackId: 1, tag: "a" }).serverId).toBe(
      "AAAAAAAAAAAAAAAA",
    );
  });
});
