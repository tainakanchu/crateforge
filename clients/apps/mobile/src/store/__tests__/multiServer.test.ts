// 複数サーバー対応（#92）の接続ストア:
// 旧形式からの移行・切替（ペアリング不要）・自動選択/フェイルオーバー・トークンの分離・
// 同じ serverId の IP 変化・mDNS 突き合わせ・アクティブ切替の通知。

import * as SecureStore from "expo-secure-store";

import {
  ApiError,
  getDataOwnerId,
  getLegacyCutoff,
  matchDiscovered,
  onActiveServerChange,
  onServerIdRemap,
  onServerRemoved,
  pairingCandidates,
  registeredIdFor,
  serverNeedsPairing,
  useDownloads,
  resetConnection,
  serverTokenKey,
  SERVERS_STORE_KEYS,
  syntheticServerId,
  toDiscoveredCandidate,
  useConnection,
  usePlayer,
  type DiscoveredCandidate,
  type ServerEntry,
  type Track,
} from "@crateforge/core";
import { resetTestState } from "@/test-utils";
import { makeTrack } from "@/playback/__fixtures__/fakeNativeBridge";

const getItem = SecureStore.getItemAsync as jest.Mock;
const setItem = SecureStore.setItemAsync as jest.Mock;
const delItem = SecureStore.deleteItemAsync as jest.Mock;

// --- SecureStore の疑似実装（キー → 値） ---
let kv: Map<string, string>;
function installFakeSecureStore(initial: Record<string, string> = {}) {
  kv = new Map(Object.entries(initial));
  getItem.mockImplementation(async (k: string) => kv.get(k) ?? null);
  setItem.mockImplementation(async (k: string, v: string) => {
    kv.set(k, v);
  });
  delItem.mockImplementation(async (k: string) => {
    kv.delete(k);
  });
}

// --- LAN 上のサーバーの疑似実装（origin → サーバー） ---
interface FakeServer {
  serverId?: string;
  name?: string;
  /** 受け付けるトークン（undefined ならトークン不要）。 */
  token?: string;
  /** 401 に X-Crateforge-Server-Id を付ける（新しいデスクトップ）。 */
  idOn401?: boolean;
  /** 常にこのステータスで答える（500 等）。 */
  status?: number;
}
let net: Record<string, FakeServer>;
/** origin → 応答を止めておく Promise（gate() で作り、release で解く）。 */
let gates: Record<string, Promise<void>>;
const fetchMock = jest.fn(async (url: string, init?: RequestInit) => {
  const u = new URL(url);
  const g = gates[u.origin];
  if (g) {
    // 止めている間も中断（タイムアウト）には従う（本物の fetch と同じ）。
    const signal = init?.signal ?? null;
    await Promise.race([
      g,
      new Promise<never>((_, reject) => {
        if (!signal) return;
        const abort = () => reject(new DOMException("Aborted", "AbortError"));
        if (signal.aborted) abort();
        else signal.addEventListener("abort", abort);
      }),
    ]);
  }
  const srv = net[u.origin];
  if (!srv) throw new TypeError("Network request failed");
  const sent = (init?.headers as Record<string, string> | undefined)?.["X-API-Token"] ?? null;
  const status = srv.status ?? (srv.token !== undefined && sent !== srv.token ? 401 : 200);
  const body =
    status !== 200
      ? { error: status === 401 ? "unauthorized" : "error" }
      : { name: srv.name ?? "crateforge", version: "1", trackCount: 1, ...(srv.serverId ? { serverId: srv.serverId } : {}) };
  const headers = new Map<string, string>();
  if (status === 401 && srv.idOn401 && srv.serverId) headers.set("x-crateforge-server-id", srv.serverId);
  return {
    ok: status === 200,
    status,
    headers: { get: (n: string) => headers.get(n.toLowerCase()) ?? null },
    json: async () => body,
    text: async () => JSON.stringify(body),
  } as unknown as Response;
});

const HOME = "AAAAAAAAAAAAAAAA";
const PORTABLE = "BBBBBBBBBBBBBBBB";

function registry(): { servers: ServerEntry[]; lastServerId: string | null; legacyServerId: string | null } {
  return JSON.parse(kv.get(SERVERS_STORE_KEYS.servers) ?? "null");
}

function entry(id: string, baseUrl: string, over: Partial<ServerEntry> = {}): ServerEntry {
  return { id, name: null, alias: null, baseUrl, hasToken: true, lastConnectedAt: 1, addedAt: 1, ...over };
}

/** 新形式で 2 台登録済みの SecureStore を用意する。 */
function seedTwoServers(opts: { active?: string | null; homeLast?: number; portableLast?: number } = {}) {
  const servers = [
    entry(HOME, "http://10.0.0.1:8787", { lastConnectedAt: opts.homeLast ?? 100 }),
    entry(PORTABLE, "http://10.0.0.2:8787", { lastConnectedAt: opts.portableLast ?? 50 }),
  ];
  const store: Record<string, string> = {
    [SERVERS_STORE_KEYS.servers]: JSON.stringify({ v: 1, servers, lastServerId: null, legacyServerId: null, pendingBaseUrl: null }),
    [serverTokenKey(HOME)]: "home-tok",
    [serverTokenKey(PORTABLE)]: "portable-tok",
  };
  const active = opts.active === undefined ? HOME : opts.active;
  if (active) store[SERVERS_STORE_KEYS.activeServerId] = active;
  installFakeSecureStore(store);
}

/** その origin への応答を止める。戻り値で解く（解いた時点の net で応答する）。 */
function gate(origin: string): () => void {
  let open: () => void = () => undefined;
  gates[origin] = new Promise<void>((r) => (open = r));
  return () => {
    delete gates[origin];
    open();
  };
}

/** 条件が満たされるまで待つ（タイマー・マイクロタスクを回す）。 */
async function until(cond: () => boolean, label = "condition"): Promise<void> {
  for (let i = 0; i < 200; i++) {
    if (cond()) return;
    await new Promise((r) => setTimeout(r, 5));
  }
  throw new Error(`timed out waiting for ${label}`);
}

const HOME_URL = "http://10.0.0.1:8787";
const PORTABLE_URL = "http://10.0.0.2:8787";

beforeEach(() => {
  jest.clearAllMocks();
  resetTestState();
  resetConnection();
  net = {};
  gates = {};
  fetchMock.mockClear();
  global.fetch = fetchMock as unknown as typeof fetch;
  installFakeSecureStore();
});

describe("旧形式からの移行", () => {
  it("接続中のみ: 合成 id で登録してアクティブにし、疎通後に本当の serverId へ付け替える", async () => {
    installFakeSecureStore({ "crateforge.baseUrl": "http://10.0.0.1:8787", "crateforge.token": "tok" });
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "tok", name: "母艦" };
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    expect(st.status).toBe("connected");
    expect(st.activeServerId).toBe(HOME);
    expect(st.serverId).toBe(HOME);
    expect(Object.keys(st.servers)).toEqual([HOME]);
    expect(st.servers[HOME]).toMatchObject({ baseUrl: "http://10.0.0.1:8787", name: "母艦", hasToken: true });
    // 旧キーは消え、トークンはサーバーごとのキーへ（合成 id のキーは掃除済み）。
    expect(kv.has("crateforge.baseUrl")).toBe(false);
    expect(kv.has("crateforge.token")).toBe(false);
    expect(kv.get(serverTokenKey(HOME))).toBe("tok");
    expect(kv.has(serverTokenKey(syntheticServerId("http://10.0.0.1:8787")))).toBe(false);
    expect(kv.get(SERVERS_STORE_KEYS.activeServerId)).toBe(HOME);
    // 旧ダウンロードの採用先は移行元のサーバー。
    expect(registry().legacyServerId).toBe(HOME);
  });

  it("接続中のみ（オフライン起動）: 合成 id のまま登録・アクティブで、オフライン扱い", async () => {
    installFakeSecureStore({ "crateforge.baseUrl": "http://10.0.0.1:8787", "crateforge.token": "tok" });
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    const synth = syntheticServerId("http://10.0.0.1:8787");
    expect(st.activeServerId).toBe(synth);
    expect(st.status).toBe("error");
    expect(st.errorKind).toBe("network");
    expect(st.baseUrl).toBe("http://10.0.0.1:8787");
    expect(st.token).toBe("tok");
    expect(kv.get(serverTokenKey(synth))).toBe("tok");
  });

  it("lastBaseUrl のみ: 登録だけしてアクティブにせず、自動再接続しない（接続画面の初期値は従来どおり）", async () => {
    installFakeSecureStore({ "crateforge.lastBaseUrl": "http://10.0.0.2:8787", "crateforge.lastToken": "t2" });
    net["http://10.0.0.2:8787"] = { serverId: PORTABLE, token: "t2" };
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    const synth = syntheticServerId("http://10.0.0.2:8787");
    expect(st.status).toBe("idle");
    expect(st.activeServerId).toBeNull();
    expect(st.baseUrl).toBeNull();
    expect(st.servers[synth]).toMatchObject({ baseUrl: "http://10.0.0.2:8787", hasToken: true, lastConnectedAt: null });
    expect(st.lastBaseUrl).toBe("http://10.0.0.2:8787");
    expect(st.lastToken).toBe("t2");
    expect(fetchMock).not.toHaveBeenCalled();
    expect(kv.has("crateforge.lastBaseUrl")).toBe(false);
    expect(kv.has("crateforge.lastToken")).toBe(false);
  });

  it("両方: 接続中はアクティブ、lastBaseUrl は登録のみ（両方のトークンを別キーに保持）", async () => {
    installFakeSecureStore({
      "crateforge.baseUrl": "http://10.0.0.1:8787",
      "crateforge.token": "t1",
      "crateforge.lastBaseUrl": "http://10.0.0.2:8787",
      "crateforge.lastToken": "t2",
    });
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "t1" };
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    const synth2 = syntheticServerId("http://10.0.0.2:8787");
    expect(st.activeServerId).toBe(HOME);
    expect(Object.keys(st.servers).sort()).toEqual([HOME, synth2].sort());
    expect(kv.get(serverTokenKey(HOME))).toBe("t1");
    expect(kv.get(serverTokenKey(synth2))).toBe("t2");
    for (const k of ["crateforge.baseUrl", "crateforge.token", "crateforge.lastBaseUrl", "crateforge.lastToken"]) {
      expect(kv.has(k)).toBe(false);
    }
  });

  it("途中で失敗しても再実行で壊れない（servers JSON の書き込み失敗 → 次回やり直し）", async () => {
    jest.spyOn(console, "warn").mockImplementation(() => undefined);
    installFakeSecureStore({ "crateforge.baseUrl": "http://10.0.0.1:8787", "crateforge.token": "tok" });
    const realSet = setItem.getMockImplementation()!;
    setItem.mockImplementation(async (k: string, v: string) => {
      if (k === SERVERS_STORE_KEYS.servers) throw new Error("disk full");
      return realSet(k, v);
    });
    await useConnection.getState().hydrate();
    expect(useConnection.getState().hydrated).toBe(true);
    // 旧キーは残っている（確定前なので消さない）。
    expect(kv.get("crateforge.baseUrl")).toBe("http://10.0.0.1:8787");
    expect(kv.get("crateforge.token")).toBe("tok");

    // 再起動相当でやり直すと移行が完了する。
    setItem.mockImplementation(realSet);
    resetConnection();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "tok" };
    await useConnection.getState().hydrate();
    expect(useConnection.getState().status).toBe("connected");
    expect(useConnection.getState().activeServerId).toBe(HOME);
    expect(kv.has("crateforge.baseUrl")).toBe(false);
    expect(kv.get(serverTokenKey(HOME))).toBe("tok");
  });

  it("servers JSON 確定後・旧キー削除前に落ちていたら、次回は旧キーを消すだけ（二重登録しない）", async () => {
    seedTwoServers();
    kv.set("crateforge.baseUrl", "http://10.9.9.9:1");
    kv.set("crateforge.token", "stale");
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    expect(Object.keys(useConnection.getState().servers).sort()).toEqual([HOME, PORTABLE].sort());
    expect(kv.has("crateforge.baseUrl")).toBe(false);
    expect(kv.has("crateforge.token")).toBe(false);
  });
});

