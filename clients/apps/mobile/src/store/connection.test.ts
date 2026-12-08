import * as SecureStore from "expo-secure-store";

import { resetConnection, serverTokenKey, syntheticServerId, useConnection } from "@crateforge/core";

function jsonResponse(body: unknown, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

const fetchMock = jest.fn();
const getItem = SecureStore.getItemAsync as jest.Mock;
const setItem = SecureStore.setItemAsync as jest.Mock;
const delItem = SecureStore.deleteItemAsync as jest.Mock;

const healthBody = { name: "crateforge", version: "0.7.1", trackCount: 3 };

beforeEach(() => {
  fetchMock.mockReset();
  global.fetch = fetchMock as unknown as typeof fetch;
  getItem.mockReset().mockResolvedValue(null);
  setItem.mockReset().mockResolvedValue(undefined);
  delItem.mockReset().mockResolvedValue(undefined);
  resetConnection();
  useConnection.setState({
    baseUrl: null,
    token: null,
    status: "idle",
    error: null,
    client: null,
  });
});

describe("connect", () => {
  it("connects and persists on healthy probe", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(healthBody));
    const ok = await useConnection.getState().connect("host:8787", "tok");
    expect(ok).toBe(true);
    const st = useConnection.getState();
    expect(st.status).toBe("connected");
    expect(st.client).not.toBeNull();
    expect(st.client?.baseUrl).toBe("http://host:8787");
    // serverId を返さない旧サーバーは baseUrl 由来の合成 id で登録する。
    const id = syntheticServerId("http://host:8787");
    expect(st.activeServerId).toBe(id);
    expect(setItem).toHaveBeenCalledWith("crateforge.servers", expect.stringContaining('"baseUrl":"http://host:8787"'));
    expect(setItem).toHaveBeenCalledWith("crateforge.activeServerId", id);
    expect(setItem).toHaveBeenCalledWith(serverTokenKey(id), "tok");
  });

  it("fails and sets error on bad probe", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse({ error: "x" }, 500));
    const ok = await useConnection.getState().connect("host:8787", "tok");
    expect(ok).toBe(false);
    const st = useConnection.getState();
    expect(st.status).toBe("error");
    expect(st.client).toBeNull();
    expect(st.error).toBeTruthy();
  });

  it("rejects empty url without fetching", async () => {
    const ok = await useConnection.getState().connect("   ", "tok");
    expect(ok).toBe(false);
    expect(fetchMock).not.toHaveBeenCalled();
    expect(useConnection.getState().status).toBe("error");
  });

  it("deletes token key when token is null", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(healthBody));
    await useConnection.getState().connect("host:8787", null);
    expect(delItem).toHaveBeenCalledWith(serverTokenKey(syntheticServerId("http://host:8787")));
    expect(useConnection.getState().servers[syntheticServerId("http://host:8787")].hasToken).toBe(false);
  });
});

