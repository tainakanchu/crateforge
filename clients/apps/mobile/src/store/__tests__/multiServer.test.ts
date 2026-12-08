// 複数サーバー対応（#92）の接続ストア:
// 旧形式からの移行・切替（ペアリング不要）・自動選択/フェイルオーバー・トークンの分離・
// 同じ serverId の IP 変化・mDNS 突き合わせ・アクティブ切替の通知。

import * as SecureStore from "expo-secure-store";

import {
  getDataOwnerId,
  matchDiscovered,
  onActiveServerChange,
  onServerIdRemap,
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
}
let net: Record<string, FakeServer>;
const fetchMock = jest.fn(async (url: string, init?: RequestInit) => {
  const u = new URL(url);
  const srv = net[u.origin];
  if (!srv) throw new TypeError("Network request failed");
  const sent = (init?.headers as Record<string, string> | undefined)?.["X-API-Token"] ?? null;
  const status = srv.token !== undefined && sent !== srv.token ? 401 : 200;
  const body =
    status === 401
      ? { error: "unauthorized" }
      : { name: srv.name ?? "crateforge", version: "1", trackCount: 1, ...(srv.serverId ? { serverId: srv.serverId } : {}) };
  return {
    ok: status === 200,
    status,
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

beforeEach(() => {
  jest.clearAllMocks();
  resetTestState();
  resetConnection();
  net = {};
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