describe("connect / トークンの分離", () => {
  it("新しいサーバーを追加してアクティブにし、他サーバーのトークンは変えない", async () => {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    setItem.mockClear();
    delItem.mockClear();

    net["http://10.0.0.3:8787"] = { serverId: "CCCCCCCCCCCCCCCC", token: "new-tok" };
    await expect(useConnection.getState().connect("10.0.0.3:8787", "new-tok")).resolves.toBe(true);
    const st = useConnection.getState();
    expect(st.activeServerId).toBe("CCCCCCCCCCCCCCCC");
    expect(Object.keys(st.servers)).toHaveLength(3);
    expect(kv.get(serverTokenKey(HOME))).toBe("home-tok");
    expect(kv.get(serverTokenKey(PORTABLE))).toBe("portable-tok");
    expect(kv.get(serverTokenKey("CCCCCCCCCCCCCCCC"))).toBe("new-tok");
    // トークンのキーへの書き込みは新サーバーの分だけ。
    const tokenWrites = [...setItem.mock.calls, ...delItem.mock.calls]
      .map((c) => c[0] as string)
      .filter((k) => k.endsWith(".token"));
    expect(tokenWrites).toEqual([serverTokenKey("CCCCCCCCCCCCCCCC")]);
  });

  it("servers JSON にトークンが入らない", async () => {
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "secret-home-token" };
    await useConnection.getState().connect("10.0.0.1:8787", "secret-home-token");
    const raw = kv.get(SERVERS_STORE_KEYS.servers)!;
    expect(raw).toBeTruthy();
    expect(raw).not.toContain("secret-home-token");
    for (const [k, v] of setItem.mock.calls as [string, string][]) {
      if (k !== serverTokenKey(HOME)) expect(v).not.toContain("secret-home-token");
    }
  });

  it("同じ serverId で IP が変わったら同じエントリを更新する（トークンも更新、別名は維持）", async () => {
    seedTwoServers();
    const servers = registry().servers.map((e) => (e.id === HOME ? { ...e, alias: "自宅" } : e));
    kv.set(SERVERS_STORE_KEYS.servers, JSON.stringify({ v: 1, servers, lastServerId: null, legacyServerId: null, pendingBaseUrl: null }));
    await useConnection.getState().hydrate(); // 10.0.0.1 は不達
    net["http://10.0.0.9:8787"] = { serverId: HOME, token: "rotated" };
    await expect(useConnection.getState().connect("10.0.0.9:8787", "rotated")).resolves.toBe(true);
    const st = useConnection.getState();
    expect(Object.keys(st.servers).sort()).toEqual([HOME, PORTABLE].sort());
    expect(st.servers[HOME]).toMatchObject({ baseUrl: "http://10.0.0.9:8787", alias: "自宅" });
    expect(kv.get(serverTokenKey(HOME))).toBe("rotated");
    expect(kv.get(serverTokenKey(PORTABLE))).toBe("portable-tok");
  });

  it("removeServer はそのサーバーのエントリとトークンだけを消し、アクティブなら切断状態になる", async () => {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    net["http://10.0.0.2:8787"] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();

    await useConnection.getState().removeServer(PORTABLE);
    expect(kv.has(serverTokenKey(PORTABLE))).toBe(false);
    expect(kv.get(serverTokenKey(HOME))).toBe("home-tok");
    expect(useConnection.getState().status).toBe("connected");

    await useConnection.getState().removeServer(HOME);
    const st = useConnection.getState();
    expect(st.activeServerId).toBeNull();
    expect(st.status).toBe("idle");
    expect(st.client).toBeNull();
    expect(st.servers).toEqual({});
    expect(kv.has(SERVERS_STORE_KEYS.activeServerId)).toBe(false);
  });

  it("renameServer は別名を永続化し、空文字で解除する", async () => {
    seedTwoServers({ active: null });
    await useConnection.getState().hydrate();
    await useConnection.getState().renameServer(PORTABLE, "  持ち出し  ");
    expect(useConnection.getState().servers[PORTABLE].alias).toBe("持ち出し");
    expect(registry().servers.find((e) => e.id === PORTABLE)?.alias).toBe("持ち出し");
    await useConnection.getState().renameServer(PORTABLE, "");
    expect(useConnection.getState().servers[PORTABLE].alias).toBeNull();
  });
});

describe("switchServer", () => {
  it("保存トークンで疎通 → 切替（ペアリング不要）。どちらのトークンも保持される", async () => {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    net["http://10.0.0.2:8787"] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    await expect(useConnection.getState().switchServer(PORTABLE)).resolves.toEqual({ ok: true });
    let st = useConnection.getState();
    expect(st.activeServerId).toBe(PORTABLE);
    expect(st.token).toBe("portable-tok");
    expect(st.client?.baseUrl).toBe("http://10.0.0.2:8787");
    expect(kv.get(SERVERS_STORE_KEYS.activeServerId)).toBe(PORTABLE);

    await expect(useConnection.getState().switchServer(HOME)).resolves.toEqual({ ok: true });
    st = useConnection.getState();
    expect(st.activeServerId).toBe(HOME);
    expect(st.token).toBe("home-tok");
    expect(kv.get(serverTokenKey(HOME))).toBe("home-tok");
    expect(kv.get(serverTokenKey(PORTABLE))).toBe("portable-tok");
  });

  it("切替先に届かなければ元のサーバーに留まりエラーを返す", async () => {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    const before = useConnection.getState().client;
    const res = await useConnection.getState().switchServer(PORTABLE);
    expect(res.ok).toBe(false);
    if (!res.ok) expect(res.errorKind).toBe("network");
    const st = useConnection.getState();
    expect(st.activeServerId).toBe(HOME);
    expect(st.status).toBe("connected");
    expect(st.client).toBe(before);
    expect(st.switchingTo).toBeNull();
  });

  it("切替先の URL に別のサーバーがいたら切り替えない", async () => {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    net["http://10.0.0.2:8787"] = { serverId: "DDDDDDDDDDDDDDDD", token: "portable-tok" };
    await useConnection.getState().hydrate();
    const res = await useConnection.getState().switchServer(PORTABLE);
    expect(res.ok).toBe(false);
    expect(useConnection.getState().activeServerId).toBe(HOME);
  });

  it("別サーバーへ切り替えるとキューを消し、onActiveServerChange に通知する", async () => {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    net["http://10.0.0.2:8787"] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    usePlayer.getState().setQueue([makeTrack(1) as Track, makeTrack(2) as Track], 0);
    const listener = jest.fn();
    const off = onActiveServerChange(listener);

    await useConnection.getState().switchServer(PORTABLE);
    expect(usePlayer.getState().queue).toEqual([]);
    expect(listener).toHaveBeenCalledWith(PORTABLE, HOME);

    // 同じサーバーへの再接続では呼ばない。
    listener.mockClear();
    await useConnection.getState().connect("10.0.0.2:8787", "portable-tok");
    expect(listener).not.toHaveBeenCalled();

    // 切断を挟んで別サーバーへ繋いでも、前のサーバーと違えば通知する。
    await useConnection.getState().disconnect({ keepUrl: true, keepToken: true });
    expect(listener).not.toHaveBeenCalled();
    await useConnection.getState().switchServer(HOME);
    expect(listener).toHaveBeenCalledWith(HOME, PORTABLE);
    off();
  });
});

describe("自動選択とフェイルオーバー", () => {
  it("起動時にアクティブが届かなければ、届く登録サーバーのうち最近使ったものへ切り替える", async () => {
    seedTwoServers({ homeLast: 100, portableLast: 50 });
    const third = entry("CCCCCCCCCCCCCCCC", "http://10.0.0.3:8787", { lastConnectedAt: 80 });
    const reg = registry();
    kv.set(SERVERS_STORE_KEYS.servers, JSON.stringify({ ...reg, servers: [...reg.servers, third] }));
    kv.set(serverTokenKey(third.id), "third-tok");
    net["http://10.0.0.2:8787"] = { serverId: PORTABLE, token: "portable-tok" };
    net["http://10.0.0.3:8787"] = { serverId: third.id, token: "third-tok" };
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    expect(st.status).toBe("connected");
    expect(st.activeServerId).toBe(third.id);
    expect(st.hydrated).toBe(true);
  });

  it("全滅ならアクティブのままオフライン（error）", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    expect(st.activeServerId).toBe(HOME);
    expect(st.status).toBe("error");
    expect(st.errorKind).toBe("network");
    expect(st.baseUrl).toBe("http://10.0.0.1:8787");
  });

  it("unauthorized のサーバーは自動選択しない", async () => {
    seedTwoServers();
    net["http://10.0.0.2:8787"] = { serverId: PORTABLE, token: "revoked-on-server" };
    await useConnection.getState().hydrate();
    expect(useConnection.getState().activeServerId).toBe(HOME);
    expect(useConnection.getState().status).toBe("error");
  });

  it("アクティブが unauthorized なら他へ自動で移らない（トークン再入力を促す）", async () => {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "rotated" };
    net["http://10.0.0.2:8787"] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    expect(useConnection.getState().activeServerId).toBe(HOME);
    expect(useConnection.getState().errorKind).toBe("unauthorized");
  });

  it("明示的に切断した状態（activeServerId=null）では自動接続しない", async () => {
    seedTwoServers({ active: null });
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    expect(useConnection.getState().status).toBe("idle");
    expect(fetchMock).not.toHaveBeenCalled();
    await expect(useConnection.getState().failover()).resolves.toBe(false);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("実行中の failover: オフラインのアクティブ → 届く別サーバーへ", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate();
    expect(useConnection.getState().status).toBe("error");
    net["http://10.0.0.2:8787"] = { serverId: PORTABLE, token: "portable-tok" };
    await expect(useConnection.getState().failover()).resolves.toBe(true);
    expect(useConnection.getState().activeServerId).toBe(PORTABLE);
    expect(useConnection.getState().status).toBe("connected");
  });

  it("再生中は自動で切り替えない", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate();
    net["http://10.0.0.2:8787"] = { serverId: PORTABLE, token: "portable-tok" };
    usePlayer.setState({ isPlaying: true });
    await expect(useConnection.getState().failover()).resolves.toBe(false);
    expect(useConnection.getState().activeServerId).toBe(HOME);
  });

  it("再生中は起動時の自動選択もしない", async () => {
    seedTwoServers();
    net["http://10.0.0.2:8787"] = { serverId: PORTABLE, token: "portable-tok" };
    usePlayer.setState({ isPlaying: true });
    await useConnection.getState().hydrate();
    expect(useConnection.getState().activeServerId).toBe(HOME);
    expect(useConnection.getState().status).toBe("error");
  });

  it("アクティブの URL に別サーバーがいたら（IP 再割当て）そのサーバーとはみなさない", async () => {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: "DDDDDDDDDDDDDDDD", token: "home-tok" };
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    expect(st.activeServerId).toBe(HOME);
    expect(st.status).toBe("error");
    expect(st.serverId).toBeNull();
    expect(st.client).toBeNull();
  });

  it("recheck でも別サーバーの応答は失敗扱い", async () => {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    net["http://10.0.0.1:8787"] = { serverId: "DDDDDDDDDDDDDDDD", token: "home-tok" };
    await expect(useConnection.getState().recheck()).resolves.toBe(false);
    expect(useConnection.getState().status).toBe("error");
    expect(useConnection.getState().errorKind).toBe("network");
  });
});