describe("hydrate", () => {
  it("stays idle when nothing stored", async () => {
    await useConnection.getState().hydrate();
    expect(useConnection.getState().status).toBe("idle");
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("reconnects from stored creds", async () => {
    // 旧形式の保存値から移行して再接続する。
    getItem.mockImplementation(async (k: string) =>
      k === "crateforge.baseUrl" ? "http://h:2" : k === "crateforge.token" ? "stored-tok" : null,
    );
    fetchMock.mockResolvedValueOnce(jsonResponse(healthBody));
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    expect(st.status).toBe("connected");
    expect(st.client?.token).toBe("stored-tok");
  });

  it("marks error when stored server is unreachable", async () => {
    getItem.mockImplementation(async (k: string) =>
      k === "crateforge.baseUrl" ? "http://h:2" : null,
    );
    fetchMock.mockRejectedValueOnce(new Error("network down"));
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    expect(st.status).toBe("error");
    expect(st.baseUrl).toBe("http://h:2"); // info retained for retry
  });
});

/** 登録済みサーバーとして接続中の状態を作る（複数サーバー対応後の disconnect は登録エントリを対象にする）。 */
const ID = "0123456789ABCDEF";
function seedRegistered(baseUrl: string, token: string) {
  useConnection.setState({
    baseUrl,
    token,
    status: "connected",
    client: {} as never,
    activeServerId: ID,
    servers: {
      [ID]: { id: ID, name: null, alias: null, baseUrl, hasToken: true, lastConnectedAt: 1, addedAt: 1 },
    },
  });
}

describe("disconnect", () => {
  it("clears creds and resets", async () => {
    seedRegistered("http://h:2", "t");
    await useConnection.getState().disconnect();
    expect(delItem).toHaveBeenCalledWith("crateforge.activeServerId");
    expect(delItem).toHaveBeenCalledWith(serverTokenKey(ID));
    const st = useConnection.getState();
    expect(st.status).toBe("idle");
    expect(st.baseUrl).toBeNull();
    expect(st.client).toBeNull();
  });
});

describe("disconnect options", () => {
  const seed = () => seedRegistered("http://host:8787", "tok");
  /** 保存した servers JSON（最後の書き込み）。 */
  const savedRegistry = () => {
    const calls = setItem.mock.calls.filter((c) => c[0] === "crateforge.servers");
    return JSON.parse(calls[calls.length - 1][1] as string);
  };

  it("既定は URL もトークンも消す（TV 互換）", async () => {
    seed();
    await useConnection.getState().disconnect();
    const st = useConnection.getState();
    expect(st.baseUrl).toBeNull();
    expect(st.token).toBeNull();
    expect(st.lastBaseUrl).toBeNull();
    expect(st.servers).toEqual({});
    expect(delItem).toHaveBeenCalledWith("crateforge.activeServerId");
    expect(delItem).toHaveBeenCalledWith(serverTokenKey(ID));
    // 接続先を残すための保存はしない（一覧からも消え、退避先も空）。
    expect(setItem).not.toHaveBeenCalledWith(serverTokenKey(ID), expect.anything());
    expect(setItem).not.toHaveBeenCalledWith("crateforge.pendingToken", expect.anything());
    expect(savedRegistry()).toMatchObject({ servers: [], lastServerId: null, pendingBaseUrl: null });
  });

  it("keepUrl のみ: URL だけ退避して永続化、トークンは消す", async () => {
    seed();
    await useConnection.getState().disconnect({ keepUrl: true });
    const st = useConnection.getState();
    expect(st.status).toBe("idle");
    expect(st.client).toBeNull();
    expect(st.baseUrl).toBeNull();
    expect(st.lastBaseUrl).toBe("http://host:8787");
    expect(st.lastToken).toBeNull();
    // 一覧に残し（トークン無し）、直近に外したサーバーとして永続化する。
    expect(st.servers[ID]).toMatchObject({ baseUrl: "http://host:8787", hasToken: false });
    expect(savedRegistry()).toMatchObject({ lastServerId: ID });
    expect(savedRegistry().servers[0]).toMatchObject({ baseUrl: "http://host:8787", hasToken: false });
    expect(setItem).not.toHaveBeenCalledWith(serverTokenKey(ID), expect.anything());
    expect(delItem).toHaveBeenCalledWith(serverTokenKey(ID));
    expect(delItem).toHaveBeenCalledWith("crateforge.activeServerId");
  });

  it("keepUrl + keepToken: 両方永続化", async () => {
    seed();
    await useConnection.getState().disconnect({ keepUrl: true, keepToken: true });
    expect(useConnection.getState().lastToken).toBe("tok");
    // トークンはサーバーごとのキーに残る（消さない）。
    expect(delItem).not.toHaveBeenCalledWith(serverTokenKey(ID));
    expect(savedRegistry()).toMatchObject({ lastServerId: ID });
    expect(savedRegistry().servers[0]).toMatchObject({ hasToken: true });
  });

  it("再起動（hydrate）で退避した接続先を復元し、自動再接続はしない", async () => {
    getItem.mockImplementation(async (k: string) =>
      k === "crateforge.servers"
        ? JSON.stringify({
            v: 1,
            servers: [
              { id: ID, name: null, alias: null, baseUrl: "http://host:8787", hasToken: true, lastConnectedAt: 1, addedAt: 1 },
            ],
            lastServerId: ID,
            legacyServerId: null,
            pendingBaseUrl: null,
          })
        : k === serverTokenKey(ID)
          ? "tok"
          : null,
    );
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    expect(st.status).toBe("idle");
    expect(st.baseUrl).toBeNull();
    expect(st.lastBaseUrl).toBe("http://host:8787");
    expect(st.lastToken).toBe("tok");
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("接続成功で退避情報を消す", async () => {
    useConnection.setState({ lastBaseUrl: "http://old", lastToken: "t" });
    fetchMock.mockResolvedValueOnce(jsonResponse(healthBody));
    await useConnection.getState().connect("host:8787", "tok");
    expect(useConnection.getState().lastBaseUrl).toBeNull();
    // 退避していた入力（pending）と「直近に外したサーバー」も消す。
    expect(delItem).toHaveBeenCalledWith("crateforge.pendingToken");
    expect(savedRegistry()).toMatchObject({ lastServerId: null, pendingBaseUrl: null });
  });

  it("旧形式の lastBaseUrl / lastToken（移行）も再起動で初期値に出し、自動再接続しない", async () => {
    getItem.mockImplementation(async (k: string) =>
      k === "crateforge.lastBaseUrl" ? "http://host:8787" : k === "crateforge.lastToken" ? "tok" : null,
    );
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    expect(st.status).toBe("idle");
    expect(st.baseUrl).toBeNull();
    expect(st.lastBaseUrl).toBe("http://host:8787");
    expect(st.lastToken).toBe("tok");
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