describe("mDNS 突き合わせ", () => {
  const servers = {
    [HOME]: entry(HOME, "http://10.0.0.1:8787"),
    [syntheticServerId("http://10.0.0.5:8787")]: entry(syntheticServerId("http://10.0.0.5:8787"), "http://10.0.0.5:8787"),
  };
  const cand = (host: string, serverId?: string): DiscoveredCandidate =>
    toDiscoveredCandidate({ host, port: 8787, serverId })!;

  it("matchDiscovered: TXT の serverId 一致は既知（URL が違えば代替 URL）、未登録は新規", () => {
    const m = matchDiscovered(servers, [
      cand("10.0.0.9", HOME),
      cand("10.0.0.7", "EEEEEEEEEEEEEEEE"),
      cand("10.0.0.1"), // serverId 無しで登録 URL と同じ → 既知
      cand("10.0.0.8"), // serverId 無しで未知 → 新規（確かめるまで誰か分からない）
      cand("10.0.0.5", "FFFFFFFFFFFFFFFF"), // 合成 id の旧サーバーが serverId を出すようになった
    ]);
    expect(m.known[HOME]).toEqual(["http://10.0.0.9:8787", "http://10.0.0.1:8787"]);
    expect(m.known[syntheticServerId("http://10.0.0.5:8787")]).toEqual(["http://10.0.0.5:8787"]);
    expect(m.unknown.map((c) => [c.baseUrl, c.serverId])).toEqual([
      ["http://10.0.0.7:8787", "EEEEEEEEEEEEEEEE"],
      ["http://10.0.0.8:8787", null],
    ]);
  });

  it("toDiscoveredCandidate: 不正な TXT serverId は捨て、IPv6 は角括弧で囲む", () => {
    expect(toDiscoveredCandidate({ host: "10.0.0.1", port: 1, serverId: "../x" })?.serverId).toBeNull();
    expect(toDiscoveredCandidate({ host: "fe80::1", port: 8787 })?.baseUrl).toBe("http://[fe80::1]:8787");
    expect(toDiscoveredCandidate({ host: "", port: 8787 })).toBeNull();
  });

  it("TXT の serverId が一致した候補 URL でアクティブに復帰し、baseUrl を更新する", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate(); // 10.0.0.1 は不達
    net["http://10.0.0.9:8787"] = { serverId: HOME, token: "home-tok" };
    useConnection.getState().reportDiscovered([{ host: "10.0.0.9", port: 8787, serverId: HOME }]);
    await useConnection.getState().failover();
    const st = useConnection.getState();
    expect(st.activeServerId).toBe(HOME);
    expect(st.status).toBe("connected");
    expect(st.baseUrl).toBe("http://10.0.0.9:8787");
    expect(st.servers[HOME].baseUrl).toBe("http://10.0.0.9:8787");
    expect(registry().servers.find((e) => e.id === HOME)?.baseUrl).toBe("http://10.0.0.9:8787");
  });

  it("serverId 無しの候補にはトークンを送らない（叩かず、採用もしない）", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate();
    net["http://10.0.0.9:8787"] = { serverId: HOME, token: "home-tok" };
    fetchMock.mockClear();
    useConnection.getState().reportDiscovered([
      { host: "10.0.0.8", port: 8787 },
      { host: "10.0.0.9", port: 8787 },
    ]);
    await useConnection.getState().failover();
    const called = fetchMock.mock.calls.map((c) => new URL(c[0] as string).origin);
    expect(called).not.toContain("http://10.0.0.8:8787");
    expect(called).not.toContain("http://10.0.0.9:8787");
    const st = useConnection.getState();
    expect(st.status).toBe("error");
    expect(st.servers[HOME].baseUrl).toBe("http://10.0.0.1:8787");
  });
});

describe("disconnect と接続画面の初期値", () => {
  it("keepUrl + keepToken: 一覧に残してアクティブを外し、再起動後も初期値に出す（自動接続しない）", async () => {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    await useConnection.getState().disconnect({ keepUrl: true, keepToken: true });
    let st = useConnection.getState();
    expect(st.activeServerId).toBeNull();
    expect(st.servers[HOME]).toBeTruthy();
    expect(st.lastBaseUrl).toBe("http://10.0.0.1:8787");
    expect(st.lastToken).toBe("home-tok");

    resetConnection();
    fetchMock.mockClear();
    await useConnection.getState().hydrate();
    st = useConnection.getState();
    expect(st.status).toBe("idle");
    expect(st.lastBaseUrl).toBe("http://10.0.0.1:8787");
    expect(st.lastToken).toBe("home-tok");
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("既定: そのサーバーだけ一覧・トークンから消え、他サーバーは残る", async () => {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    await useConnection.getState().disconnect();
    const st = useConnection.getState();
    expect(Object.keys(st.servers)).toEqual([PORTABLE]);
    expect(kv.has(serverTokenKey(HOME))).toBe(false);
    expect(kv.get(serverTokenKey(PORTABLE))).toBe("portable-tok");
    expect(st.lastBaseUrl).toBeNull();
  });
});

describe("addServer（今の接続を保ったまま追加）", () => {
  async function connectedHome() {
    seedTwoServers();
    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    expect(useConnection.getState().status).toBe("connected");
  }

  it("失敗しても元の接続・他サーバーのトークンは変わらず、退避もしない", async () => {
    await connectedHome();
    const before = useConnection.getState();
    setItem.mockClear();
    delItem.mockClear();
    let resolveFetch: () => void = () => undefined;
    const gate = new Promise<void>((r) => (resolveFetch = r));
    fetchMock.mockImplementationOnce(async () => {
      // 疎通確認中もアクティブ・client・status は変わらない。
      const mid = useConnection.getState();
      expect(mid.activeServerId).toBe(HOME);
      expect(mid.client).toBe(before.client);
      expect(mid.status).toBe("connected");
      await gate;
      throw new TypeError("Network request failed");
    });
    const p = useConnection.getState().addServer("10.0.0.7:8787", "x");
    resolveFetch();
    const res = await p;
    expect(res.ok).toBe(false);
    if (!res.ok) expect(res.errorKind).toBe("network");
    const st = useConnection.getState();
    expect(st.activeServerId).toBe(HOME);
    expect(st.client).toBe(before.client);
    expect(st.status).toBe("connected");
    expect(st.baseUrl).toBe("http://10.0.0.1:8787");
    expect(st.lastBaseUrl).toBeNull();
    expect(Object.keys(st.servers).sort()).toEqual([HOME, PORTABLE].sort());
    expect(setItem).not.toHaveBeenCalled();
    expect(delItem).not.toHaveBeenCalled();
    expect(kv.get(serverTokenKey(HOME))).toBe("home-tok");
    expect(kv.get(serverTokenKey(PORTABLE))).toBe("portable-tok");
  });

  it("成功したら登録して新サーバーへ切り替える（他サーバーのトークンは不変）", async () => {
    await connectedHome();
    net["http://10.0.0.3:8787"] = { serverId: "CCCCCCCCCCCCCCCC", token: "c-tok" };
    await expect(useConnection.getState().addServer("10.0.0.3:8787", "c-tok")).resolves.toEqual({ ok: true });
    const st = useConnection.getState();
    expect(st.activeServerId).toBe("CCCCCCCCCCCCCCCC");
    expect(st.status).toBe("connected");
    expect(getDataOwnerId()).toBe("CCCCCCCCCCCCCCCC");
    expect(kv.get(serverTokenKey(HOME))).toBe("home-tok");
    expect(kv.get(serverTokenKey(PORTABLE))).toBe("portable-tok");
  });

  it("同じ serverId が既にあれば更新する", async () => {
    await connectedHome();
    net["http://10.0.0.22:8787"] = { serverId: PORTABLE, token: "new-portable" };
    await expect(useConnection.getState().addServer("10.0.0.22:8787", "new-portable")).resolves.toEqual({ ok: true });
    const st = useConnection.getState();
    expect(Object.keys(st.servers).sort()).toEqual([HOME, PORTABLE].sort());
    expect(st.servers[PORTABLE].baseUrl).toBe("http://10.0.0.22:8787");
    expect(kv.get(serverTokenKey(PORTABLE))).toBe("new-portable");
  });
});

describe("データの持ち主と id 付け替え", () => {
  it("合成 id → serverId の付け替えを onServerIdRemap に通知し、持ち主も付け替わる（切替通知はしない）", async () => {
    installFakeSecureStore({ "crateforge.baseUrl": "http://10.0.0.1:8787", "crateforge.token": "tok" });
    const synth = syntheticServerId("http://10.0.0.1:8787");
    const remap = jest.fn();
    const change = jest.fn();
    const off1 = onServerIdRemap(remap);
    const off2 = onActiveServerChange(change);

    await useConnection.getState().hydrate(); // オフライン: 合成 id のまま
    expect(getDataOwnerId()).toBe(synth);
    expect(remap).not.toHaveBeenCalled();

    net["http://10.0.0.1:8787"] = { serverId: HOME, token: "tok" };
    await expect(useConnection.getState().recheck()).resolves.toBe(true);
    expect(remap).toHaveBeenCalledWith(synth, HOME);
    expect(getDataOwnerId()).toBe(HOME);
    expect(change).not.toHaveBeenCalled();
    off1();
    off2();
  });
});

describe("競合: 後から始まった操作を優先する", () => {
  function bothReachable() {
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
  }

  it("switchServer: 確認中に切断されたら結果を捨てる（切り替えない）", async () => {
    seedTwoServers();
    bothReachable();
    await useConnection.getState().hydrate();
    expect(useConnection.getState().activeServerId).toBe(HOME);

    const release = gate(PORTABLE_URL);
    const p = useConnection.getState().switchServer(PORTABLE);
    await until(() => fetchMock.mock.calls.some((c) => String(c[0]).startsWith(PORTABLE_URL)), "portable probe");
    await useConnection.getState().disconnect({ keepUrl: true, keepToken: true });
    release();
    await expect(p).resolves.toMatchObject({ ok: false, error: "別の操作で中断しました" });
    const st = useConnection.getState();
    expect(st.activeServerId).toBeNull();
    expect(st.status).toBe("idle");
    expect(st.switchingTo).toBeNull();
  });

  it("addServer: 確認中に別サーバーへ切り替えたら登録も切替もしない", async () => {
    seedTwoServers();
    bothReachable();
    await useConnection.getState().hydrate();
    const NEW_URL = "http://10.0.0.9:8787";
    net[NEW_URL] = { serverId: "CCCCCCCCCCCCCCCC", token: "new-tok" };

    const release = gate(NEW_URL);
    const p = useConnection.getState().addServer(NEW_URL, "new-tok");
    await until(() => fetchMock.mock.calls.some((c) => String(c[0]).startsWith(NEW_URL)), "new probe");
    await expect(useConnection.getState().switchServer(PORTABLE)).resolves.toEqual({ ok: true });
    release();
    await expect(p).resolves.toMatchObject({ ok: false, error: "別の操作で中断しました" });
    const st = useConnection.getState();
    expect(st.activeServerId).toBe(PORTABLE);
    expect(st.servers.CCCCCCCCCCCCCCCC).toBeUndefined();
    expect(kv.get(serverTokenKey("CCCCCCCCCCCCCCCC"))).toBeUndefined();
  });

  it("recheck: 確認中に別サーバーへ切り替えたら古い結果を書き込まない", async () => {
    seedTwoServers();
    bothReachable();
    await useConnection.getState().hydrate();

    const release = gate(HOME_URL);
    const p = useConnection.getState().recheck();
    await until(() => !!gates[HOME_URL] && fetchMock.mock.calls.length > 0, "recheck probe");
    await expect(useConnection.getState().switchServer(PORTABLE)).resolves.toEqual({ ok: true });
    release();
    await expect(p).resolves.toBe(false);
    const st = useConnection.getState();
    expect(st.activeServerId).toBe(PORTABLE);
    expect(st.serverId).toBe(PORTABLE);
    expect(st.baseUrl).toBe(PORTABLE_URL);
    expect(st.status).toBe("connected");
  });

  it("failover: 切替中（switchingTo）なら何もしない", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate(); // 全滅 → オフライン
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    useConnection.setState({ switchingTo: PORTABLE });
    fetchMock.mockClear();
    await expect(useConnection.getState().failover()).resolves.toBe(false);
    expect(fetchMock).not.toHaveBeenCalled();
    expect(useConnection.getState().activeServerId).toBe(HOME);
  });

  it("failover: 確認中に手動の切替が始まったら自動では切り替えない", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate();
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    const release = gate(PORTABLE_URL);
    const p = useConnection.getState().failover();
    await until(() => fetchMock.mock.calls.some((c) => String(c[0]).startsWith(PORTABLE_URL)), "failover probe");
    useConnection.setState({ switchingTo: PORTABLE });
    release();
    await expect(p).resolves.toBe(false);
    expect(useConnection.getState().activeServerId).toBe(HOME);
  });

  it("failover: 確認中にキューができたら別サーバーへは移らない", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate();
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    const release = gate(PORTABLE_URL);
    const p = useConnection.getState().failover();
    await until(() => fetchMock.mock.calls.some((c) => String(c[0]).startsWith(PORTABLE_URL)), "failover probe");
    usePlayer.setState({ queue: [makeTrack(1) as Track] });
    release();
    await expect(p).resolves.toBe(false);
    expect(useConnection.getState().activeServerId).toBe(HOME);
    expect(usePlayer.getState().queue).toHaveLength(1);
  });
});

describe("hydrate が利用者の操作に追い越されても connecting のまま残らない", () => {
  it("確認中に別サーバーへの切替が失敗しても、アクティブの確認結果で接続済みになる", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    const release = gate(HOME_URL);
    const p = useConnection.getState().hydrate();
    await until(() => useConnection.getState().status === "connecting", "connecting");
    // PORTABLE は不達 → 切替は失敗して元に留まる。
    await expect(useConnection.getState().switchServer(PORTABLE)).resolves.toMatchObject({ ok: false });
    release();
    await p;
    const st = useConnection.getState();
    expect(st.status).toBe("connected");
    expect(st.activeServerId).toBe(HOME);
    expect(st.client).not.toBeNull();
    expect(st.hydrated).toBe(true);
  });

  it("確認中にアクティブ以外を削除し、アクティブが届かなければオフライン（error）になる", async () => {
    seedTwoServers();
    const release = gate(HOME_URL);
    const p = useConnection.getState().hydrate();
    await until(() => useConnection.getState().status === "connecting", "connecting");
    await useConnection.getState().removeServer(PORTABLE);
    release(); // HOME は不達
    await p;
    const st = useConnection.getState();
    expect(st.status).toBe("error");
    expect(st.errorKind).toBe("network");
    expect(st.activeServerId).toBe(HOME);
    expect(st.hydrated).toBe(true);
  });

  it("削除の書き込み中に hydrate の確認が終わっても、消したサーバーを書き戻さない", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    // 応答し終えた数を数える（hydrate の確認が終わったことを待つため）。
    let answered = 0;
    global.fetch = (async (...a: Parameters<typeof fetchMock>) => {
      const r = await fetchMock(...a);
      answered++;
      return r;
    }) as unknown as typeof fetch;
    const releaseProbe = gate(HOME_URL);
    const p = useConnection.getState().hydrate();
    await until(() => useConnection.getState().status === "connecting", "connecting");
    // servers JSON の書き込みを止めて、削除を書き込み途中にする。
    let releaseWrite: () => void = () => undefined;
    const hold = new Promise<void>((r) => (releaseWrite = r));
    setItem.mockImplementation(async (k: string, v: string) => {
      if (k === SERVERS_STORE_KEYS.servers) await hold;
      kv.set(k, v);
    });
    const removing = useConnection.getState().removeServer(PORTABLE);
    await until(() => setItem.mock.calls.some((c) => c[0] === SERVERS_STORE_KEYS.servers), "removal writing");
    releaseProbe();
    await until(() => answered >= 1, "hydrate probe answered");
    // マクロタスク 1 回でマイクロタスクを流し切る（hydrate は確認を終えて、登録の書き込み待ちまで進む）。
    await new Promise((r) => setTimeout(r, 0));
    // まだ削除の書き込み途中（競合の窓の中）。
    expect(registry().servers.map((e) => e.id).sort()).toEqual([HOME, PORTABLE].sort());
    releaseWrite();
    await removing;
    await p;
    const st = useConnection.getState();
    expect(st.status).toBe("connected");
    expect(st.activeServerId).toBe(HOME);
    expect(st.servers[PORTABLE]).toBeUndefined();
    expect(registry().servers.map((e) => e.id)).toEqual([HOME]);
  });

  it("確認中にアクティブを削除したら、hydrate の結果で戻さない", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    const release = gate(HOME_URL);
    const p = useConnection.getState().hydrate();
    await until(() => useConnection.getState().status === "connecting", "connecting");
    await useConnection.getState().removeServer(HOME);
    release();
    await p;
    const st = useConnection.getState();
    expect(st.activeServerId).toBeNull();
    expect(st.status).toBe("idle");
    expect(st.servers[HOME]).toBeUndefined();
  });
});

describe("登録の書き換えは直列化する", () => {
  /** そのキーへの SecureStore 書き込みを止める。戻り値で解く。 */
  function holdWrites(key: string): () => void {
    let release: () => void = () => undefined;
    const hold = new Promise<void>((r) => (release = r));
    setItem.mockImplementation(async (k: string, v: string) => {
      if (k === key) await hold;
      kv.set(k, v);
    });
    return release;
  }

  /** そのキーへの書き込みが、今の回数より 1 回多く始まるまで待つ（hydrate の書き込みと区別する）。 */
  function writesTo(key: string): () => number {
    return () => setItem.mock.calls.filter((c) => c[0] === key).length;
  }

  /** fetch の応答を数える（疎通確認が終わったことを待つため）。 */
  function countAnswers(): () => number {
    let answered = 0;
    global.fetch = (async (...a: Parameters<typeof fetchMock>) => {
      const r = await fetchMock(...a);
      answered++;
      return r;
    }) as unknown as typeof fetch;
    return () => answered;
  }

  async function connectedHome() {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    expect(useConnection.getState().status).toBe("connected");
    // オフラインからの復帰扱いにして recheck に commit させる。
    useConnection.setState({ status: "error", errorKind: "network", client: null });
  }

  it("recheck の commit の書き込み中に別サーバーを削除しても、消したサーバーを書き戻さない", async () => {
    await connectedHome();
    const activeWrites = writesTo(SERVERS_STORE_KEYS.activeServerId);
    const before = activeWrites();
    const release = holdWrites(SERVERS_STORE_KEYS.activeServerId);
    const rechecking = useConnection.getState().recheck();
    await until(() => activeWrites() > before, "recheck commit writing");
    const removing = useConnection.getState().removeServer(PORTABLE);
    release();
    await Promise.all([rechecking, removing]);
    const st = useConnection.getState();
    expect(st.servers[PORTABLE]).toBeUndefined();
    expect(registry().servers.map((e) => e.id)).toEqual([HOME]);
    expect(kv.has(serverTokenKey(PORTABLE))).toBe(false);
    expect(st.activeServerId).toBe(HOME);
  });

  it("recheck の commit の書き込み中にアクティブを削除したら、削除が勝つ（登録にもアクティブにも残らない）", async () => {
    await connectedHome();
    const activeWrites = writesTo(SERVERS_STORE_KEYS.activeServerId);
    const before = activeWrites();
    const release = holdWrites(SERVERS_STORE_KEYS.activeServerId);
    const rechecking = useConnection.getState().recheck();
    await until(() => activeWrites() > before, "recheck commit writing");
    const removing = useConnection.getState().removeServer(HOME);
    release();
    await Promise.all([rechecking, removing]);
    const st = useConnection.getState();
    expect(st.servers[HOME]).toBeUndefined();
    expect(st.activeServerId).toBeNull();
    expect(registry().servers.map((e) => e.id)).toEqual([PORTABLE]);
    expect(kv.has(SERVERS_STORE_KEYS.activeServerId)).toBe(false);
    expect(kv.has(serverTokenKey(HOME))).toBe(false);
  });

  it("削除より前に始まった commit がロック待ちなら、削除の後に書き戻さない", async () => {
    await connectedHome();
    // 名前の変更の書き込みでロックを塞ぎ、その間に recheck の commit を待たせる。
    const registryWrites = writesTo(SERVERS_STORE_KEYS.servers);
    const before = registryWrites();
    const release = holdWrites(SERVERS_STORE_KEYS.servers);
    const renaming = useConnection.getState().renameServer(PORTABLE, "持ち出し");
    await until(() => registryWrites() > before, "rename writing");
    const answered = countAnswers();
    const rechecking = useConnection.getState().recheck();
    await until(() => answered() >= 1, "recheck probe answered");
    await new Promise((r) => setTimeout(r, 0));
    const removing = useConnection.getState().removeServer(HOME);
    release();
    await Promise.all([renaming, rechecking, removing]);
    await expect(rechecking).resolves.toBe(false);
    const st = useConnection.getState();
    expect(st.servers[HOME]).toBeUndefined();
    expect(st.activeServerId).toBeNull();
    expect(st.servers[PORTABLE].alias).toBe("持ち出し");
    expect(registry().servers.map((e) => e.id)).toEqual([PORTABLE]);
    expect(kv.has(SERVERS_STORE_KEYS.activeServerId)).toBe(false);
  });

  it("一覧に残す切断の後にロックを取った commit は、接続し直さない", async () => {
    await connectedHome();
    const registryWrites = writesTo(SERVERS_STORE_KEYS.servers);
    const before = registryWrites();
    const release = holdWrites(SERVERS_STORE_KEYS.servers);
    const renaming = useConnection.getState().renameServer(PORTABLE, "持ち出し");
    await until(() => registryWrites() > before, "rename writing");
    // recheck の確認中に切断を始める（切断は名前の変更の後、recheck の commit より前にロックを待つ）。
    const answered = countAnswers();
    const releaseProbe = gate(HOME_URL);
    const rechecking = useConnection.getState().recheck();
    await until(() => fetchMock.mock.calls.some((c) => String(c[0]).startsWith(HOME_URL)), "recheck probe");
    const disconnecting = useConnection.getState().disconnect({ keepUrl: true, keepToken: true });
    releaseProbe();
    await until(() => answered() >= 1, "recheck probe answered");
    await new Promise((r) => setTimeout(r, 0));
    release();
    await Promise.all([renaming, disconnecting]);
    await expect(rechecking).resolves.toBe(false);
    const st = useConnection.getState();
    expect(st.activeServerId).toBeNull();
    expect(st.status).toBe("idle");
    expect(st.servers[HOME]).toBeTruthy();
    expect(kv.has(SERVERS_STORE_KEYS.activeServerId)).toBe(false);
  });

  it("名前の変更と commit が重なっても、どちらの変更も残る", async () => {
    await connectedHome();
    const activeWrites = writesTo(SERVERS_STORE_KEYS.activeServerId);
    const before = activeWrites();
    const release = holdWrites(SERVERS_STORE_KEYS.activeServerId);
    const rechecking = useConnection.getState().recheck();
    await until(() => activeWrites() > before, "recheck commit writing");
    const renaming = useConnection.getState().renameServer(PORTABLE, "持ち出し");
    release();
    await Promise.all([rechecking, renaming]);
    expect(useConnection.getState().servers[PORTABLE].alias).toBe("持ち出し");
    expect(registry().servers.find((e) => e.id === PORTABLE)?.alias).toBe("持ち出し");
    expect(useConnection.getState().status).toBe("connected");
  });
});

describe("今の接続を変えない操作では、進行中の確認・接続を捨てない", () => {
  it("オフラインからの recheck の確認中に別サーバーを削除しても、復帰の結果を使う", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    useConnection.setState({ status: "error", errorKind: "network", client: null });
    const homeCalls = () => fetchMock.mock.calls.filter((c) => String(c[0]).startsWith(HOME_URL)).length;
    const before = homeCalls();
    const release = gate(HOME_URL);
    const rechecking = useConnection.getState().recheck();
    await until(() => homeCalls() > before, "recheck probe");
    await useConnection.getState().removeServer(PORTABLE);
    release();
    await expect(rechecking).resolves.toBe(true);
    expect(useConnection.getState().status).toBe("connected");
    expect(useConnection.getState().servers[PORTABLE]).toBeUndefined();
  });

  it("recheck の確認中に追加（addServer）が失敗しても、復帰の結果を使う", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    useConnection.setState({ status: "error", errorKind: "network", client: null });
    const homeCalls = () => fetchMock.mock.calls.filter((c) => String(c[0]).startsWith(HOME_URL)).length;
    const before = homeCalls();
    const release = gate(HOME_URL);
    const rechecking = useConnection.getState().recheck();
    await until(() => homeCalls() > before, "recheck probe");
    await expect(useConnection.getState().addServer("http://10.0.0.99:8787", "x")).resolves.toMatchObject({ ok: false });
    release();
    await expect(rechecking).resolves.toBe(true);
    expect(useConnection.getState().status).toBe("connected");
  });

  it("切替の確認中に関係ないサーバーを削除しても、切替は中断しない", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    const THIRD = "CCCCCCCCCCCCCCCC";
    useConnection.setState((st) => ({ servers: { ...st.servers, [THIRD]: entry(THIRD, "http://10.0.0.3:8787") } }));
    const release = gate(PORTABLE_URL);
    const switching = useConnection.getState().switchServer(PORTABLE);
    await until(() => fetchMock.mock.calls.some((c) => String(c[0]).startsWith(PORTABLE_URL)), "switch probe");
    await useConnection.getState().removeServer(THIRD);
    release();
    await expect(switching).resolves.toEqual({ ok: true });
    expect(useConnection.getState().activeServerId).toBe(PORTABLE);
    expect(useConnection.getState().servers[THIRD]).toBeUndefined();
  });

  it("connect の確認中に切替が失敗しても、connect の結果で確定する（connecting のまま残らない）", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    const release = gate(HOME_URL);
    const connecting = useConnection.getState().connect(HOME_URL, "home-tok");
    await until(() => useConnection.getState().status === "connecting", "connecting");
    // PORTABLE は不達 → 切替は失敗（opGen は進む）。
    await expect(useConnection.getState().switchServer(PORTABLE)).resolves.toMatchObject({ ok: false });
    release();
    await expect(connecting).resolves.toBe(true);
    const st = useConnection.getState();
    expect(st.status).toBe("connected");
    expect(st.activeServerId).toBe(HOME);
  });

  it("connect の確認中に追加が失敗し、connect も届かなければエラーになる（connecting のまま残らない）", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    const release = gate("http://10.0.0.50:8787");
    const connecting = useConnection.getState().connect("http://10.0.0.50:8787", "t");
    await until(() => useConnection.getState().status === "connecting", "connecting");
    await expect(useConnection.getState().addServer("http://10.0.0.99:8787", "x")).resolves.toMatchObject({ ok: false });
    release(); // 10.0.0.50 は不達
    await expect(connecting).resolves.toBe(false);
    const st = useConnection.getState();
    expect(st.status).toBe("error");
    expect(st.lastBaseUrl).toBe("http://10.0.0.50:8787");
  });

  it("connect の接続先がその間に削除されたら、中断として connecting から戻す", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    const release = gate(PORTABLE_URL);
    const connecting = useConnection.getState().connect(PORTABLE_URL, "portable-tok");
    await until(() => useConnection.getState().status === "connecting", "connecting");
    await useConnection.getState().removeServer(PORTABLE);
    release();
    await expect(connecting).resolves.toBe(false);
    const st = useConnection.getState();
    expect(st.status).toBe("error");
    expect(st.servers[PORTABLE]).toBeUndefined();
    expect(registry().servers.map((e) => e.id)).toEqual([HOME]);
  });
});

describe("1 サーバーの複数のアドレス（利用者のアドレスは自動で消さない）", () => {
  const ALT = "http://10.0.0.7:8787"; // 家の LAN（mDNS）
  const urlsOf = (id: string) => useConnection.getState().servers[id].urls;
  const savedUrlsOf = (id: string) =>
    (registry().servers as Array<ServerEntry & { urls?: string[] }>).find((e) => e.id === id)?.urls;
  const pinnedOf = (id: string) => useConnection.getState().servers[id].pinnedUrls;

  /** PORTABLE につないだ状態から始める（HOME の登録 URL = VPN 等の HOME_URL）。 */
  async function onPortable() {
    seedTwoServers({ active: PORTABLE });
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
  }

  /** アプリを再起動する（保存済みの登録から hydrate し直す。mDNS はまだ見つかっていない）。 */
  async function restart() {
    resetConnection();
    await useConnection.getState().hydrate();
  }

  it("VPN の登録 URL が遅いだけなら、家では LAN でつなぎ、両方のアドレスを残す（外では VPN で戻る）", async () => {
    await onPortable();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    net[ALT] = { serverId: HOME, token: "home-tok" };
    useConnection.getState().reportDiscovered([{ host: "10.0.0.7", port: 8787, serverId: HOME }]);
    const release = gate(HOME_URL);
    setTimeout(release, 600); // 猶予（300ms）より後に答える
    await expect(useConnection.getState().switchServer(HOME)).resolves.toEqual({ ok: true });
    expect(useConnection.getState().baseUrl).toBe(ALT);
    expect(urlsOf(HOME)).toEqual([ALT, HOME_URL]);
    expect(savedUrlsOf(HOME)).toEqual([ALT, HOME_URL]);
    await new Promise((r) => setTimeout(r, 700));
    // 外出（LAN は届かない・mDNS も無い）。再起動すると VPN の URL でつながる。
    delete net[ALT];
    await restart();
    expect(useConnection.getState().status).toBe("connected");
    expect(useConnection.getState().baseUrl).toBe(HOME_URL);
    expect(urlsOf(HOME)).toEqual([HOME_URL, ALT]);
  });

  it("今のネットワークから VPN の URL が届かなくても、LAN でつないだときに VPN の URL を消さない", async () => {
    await onPortable();
    net[ALT] = { serverId: HOME, token: "home-tok" }; // HOME_URL はこのネットワークからは不達
    useConnection.getState().reportDiscovered([{ host: "10.0.0.7", port: 8787, serverId: HOME }]);
    await expect(useConnection.getState().switchServer(HOME)).resolves.toEqual({ ok: true });
    expect(urlsOf(HOME)).toEqual([ALT, HOME_URL]);
    // 外出先で VPN が届くようになれば、そのまま VPN の URL でつながる。
    delete net[ALT];
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await restart();
    expect(useConnection.getState().baseUrl).toBe(HOME_URL);
    expect(urlsOf(HOME)).toEqual([HOME_URL, ALT]);
  });

  it("DHCP で IP が変わった: 新しい IP を足して先頭にし、次の起動からは mDNS を待たずにつながる", async () => {
    seedTwoServers({ active: HOME });
    net[ALT] = { serverId: HOME, token: "home-tok" }; // 登録 URL（.1）は不達
    await useConnection.getState().hydrate();
    expect(useConnection.getState().status).toBe("error");
    useConnection.getState().reportDiscovered([{ host: "10.0.0.7", port: 8787, serverId: HOME }]);
    await until(() => useConnection.getState().status === "connected", "failover to new IP");
    expect(useConnection.getState().baseUrl).toBe(ALT);
    expect(urlsOf(HOME)).toEqual([ALT, HOME_URL]);
    await restart();
    expect(useConnection.getState().status).toBe("connected");
    expect(useConnection.getState().baseUrl).toBe(ALT);
  });

  it("代替 URL への connect が失敗した後の再試行（再認証）でも、他のアドレスは残る", async () => {
    await onPortable();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    net[ALT] = { serverId: HOME, token: "new-tok" };
    await expect(useConnection.getState().connect(ALT, "bad")).resolves.toBe(false);
    await expect(useConnection.getState().connect(ALT, "new-tok")).resolves.toBe(true);
    expect(useConnection.getState().baseUrl).toBe(ALT);
    expect(urlsOf(HOME)).toEqual([ALT, HOME_URL]);
    expect(kv.get(serverTokenKey(HOME))).toBe("new-tok");
  });

  it("connect の失敗後に recheck で復帰しても、他のアドレスは残る", async () => {
    await onPortable();
    await expect(useConnection.getState().connect(ALT, "home-tok")).resolves.toBe(false);
    net[ALT] = { serverId: HOME, token: "home-tok" };
    await expect(useConnection.getState().recheck()).resolves.toBe(true);
    expect(useConnection.getState().activeServerId).toBe(HOME);
    expect(urlsOf(HOME)).toEqual([ALT, HOME_URL]);
  });

  it("一覧に残す切断（keepUrl）の初期値は、最後につながったアドレス", async () => {
    await onPortable();
    net[ALT] = { serverId: HOME, token: "home-tok" };
    await expect(useConnection.getState().connect(ALT, "home-tok")).resolves.toBe(true);
    await useConnection.getState().disconnect({ keepUrl: true, keepToken: true });
    expect(useConnection.getState().lastBaseUrl).toBe(ALT);
    expect(urlsOf(HOME)).toEqual([ALT, HOME_URL]);
  });

  it("起動時の自動選択（アクティブが届かず別サーバーへ）でも、確認中に増えたアドレスを書き戻しで消さない", async () => {
    seedTwoServers({ active: HOME });
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    const release = gate(PORTABLE_URL);
    const hydrating = useConnection.getState().hydrate();
    await until(() => fetchMock.mock.calls.some((c) => String(c[0]).startsWith(PORTABLE_URL)), "portable probe");
    // 確認中に PORTABLE のアドレスが増えた（別の操作で登録された）。
    useConnection.setState((st) => ({
      servers: { ...st.servers, [PORTABLE]: { ...st.servers[PORTABLE], urls: [PORTABLE_URL, "http://10.0.0.8:8787"] } },
    }));
    release();
    await hydrating;
    expect(useConnection.getState().activeServerId).toBe(PORTABLE);
    expect(urlsOf(PORTABLE)).toEqual([PORTABLE_URL, "http://10.0.0.8:8787"]);
    expect(savedUrlsOf(PORTABLE)).toEqual([PORTABLE_URL, "http://10.0.0.8:8787"]);
    // 届かなかったアクティブのアドレスも消えない。
    expect(urlsOf(HOME)).toEqual([HOME_URL]);
  });

  it("切替の確認中に増えたアドレスも、commit がロックの中で最新のエントリに足す", async () => {
    await onPortable();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    const release = gate(HOME_URL);
    const switching = useConnection.getState().switchServer(HOME);
    await until(() => fetchMock.mock.calls.some((c) => String(c[0]).startsWith(HOME_URL)), "home probe");
    useConnection.setState((st) => ({
      servers: { ...st.servers, [HOME]: { ...st.servers[HOME], urls: [HOME_URL, ALT] } },
    }));
    release();
    await expect(switching).resolves.toEqual({ ok: true });
    expect(urlsOf(HOME)).toEqual([HOME_URL, ALT]);
  });

  it("削除して登録し直したら、前のアドレスは戻らない", async () => {
    await onPortable();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    net[ALT] = { serverId: HOME, token: "home-tok" };
    await expect(useConnection.getState().switchServer(HOME)).resolves.toEqual({ ok: true });
    await expect(useConnection.getState().connect(ALT, "home-tok")).resolves.toBe(true);
    expect(urlsOf(HOME)).toEqual([ALT, HOME_URL]);
    await useConnection.getState().removeServer(HOME);
    await expect(useConnection.getState().addServer(ALT, "home-tok")).resolves.toEqual({ ok: true });
    expect(urlsOf(HOME)).toEqual([ALT]);
  });

  it("利用者が入力した別の URL も足して先頭にする（前のアドレスは残る）", async () => {
    await onPortable();
    net["http://10.0.0.9:8787"] = { serverId: HOME, token: "home-tok" };
    await expect(useConnection.getState().connect("http://10.0.0.9:8787", "home-tok")).resolves.toBe(true);
    expect(urlsOf(HOME)).toEqual(["http://10.0.0.9:8787", HOME_URL]);
    expect(registry().servers.find((e) => e.id === HOME)?.baseUrl).toBe("http://10.0.0.9:8787");
  });

  it("利用者が入力したアドレスも 5 件まで（超えたら古いものから）", async () => {
    await onPortable();
    for (let k = 1; k <= 6; k++) {
      const u = `http://10.0.1.${k}:8787`;
      net[u] = { serverId: HOME, token: "home-tok" };
      await expect(useConnection.getState().connect(u, "home-tok")).resolves.toBe(true);
    }
    expect(urlsOf(HOME)).toEqual([6, 5, 4, 3, 2].map((k) => `http://10.0.1.${k}:8787`));
  });

  it("VPN（入力）は、DHCP で LAN の IP が 6 回変わっても（mDNS で覚えたアドレスに）押し出されない", async () => {
    const VPN = "http://100.64.0.1:8787";
    const lan = (k: number) => `http://10.0.2.${k}:8787`;
    await onPortable();
    net[VPN] = { serverId: HOME, token: "home-tok" };
    await expect(useConnection.getState().connect(VPN, "home-tok")).resolves.toBe(true);
    delete net[VPN]; // 家からは VPN は届かない
    for (let k = 1; k <= 6; k++) {
      if (k > 1) delete net[lan(k - 1)];
      net[lan(k)] = { serverId: HOME, token: "home-tok" };
      useConnection.getState().reportDiscovered([{ host: `10.0.2.${k}`, port: 8787, serverId: HOME }]);
      await expect(useConnection.getState().recheck()).resolves.toBe(true);
      expect(useConnection.getState().baseUrl).toBe(lan(k));
    }
    // mDNS で覚えた LAN のアドレスは最近の 5 件まで。入力した VPN（と旧データの登録 URL）は残る。
    const expected = [lan(6), lan(5), lan(4), lan(3), lan(2), VPN, HOME_URL];
    expect(urlsOf(HOME)).toEqual(expected);
    expect(pinnedOf(HOME)).toEqual([VPN, HOME_URL]);
    expect(savedUrlsOf(HOME)).toEqual(expected);
    // 再起動しても印は残る。外出先では VPN でつながる。
    delete net[lan(6)];
    net[VPN] = { serverId: HOME, token: "home-tok" };
    await restart();
    expect(useConnection.getState().baseUrl).toBe(VPN);
    expect(pinnedOf(HOME)).toEqual([VPN, HOME_URL]);
  });

  it("mDNS の候補（TXT の serverId が一致）を選んで connect しても、利用者のアドレスにはしない", async () => {
    await onPortable();
    net[ALT] = { serverId: HOME, token: "home-tok" };
    useConnection.getState().reportDiscovered([{ host: "10.0.0.7", port: 8787, serverId: HOME }]);
    await expect(useConnection.getState().connect(ALT, "home-tok")).resolves.toBe(true);
    expect(urlsOf(HOME)).toEqual([ALT, HOME_URL]);
    expect(pinnedOf(HOME)).toEqual([HOME_URL]);
  });

  it("保存された urls の先頭が baseUrl でなければ baseUrl を先頭にそろえる", async () => {
    const B = "http://10.0.0.9:8787";
    seedTwoServers({ active: HOME });
    const reg = registry();
    kv.set(
      SERVERS_STORE_KEYS.servers,
      JSON.stringify({
        ...reg,
        servers: reg.servers.map((e) => (e.id === PORTABLE ? { ...e, urls: [B, PORTABLE_URL] } : e)),
      }),
    );
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    expect(urlsOf(PORTABLE)).toEqual([PORTABLE_URL, B]);
    expect(useConnection.getState().servers[PORTABLE].baseUrl).toBe(PORTABLE_URL);
  });

  it("合成 id のエントリを吸収するとき、そのエントリの他のアドレスも引き継ぐ", async () => {
    const U = "http://10.0.0.3:8787";
    const V = "http://10.0.0.4:8787";
    const W = HOME_URL;
    const synth = syntheticServerId(U);
    seedTwoServers({ active: PORTABLE });
    const reg = registry();
    kv.set(
      SERVERS_STORE_KEYS.servers,
      JSON.stringify({ ...reg, servers: [...reg.servers, entry(synth, U, { urls: [U, V], hasToken: false })] }),
    );
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    expect(urlsOf(synth)).toEqual([U, V]);
    net[U] = { serverId: HOME, token: "home-tok" };
    await expect(useConnection.getState().connect(U, "home-tok")).resolves.toBe(true);
    expect(useConnection.getState().servers[synth]).toBeUndefined();
    expect(urlsOf(HOME)).toEqual([U, W, V]);
  });

  it("forgetServerUrl で利用者が忘れさせたアドレスだけ消える（最後の 1 つは消さない）", async () => {
    await onPortable();
    net[ALT] = { serverId: HOME, token: "home-tok" };
    await expect(useConnection.getState().connect(ALT, "home-tok")).resolves.toBe(true);
    await useConnection.getState().forgetServerUrl(HOME, ALT);
    expect(urlsOf(HOME)).toEqual([HOME_URL]);
    expect(useConnection.getState().servers[HOME].baseUrl).toBe(HOME_URL);
    expect(savedUrlsOf(HOME)).toEqual([HOME_URL]);
    await useConnection.getState().forgetServerUrl(HOME, HOME_URL);
    expect(urlsOf(HOME)).toEqual([HOME_URL]);
  });

  it("旧データ（urls 無し）は [baseUrl] として読み、保存し直すと urls が付く", async () => {
    seedTwoServers({ active: HOME });
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    expect(urlsOf(PORTABLE)).toEqual([PORTABLE_URL]);
    expect(savedUrlsOf(HOME)).toEqual([HOME_URL]);
  });
});

describe("probeServer は最初に確かめられた応答で決める", () => {
  it("登録 URL が応答しなくても、mDNS の代替 URL が答えたら待たずに切り替える（登録 URL も残す）", async () => {
    seedTwoServers({ active: PORTABLE });
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    net["http://10.0.0.7:8787"] = { serverId: HOME, token: "home-tok" };
    useConnection.getState().reportDiscovered([{ host: "10.0.0.7", port: 8787, serverId: HOME }]);
    const release = gate(HOME_URL); // 登録 URL は応答しないまま
    try {
      await expect(useConnection.getState().switchServer(HOME)).resolves.toEqual({ ok: true });
      expect(useConnection.getState().baseUrl).toBe("http://10.0.0.7:8787");
      expect(useConnection.getState().servers[HOME].urls).toEqual(["http://10.0.0.7:8787", HOME_URL]);
    } finally {
      release();
    }
  });

  it("先頭のアドレスが猶予内に答えれば先頭を使う", async () => {
    seedTwoServers({ active: PORTABLE });
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    net["http://10.0.0.7:8787"] = { serverId: HOME, token: "home-tok" };
    useConnection.getState().reportDiscovered([{ host: "10.0.0.7", port: 8787, serverId: HOME }]);
    const release = gate(HOME_URL);
    setTimeout(release, 50);
    await expect(useConnection.getState().switchServer(HOME)).resolves.toEqual({ ok: true });
    expect(useConnection.getState().baseUrl).toBe(HOME_URL);
  });

  it("既知のアドレスは mDNS が無くても全部確かめる", async () => {
    seedTwoServers({ active: PORTABLE });
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    useConnection.setState((st) => ({
      servers: { ...st.servers, [HOME]: { ...st.servers[HOME], urls: [HOME_URL, "http://10.0.0.7:8787"] } },
    }));
    net["http://10.0.0.7:8787"] = { serverId: HOME, token: "home-tok" };
    await expect(useConnection.getState().switchServer(HOME)).resolves.toEqual({ ok: true });
    expect(useConnection.getState().baseUrl).toBe("http://10.0.0.7:8787");
  });

  it("どのアドレスにも別のサーバーがいたら、そのサーバーとはみなさない（mismatch）", async () => {
    seedTwoServers({ active: PORTABLE });
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    useConnection.setState((st) => ({
      servers: { ...st.servers, [HOME]: { ...st.servers[HOME], urls: [HOME_URL, "http://10.0.0.7:8787"] } },
    }));
    net["http://10.0.0.7:8787"] = { serverId: "CCCCCCCCCCCCCCCC", token: "home-tok" }; // 先頭は不達、もう一方は別サーバー
    await expect(useConnection.getState().switchServer(HOME)).resolves.toMatchObject({
      ok: false,
      error: expect.stringContaining("別のサーバーが応答"),
    });
    expect(useConnection.getState().activeServerId).toBe(PORTABLE);
  });

  /** HOME の既知のアドレスを [HOME_URL（不達）, OTHER] にして、PORTABLE につないだ状態から始める。 */
  const OTHER = "http://10.0.0.7:8787";
  async function homeWithTwoUrls() {
    seedTwoServers({ active: PORTABLE });
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    useConnection.setState((st) => ({
      servers: { ...st.servers, [HOME]: { ...st.servers[HOME], urls: [HOME_URL, OTHER] } },
    }));
  }

  it("先頭が届かず mDNS の候補（serverId 一致）が 401 なら、届かないではなく再ペアリング（unauthorized）", async () => {
    seedTwoServers({ active: PORTABLE });
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    net[OTHER] = { serverId: HOME, token: "rotated" };
    useConnection.getState().reportDiscovered([{ host: "10.0.0.7", port: 8787, serverId: HOME }]);
    await expect(useConnection.getState().switchServer(HOME)).resolves.toMatchObject({
      ok: false,
      errorKind: "unauthorized",
    });
  });

  it("401 以外のエラー（500 等）は届かないより優先しない（先頭のエラーのまま）", async () => {
    seedTwoServers({ active: PORTABLE });
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    await useConnection.getState().hydrate();
    net[OTHER] = { serverId: HOME, token: "home-tok", status: 500 };
    useConnection.getState().reportDiscovered([{ host: "10.0.0.7", port: 8787, serverId: HOME }]);
    const res = await useConnection.getState().switchServer(HOME);
    expect(res).toMatchObject({ ok: false, errorKind: "network" });
  });

  it("先頭でも mDNS の候補でもない既知のアドレスの 401（serverId 無し）は、このサーバーのものとは信じない", async () => {
    await homeWithTwoUrls();
    net[OTHER] = { serverId: "CCCCCCCCCCCCCCCC", token: "x" }; // 古いデスクトップの別サーバー
    const res = await useConnection.getState().switchServer(HOME);
    expect(res.ok).toBe(false);
    expect(res.ok ? null : res.errorKind).not.toBe("unauthorized");
  });

  it("401 が別のサーバーの serverId を名乗れば mismatch", async () => {
    await homeWithTwoUrls();
    net[OTHER] = { serverId: "CCCCCCCCCCCCCCCC", token: "x", idOn401: true };
    await expect(useConnection.getState().switchServer(HOME)).resolves.toMatchObject({
      ok: false,
      error: expect.stringContaining("別のサーバーが応答"),
    });
  });

  it("401 がこのサーバーの serverId を名乗れば、先頭以外の既知のアドレスでも unauthorized", async () => {
    await homeWithTwoUrls();
    net[OTHER] = { serverId: HOME, token: "rotated", idOn401: true };
    await expect(useConnection.getState().switchServer(HOME)).resolves.toMatchObject({
      ok: false,
      errorKind: "unauthorized",
    });
  });

  it("serverId を返さない応答は、本物の id で登録したサーバーとはみなさない", async () => {
    seedTwoServers();
    net[HOME_URL] = { token: "home-tok" };
    await useConnection.getState().hydrate();
    const st = useConnection.getState();
    expect(st.status).toBe("error");
    expect(st.client).toBeNull();
  });
});

describe("先頭のアドレスが別の Crateforge に渡ったとき（401 のままにしない）", () => {
  const ALT = "http://10.0.0.7:8787";
  const CCC = "CCCCCCCCCCCCCCCC";

  it("401 の状態で同じ serverId の mDNS 候補が別のアドレスに出たら、確かめ直してつながる", async () => {
    seedTwoServers({ active: HOME });
    net[HOME_URL] = { serverId: CCC, token: "x" }; // 古いデスクトップ（401 に serverId 無し）
    await useConnection.getState().hydrate();
    expect(useConnection.getState()).toMatchObject({ status: "error", errorKind: "unauthorized" });
    net[ALT] = { serverId: HOME, token: "home-tok" };
    useConnection.getState().reportDiscovered([{ host: "10.0.0.7", port: 8787, serverId: HOME }]);
    await until(() => useConnection.getState().status === "connected", "reconnect via mDNS");
    expect(useConnection.getState().baseUrl).toBe(ALT);
    expect(useConnection.getState().activeServerId).toBe(HOME);
  });

  it("recheck は今の URL が届かなければ、既知のアドレス全部で確かめ直す", async () => {
    seedTwoServers({ active: HOME });
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    useConnection.setState((st) => ({
      servers: { ...st.servers, [HOME]: { ...st.servers[HOME], urls: [HOME_URL, ALT] } },
    }));
    delete net[HOME_URL];
    net[ALT] = { serverId: HOME, token: "home-tok" };
    await expect(useConnection.getState().recheck()).resolves.toBe(true);
    expect(useConnection.getState().baseUrl).toBe(ALT);
    expect(useConnection.getState().servers[HOME].urls).toEqual([ALT, HOME_URL]);
  });

  it("全アドレスが応答しないとき、recheck は 1 回のタイムアウト（6 秒）程度で失敗する", async () => {
    seedTwoServers({ active: HOME });
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    useConnection.setState((st) => ({
      servers: { ...st.servers, [HOME]: { ...st.servers[HOME], urls: [HOME_URL, ALT] } },
    }));
    net[ALT] = { serverId: HOME, token: "home-tok" };
    const releases = [gate(HOME_URL), gate(ALT)];
    try {
      const t0 = Date.now();
      await expect(useConnection.getState().recheck()).resolves.toBe(false);
      const elapsed = Date.now() - t0;
      expect(elapsed).toBeGreaterThanOrEqual(5500);
      expect(elapsed).toBeLessThan(9000); // 今の URL を別に確かめてから全アドレスを確かめると 12 秒
      expect(useConnection.getState().status).toBe("error");
    } finally {
      releases.forEach((r) => r());
    }
  }, 20000);

  it("recheck は今の URL が既知のアドレスに無くても、それも確かめる", async () => {
    seedTwoServers({ active: HOME });
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    // 今の URL（HOME_URL）が一覧から外れている（忘れさせた等）。
    useConnection.setState((st) => ({
      servers: { ...st.servers, [HOME]: { ...st.servers[HOME], baseUrl: ALT, urls: [ALT] } },
    }));
    await expect(useConnection.getState().recheck()).resolves.toBe(true);
    expect(useConnection.getState().baseUrl).toBe(HOME_URL);
  });

  it("recheck で今の URL が 401 でも、別のアドレスで通ればそちらでつながる", async () => {
    seedTwoServers({ active: HOME });
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    useConnection.setState((st) => ({
      servers: { ...st.servers, [HOME]: { ...st.servers[HOME], urls: [HOME_URL, ALT] } },
    }));
    net[HOME_URL] = { serverId: CCC, token: "x" };
    net[ALT] = { serverId: HOME, token: "home-tok" };
    await expect(useConnection.getState().recheck()).resolves.toBe(true);
    expect(useConnection.getState().baseUrl).toBe(ALT);
  });

  it("API の 401 が別のサーバーの serverId を名乗れば、失効扱いにせず他のアドレスで確かめ直す", async () => {
    seedTwoServers({ active: HOME });
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    useConnection.setState((st) => ({
      servers: { ...st.servers, [HOME]: { ...st.servers[HOME], urls: [HOME_URL, ALT] } },
    }));
    net[HOME_URL] = { serverId: CCC, token: "x", idOn401: true };
    net[ALT] = { serverId: HOME, token: "home-tok" };
    useConnection.getState().reportError(new ApiError(401, "unauthorized", false, CCC));
    expect(useConnection.getState().errorKind).not.toBe("unauthorized");
    await until(() => useConnection.getState().baseUrl === ALT, "recheck via other url");
    expect(useConnection.getState().status).toBe("connected");
  });

  it("API の 401 がこのサーバーの serverId（または無し）なら、これまでどおりトークン失効", async () => {
    seedTwoServers({ active: HOME });
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    useConnection.getState().reportError(new ApiError(401, "unauthorized", false, HOME));
    expect(useConnection.getState()).toMatchObject({ status: "error", errorKind: "unauthorized" });
  });
});

describe("キューがあるときは自動で別サーバーへ移らない", () => {
  it("一時停止中（キューあり）の failover は別サーバーへ移らない", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate();
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    usePlayer.setState({ isPlaying: false, queue: [makeTrack(1) as Track] });
    await expect(useConnection.getState().failover()).resolves.toBe(false);
    expect(useConnection.getState().activeServerId).toBe(HOME);
    expect(usePlayer.getState().queue).toHaveLength(1);
  });

  it("一時停止中（キューあり）は起動時の自動選択もしない", async () => {
    seedTwoServers();
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    usePlayer.setState({ isPlaying: false, queue: [makeTrack(1) as Track] });
    await useConnection.getState().hydrate();
    expect(useConnection.getState().activeServerId).toBe(HOME);
    expect(useConnection.getState().status).toBe("error");
  });

  it("キューがあってもアクティブ自身の代替 URL へは復帰する（キューは残る）", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate();
    usePlayer.setState({ isPlaying: true, queue: [makeTrack(1) as Track] });
    net["http://10.0.0.9:8787"] = { serverId: HOME, token: "home-tok" };
    net[PORTABLE_URL] = { serverId: PORTABLE, token: "portable-tok" };
    useConnection.setState({ discovered: [{ baseUrl: "http://10.0.0.9:8787", serverId: HOME, serverName: null, name: null }] });
    await expect(useConnection.getState().failover()).resolves.toBe(true);
    const st = useConnection.getState();
    expect(st.activeServerId).toBe(HOME);
    expect(st.baseUrl).toBe("http://10.0.0.9:8787");
    expect(usePlayer.getState().queue).toHaveLength(1);
  });

  it("mDNS の発見で（オフライン中なら）自動で failover する", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate();
    net["http://10.0.0.9:8787"] = { serverId: HOME, token: "home-tok" };
    useConnection.getState().reportDiscovered([{ host: "10.0.0.9", port: 8787, serverId: HOME }]);
    await until(() => useConnection.getState().status === "connected", "connected");
    expect(useConnection.getState().baseUrl).toBe("http://10.0.0.9:8787");
  });

  it("未登録の serverId を出す候補にはトークンを送らない", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate();
    net["http://10.0.0.8:8787"] = { serverId: "EEEEEEEEEEEEEEEE", token: "home-tok" };
    fetchMock.mockClear();
    useConnection.getState().reportDiscovered([{ host: "10.0.0.8", port: 8787, serverId: "EEEEEEEEEEEEEEEE" }]);
    await useConnection.getState().failover();
    const called = fetchMock.mock.calls.map((c) => new URL(c[0] as string).origin);
    expect(called).not.toContain("http://10.0.0.8:8787");
  });
});

describe("名前の変更", () => {
  it("サーバー名と同じ（変更なしで保存）なら別名にせず、既存の別名も外す", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok", name: "Studio" };
    await useConnection.getState().hydrate();
    expect(useConnection.getState().servers[HOME].name).toBe("Studio");
    await useConnection.getState().renameServer(HOME, "Studio");
    expect(useConnection.getState().servers[HOME].alias).toBeNull();
    await useConnection.getState().renameServer(HOME, "リビング");
    expect(useConnection.getState().servers[HOME].alias).toBe("リビング");
    await useConnection.getState().renameServer(HOME, " Studio ");
    expect(useConnection.getState().servers[HOME].alias).toBeNull();
    expect(registry().servers.find((e) => e.id === HOME)?.alias).toBeNull();
  });
});

describe("登録の削除の通知", () => {
  it("removeServer は onServerRemoved に通知し、移行元なら legacyServerId を外す", async () => {
    seedTwoServers();
    const reg = registry();
    kv.set(SERVERS_STORE_KEYS.servers, JSON.stringify({ ...reg, legacyServerId: PORTABLE }));
    await useConnection.getState().hydrate();
    const removed = jest.fn();
    const off = onServerRemoved(removed);
    await useConnection.getState().removeServer(PORTABLE);
    expect(removed).toHaveBeenCalledWith(PORTABLE, true);
    expect(useConnection.getState().legacyServerId).toBeNull();
    expect(registry().legacyServerId).toBeNull();
    await useConnection.getState().removeServer(HOME);
    expect(removed).toHaveBeenLastCalledWith(HOME, false);
    off();
  });

  it("一覧から消す disconnect は通知し、一覧に残す disconnect は通知しない", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    const removed = jest.fn();
    const off = onServerRemoved(removed);
    await useConnection.getState().disconnect({ keepUrl: true, keepToken: true });
    expect(removed).not.toHaveBeenCalled();
    await useConnection.getState().switchServer(HOME);
    await useConnection.getState().disconnect();
    expect(removed).toHaveBeenCalledWith(HOME, false);
    off();
  });
});

describe("移行時刻（旧ダウンロードの判定用）", () => {
  it("旧形式から移行したら移行時刻を保存し、再起動後も読み戻す", async () => {
    installFakeSecureStore({ "crateforge.baseUrl": HOME_URL, "crateforge.token": "tok" });
    await useConnection.getState().hydrate();
    const cutoff = getLegacyCutoff();
    expect(typeof cutoff).toBe("number");
    expect(JSON.parse(kv.get(SERVERS_STORE_KEYS.servers) ?? "{}").migratedAt).toBe(cutoff);
    const saved = new Map(kv);
    resetConnection();
    installFakeSecureStore(Object.fromEntries(saved));
    await useConnection.getState().hydrate();
    expect(getLegacyCutoff()).toBe(cutoff);
  });

  it("移行時刻の無い登録情報では区別しない（null）", async () => {
    seedTwoServers();
    await useConnection.getState().hydrate();
    expect(getLegacyCutoff()).toBeNull();
  });
});

describe("合成 id のダウンロードの付け替え", () => {
  it("合成 id で記録したダウンロードは、本物の serverId が分かったらその id に付け替える", async () => {
    installFakeSecureStore({ "crateforge.baseUrl": HOME_URL, "crateforge.token": "tok" });
    const synth = syntheticServerId(HOME_URL);
    await useConnection.getState().hydrate(); // オフライン: 合成 id のまま
    useDownloads.setState({
      entries: {
        5: {
          trackId: 5,
          track: makeTrack(5) as Track,
          localUri: `file:///mock/document/downloads/${synth}/5.aac`,
          quality: "aac192",
          bytes: 1,
          createdAt: Date.now(),
          serverId: synth,
        },
      },
    });
    net[HOME_URL] = { serverId: HOME, token: "tok" };
    await expect(useConnection.getState().recheck()).resolves.toBe(true);
    expect(useDownloads.getState().entries[5]?.serverId).toBe(HOME);
  });
});

describe("ペアリングし直しの候補（近くのサーバー）", () => {
  const servers = {
    [HOME]: entry(HOME, HOME_URL),
    [PORTABLE]: entry(PORTABLE, PORTABLE_URL, { hasToken: false }),
  };
  const found: DiscoveredCandidate[] = [
    { baseUrl: "http://10.0.0.5:8787", serverId: HOME, serverName: null, name: null },
    { baseUrl: PORTABLE_URL, serverId: null, serverName: null, name: null },
    { baseUrl: "http://10.0.0.9:8787", serverId: "CCCCCCCCCCCCCCCC", serverName: null, name: null },
  ];

  it("registeredIdFor は matchDiscovered と同じ規則で登録 id を返す", () => {
    expect(registeredIdFor(servers, found[0])).toBe(HOME);
    expect(registeredIdFor(servers, found[1])).toBe(PORTABLE);
    expect(registeredIdFor(servers, found[2])).toBeNull();
  });

  it("未登録に加え、指定した登録済みサーバーも registeredId 付きで出す", () => {
    expect(pairingCandidates(servers, found, () => false).map((c) => c.registeredId)).toEqual([null]);
    const all = pairingCandidates(servers, found, () => true);
    expect(all.map((c) => c.registeredId)).toEqual([HOME, PORTABLE, null]);
  });

  it("serverNeedsPairing: トークン無し、またはアクティブが 401", () => {
    const conn = { activeServerId: HOME, status: "connected", errorKind: null };
    expect(serverNeedsPairing(servers[HOME], conn)).toBe(false);
    expect(serverNeedsPairing(servers[PORTABLE], conn)).toBe(true);
    expect(serverNeedsPairing(servers[HOME], { ...conn, status: "error", errorKind: "unauthorized" })).toBe(true);
    expect(serverNeedsPairing(servers[HOME], { ...conn, status: "error", errorKind: "network" })).toBe(false);
  });

  it("登録済みサーバーをペアリングし直す（connect）と同じエントリのトークンを更新する（重複登録しない）", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "rotated" };
    await useConnection.getState().hydrate();
    expect(useConnection.getState().errorKind).toBe("unauthorized");
    // 近くのサーバーから選んでペアリング → 承認で受け取ったトークンで connect。
    await expect(useConnection.getState().connect(HOME_URL, "rotated")).resolves.toBe(true);
    const st = useConnection.getState();
    expect(Object.keys(st.servers).sort()).toEqual([HOME, PORTABLE].sort());
    expect(st.activeServerId).toBe(HOME);
    expect(kv.get(serverTokenKey(HOME))).toBe("rotated");
    expect(kv.get(serverTokenKey(PORTABLE))).toBe("portable-tok");
  });
});

describe("削除したサーバーのキュー", () => {
  async function connectedHomeWithQueue() {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    usePlayer.setState({ queue: [makeTrack(1) as Track] });
  }

  it("アクティブ（キューの持ち主）を removeServer したらキューを消す", async () => {
    await connectedHomeWithQueue();
    await useConnection.getState().removeServer(HOME);
    expect(usePlayer.getState().queue).toHaveLength(0);
  });

  it("一覧から消す disconnect でもキューを消し、一覧に残す disconnect では残す", async () => {
    await connectedHomeWithQueue();
    await useConnection.getState().disconnect({ keepUrl: true, keepToken: true });
    expect(usePlayer.getState().queue).toHaveLength(1);
    await useConnection.getState().switchServer(HOME);
    await useConnection.getState().disconnect();
    expect(usePlayer.getState().queue).toHaveLength(0);
  });

  it("キューの持ち主でないサーバーを消してもキューは残す", async () => {
    await connectedHomeWithQueue();
    await useConnection.getState().removeServer(PORTABLE);
    expect(usePlayer.getState().queue).toHaveLength(1);
  });
});

describe("近くのサーバーからのペアリングし直し（addServer）", () => {
  it("トークン不一致のアクティブを addServer でペアリングし直すと、同じエントリのトークンを更新して接続済みになる", async () => {
    seedTwoServers();
    net[HOME_URL] = { serverId: HOME, token: "rotated" };
    await useConnection.getState().hydrate();
    expect(useConnection.getState().errorKind).toBe("unauthorized");
    await expect(useConnection.getState().addServer(HOME_URL, "rotated")).resolves.toEqual({ ok: true });
    const st = useConnection.getState();
    expect(Object.keys(st.servers).sort()).toEqual([HOME, PORTABLE].sort());
    expect(st.status).toBe("connected");
    expect(st.activeServerId).toBe(HOME);
    expect(st.client?.token).toBe("rotated");
    expect(kv.get(serverTokenKey(HOME))).toBe("rotated");
  });

  it("合成 id で登録した旧サーバーが serverId を出すようになってから addServer しても、重複登録せず付け替える", async () => {
    const OLD_URL = "http://10.0.0.3:8787";
    const synth = syntheticServerId(OLD_URL);
    seedTwoServers();
    const reg = registry();
    kv.set(
      SERVERS_STORE_KEYS.servers,
      JSON.stringify({ ...reg, servers: [...reg.servers, entry(synth, OLD_URL, { hasToken: false })] }),
    );
    net[HOME_URL] = { serverId: HOME, token: "home-tok" };
    await useConnection.getState().hydrate();
    net[OLD_URL] = { serverId: "CCCCCCCCCCCCCCCC", token: "paired" };
    await expect(useConnection.getState().addServer(OLD_URL, "paired")).resolves.toEqual({ ok: true });
    const ids = Object.keys(useConnection.getState().servers).sort();
    expect(ids).toEqual([HOME, PORTABLE, "CCCCCCCCCCCCCCCC"].sort());
    expect(registry().servers.some((e) => e.id === synth)).toBe(false);
  });
});
