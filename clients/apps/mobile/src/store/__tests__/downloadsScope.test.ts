// 複数サーバー対応（#92）のダウンロード: アクティブサーバー分だけを見せ、index.json には全サーバー分を残す。
// - 切替で entries / playlists が入れ替わる
// - 同じ trackId が別サーバーで衝突しない（保存先・記録とも）
// - serverId の無い旧データは移行元サーバーに採用する
// - pin 同期が別サーバーのプレイリストと混ざらない

import { File } from "expo-file-system";
import * as SecureStore from "expo-secure-store";

import {
  ApiClient,
  SERVERS_STORE_KEYS,
  serverTokenKey,
  useConnection,
  useDownloads,
  useSettings,
  type DownloadEntry,
  type DownloadedPlaylist,
  type ServerEntry,
  type Track,
} from "@crateforge/core";
import { resetTestState, setTestConnection } from "@/test-utils";
import { usePendingEdits } from "@/store/pendingEdits";
import { makeTrack } from "@/playback/__fixtures__/fakeNativeBridge";

const HOME = "AAAAAAAAAAAAAAAA";
const PORTABLE = "BBBBBBBBBBBBBBBB";

const downloadFileAsync = File.downloadFileAsync as jest.Mock;

// --- index.json / playlists.json の疑似ファイル（名前 → 内容）---
const files = new Map<string, string>();
const fileName = (uri: string) =>
  uri.endsWith("index.json") ? "index.json" : uri.endsWith("playlists.json") ? "playlists.json" : null;
type MockFileThis = { uri: string; _exists?: boolean };
const proto = File.prototype as unknown as Record<string, unknown>;

beforeAll(() => {
  // MockFile は constructor で exists を代入するので、prototype の accessor で受けて疑似ファイルを反映する。
  Object.defineProperty(proto, "exists", {
    configurable: true,
    get(this: MockFileThis) {
      const n = fileName(this.uri);
      return n ? files.has(n) : !!this._exists;
    },
    set(this: MockFileThis, v: boolean) {
      this._exists = v;
    },
  });
});
afterAll(() => {
  delete proto.exists;
});

let textSpy: jest.SpyInstance;
let writeSpy: jest.SpyInstance;

function server(id: string, baseUrl: string): ServerEntry {
  return { id, name: null, alias: null, baseUrl, hasToken: true, lastConnectedAt: 1, addedAt: 1 };
}
const SERVERS = {
  [HOME]: server(HOME, "http://10.0.0.1:8787"),
  [PORTABLE]: server(PORTABLE, "http://10.0.0.2:8787"),
};

/** アクティブサーバーを切り替える（接続ストアの変化に downloads が追従する）。 */
function activate(id: string | null, legacyServerId: string | null = HOME) {
  useConnection.setState({ servers: SERVERS, activeServerId: id, legacyServerId, serverId: id });
}

function dlEntry(trackId: number, serverId?: string): DownloadEntry {
  const e: DownloadEntry = {
    trackId,
    track: makeTrack(trackId) as Track,
    localUri: `file:///mock/document/downloads/${serverId ? `${serverId}/` : ""}${trackId}.aac`,
    quality: "aac192",
    bytes: 10,
    createdAt: 1,
  };
  if (serverId) e.serverId = serverId;
  return e;
}

function playlist(playlistId: number, trackIds: number[], serverId?: string, pinned = true): DownloadedPlaylist {
  const p: DownloadedPlaylist = { playlistId, name: `P${playlistId}`, trackIds, createdAt: 1, pinned };
  if (serverId) p.serverId = serverId;
  return p;
}

const savedIndex = (): DownloadEntry[] => JSON.parse(files.get("index.json") ?? "[]");
const savedPlaylists = (): DownloadedPlaylist[] => JSON.parse(files.get("playlists.json") ?? "[]");

beforeEach(() => {
  jest.clearAllMocks();
  resetTestState();
  files.clear();
  useSettings.setState({ downloadQuality: "aac192" });
  textSpy = jest.spyOn(File.prototype, "text").mockImplementation(function (this: MockFileThis) {
    return Promise.resolve(files.get(fileName(this.uri) ?? "") ?? "");
  });
  writeSpy = jest.spyOn(File.prototype, "write").mockImplementation(function (this: MockFileThis, c: unknown) {
    const n = fileName(this.uri);
    if (n) files.set(n, String(c));
  });
});

afterEach(() => {
  textSpy.mockRestore();
  writeSpy.mockRestore();
  (SecureStore.getItemAsync as jest.Mock).mockImplementation(async () => null);
});

describe("サーバーごとのスコープ", () => {
  beforeEach(async () => {
    files.set("index.json", JSON.stringify([dlEntry(1, HOME), dlEntry(1, PORTABLE), dlEntry(2)]));
    files.set("playlists.json", JSON.stringify([playlist(10, [1], HOME), playlist(10, [1], PORTABLE)]));
    await useDownloads.getState().hydrate();
  });

  it("切替で entries / playlists が入れ替わり、index.json には両方残る", () => {
    activate(HOME);
    let st = useDownloads.getState();
    expect(Object.keys(st.entries).sort()).toEqual(["1", "2"]);
    expect(st.entries[1].serverId).toBe(HOME);
    expect(st.playlists[10].serverId).toBe(HOME);

    activate(PORTABLE);
    st = useDownloads.getState();
    expect(Object.keys(st.entries)).toEqual(["1"]);
    expect(st.entries[1].serverId).toBe(PORTABLE);
    expect(st.playlists[10].serverId).toBe(PORTABLE);
    expect(st.count()).toBe(1);

    // 永続化は全サーバー分（採用で書き出し済み）。
    expect(savedIndex()).toHaveLength(3);
    expect(savedPlaylists()).toHaveLength(2);
  });

  it("serverId の無い旧データは移行元サーバーに採用して serverId を書き込む", () => {
    activate(HOME);
    expect(useDownloads.getState().entries[2].serverId).toBe(HOME);
    expect(savedIndex().find((e) => e.trackId === 2)?.serverId).toBe(HOME);
  });

  it("移行元でないサーバーには採用しない（見せもしない）", () => {
    activate(PORTABLE);
    expect(useDownloads.getState().entries[2]).toBeUndefined();
    expect(savedIndex().find((e) => e.trackId === 2)?.serverId).toBeUndefined();
    activate(HOME);
    expect(useDownloads.getState().entries[2].serverId).toBe(HOME);
  });

  it("切断（アクティブ無し）では直前のサーバーの分を見せ続ける", () => {
    activate(PORTABLE);
    activate(null);
    expect(useDownloads.getState().entries[1].serverId).toBe(PORTABLE);
  });

  it("削除はそのサーバーの分だけ（他サーバーの同じ trackId は残る）", async () => {
    activate(HOME);
    await useDownloads.getState().removeDownload(1);
    expect(useDownloads.getState().entries[1]).toBeUndefined();
    const saved = savedIndex();
    expect(saved.some((e) => e.trackId === 1 && e.serverId === PORTABLE)).toBe(true);
    expect(saved.some((e) => e.trackId === 1 && e.serverId === HOME)).toBe(false);
  });
});

it("合成 id（serverId を返さない/まだ分からない）サーバーでは、登録外の serverId の記録も見せる", async () => {
  // 旧形式から移行した直後にオフラインで起動した場合など。
  files.set("index.json", JSON.stringify([dlEntry(1, "CCCCCCCCCCCCCCCC"), dlEntry(2, HOME), dlEntry(3)]));
  await useDownloads.getState().hydrate();
  const synth = "url-0badc0de";
  useConnection.setState({
    servers: { ...SERVERS, [synth]: server(synth, "http://10.0.0.3:8787") },
    activeServerId: synth,
    legacyServerId: synth,
  });
  expect(Object.keys(useDownloads.getState().entries).sort()).toEqual(["1", "3"]);
});

describe("同じ trackId が衝突しない", () => {
  it("保存先はサーバーごとのディレクトリで、切替後も別の曲として DL・記録する", async () => {
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    useConnection.setState({ servers: SERVERS });
    await useDownloads.getState().downloadTrack(makeTrack(5) as Track);
    expect(String(downloadFileAsync.mock.calls[0][1].uri)).toContain(`/${HOME}/5.`);

    setTestConnection({ baseUrl: "http://10.0.0.2:8787", serverId: PORTABLE });
    expect(useDownloads.getState().isDownloaded(5)).toBe(false);
    await useDownloads.getState().downloadTrack(makeTrack(5) as Track);
    const audio = downloadFileAsync.mock.calls.filter((c) => !String(c[0]).includes("/artwork"));
    expect(audio).toHaveLength(2);
    expect(String(audio[1][1].uri)).toContain(`/${PORTABLE}/5.`);
    expect(useDownloads.getState().entries[5].serverId).toBe(PORTABLE);

    const saved = savedIndex().filter((e) => e.trackId === 5);
    expect(saved.map((e) => e.serverId).sort()).toEqual([HOME, PORTABLE].sort());

    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    expect(useDownloads.getState().entries[5].serverId).toBe(HOME);
  });

  it("DL 中にサーバーが切り替わったら、終わった記録は元のサーバー側に入る", async () => {
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    useConnection.setState({ servers: SERVERS });
    let finish: () => void = () => undefined;
    downloadFileAsync.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = () => resolve({ uri: "file:///mock/downloaded", size: 1, exists: true });
        }),
    );
    const p = useDownloads.getState().downloadTrack(makeTrack(7) as Track);
    await Promise.resolve();
    setTestConnection({ baseUrl: "http://10.0.0.2:8787", serverId: PORTABLE });
    finish();
    await p;
    expect(useDownloads.getState().entries[7]).toBeUndefined();
    expect(savedIndex().find((e) => e.trackId === 7)?.serverId).toBe(HOME);
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    expect(useDownloads.getState().entries[7].serverId).toBe(HOME);
  });
});

describe("pin 同期が別サーバーと混ざらない", () => {
  it("取得中に切り替わったら前のサーバーのメンバーを書き込まず、切替後の同期は相乗りしない", async () => {
    files.set("playlists.json", JSON.stringify([playlist(10, [1], HOME), playlist(10, [2], PORTABLE)]));
    files.set("index.json", JSON.stringify([dlEntry(1, HOME), dlEntry(2, PORTABLE)]));
    await useDownloads.getState().hydrate();
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    useConnection.setState({ servers: SERVERS });

    let resolveHome: (t: Track[]) => void = () => undefined;
    const fetchHome = jest.fn(() => new Promise<Track[]>((r) => (resolveHome = r)));
    const homeSync = useDownloads.getState().syncPinnedPlaylists(fetchHome);

    setTestConnection({ baseUrl: "http://10.0.0.2:8787", serverId: PORTABLE });
    const fetchPortable = jest.fn(async () => [makeTrack(2) as Track]);
    await useDownloads.getState().syncPinnedPlaylists(fetchPortable);
    expect(fetchPortable).toHaveBeenCalledWith(10);

    resolveHome([makeTrack(99) as Track]);
    await homeSync;
    expect(useDownloads.getState().playlists[10]).toMatchObject({ serverId: PORTABLE, trackIds: [2] });
    const saved = savedPlaylists();
    expect(saved.find((p) => p.serverId === HOME)?.trackIds).toEqual([1]);
    expect(saved.find((p) => p.serverId === PORTABLE)?.trackIds).toEqual([2]);
    // 母艦の曲 1 は消されていない。
    expect(savedIndex().some((e) => e.trackId === 1 && e.serverId === HOME)).toBe(true);
  });
});

/** 音源の DL 呼び出し（アート以外）。 */
const audioCalls = () => downloadFileAsync.mock.calls.filter((c) => !String(c[0]).includes("/artwork"));

/** 次の音源 DL を止める。戻り値で終わらせる。 */
function holdNextDownload(): () => void {
  let finish: () => void = () => undefined;
  downloadFileAsync.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = () => resolve({ uri: "file:///mock/downloaded", size: 1, exists: true });
      }),
  );
  return () => finish();
}

async function until(cond: () => boolean, label = "condition"): Promise<void> {
  for (let i = 0; i < 200; i++) {
    if (cond()) return;
    await new Promise((r) => setTimeout(r, 5));
  }
  throw new Error(`timed out waiting for ${label}`);
}

describe("一括 DL はサーバーが変わったら止まる", () => {
  beforeEach(() => {
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    useConnection.setState({ servers: SERVERS });
  });

  it("downloadMany: 切替後は残りの曲を新しいサーバーから取らない", async () => {
    const finish = holdNextDownload();
    const p = useDownloads.getState().downloadMany([5, 6, 7].map((n) => makeTrack(n) as Track));
    await until(() => audioCalls().length === 1, "first download");
    setTestConnection({ baseUrl: "http://10.0.0.2:8787", serverId: PORTABLE });
    finish();
    await p;
    expect(audioCalls()).toHaveLength(1);
    expect(useDownloads.getState().entries).toEqual({});
    expect(savedIndex().map((e) => `${e.trackId}@${e.serverId}`)).toEqual([`5@${HOME}`]);
  });

  it("downloadPlaylist: 切替後は残りの曲を取らない", async () => {
    const finish = holdNextDownload();
    const p = useDownloads
      .getState()
      .downloadPlaylist(10, "P", [5, 6].map((n) => makeTrack(n) as Track));
    await until(() => audioCalls().length === 1, "first download");
    setTestConnection({ baseUrl: "http://10.0.0.2:8787", serverId: PORTABLE });
    finish();
    await p;
    expect(audioCalls()).toHaveLength(1);
  });

  it("downloadAlbum: 曲一覧の取得中に切り替わったら何も取らない", async () => {
    let resolveList: (t: Track[]) => void = () => undefined;
    const spy = jest
      .spyOn(ApiClient.prototype, "listTracks")
      .mockImplementation(() => new Promise<Track[]>((r) => (resolveList = r)));
    const p = useDownloads.getState().downloadAlbum("A");
    await until(() => spy.mock.calls.length === 1, "listTracks");
    setTestConnection({ baseUrl: "http://10.0.0.2:8787", serverId: PORTABLE });
    resolveList([{ ...(makeTrack(5) as Track), album: "A" }]);
    await p;
    expect(audioCalls()).toHaveLength(0);
    spy.mockRestore();
  });

  it("retryFailed: 切替後は残りを再試行しない", async () => {
    const tracks = [5, 6].map((n) => makeTrack(n) as Track);
    useDownloads.setState({
      failed: Object.fromEntries(
        tracks.map((t) => [t.trackId, { trackId: t.trackId, label: "x", message: "x", at: 1, track: t }]),
      ),
    });
    const finish = holdNextDownload();
    const p = useDownloads.getState().retryFailed();
    await until(() => audioCalls().length === 1, "first download");
    setTestConnection({ baseUrl: "http://10.0.0.2:8787", serverId: PORTABLE });
    finish();
    await p;
    expect(audioCalls()).toHaveLength(1);
  });

  it("pin 同期: メンバーの DL 中に切り替わったら残りを取らず、外れた曲も消さない", async () => {
    files.set("playlists.json", JSON.stringify([playlist(10, [1], HOME)]));
    files.set("index.json", JSON.stringify([dlEntry(1, HOME)]));
    await useDownloads.getState().hydrate();
    const finish = holdNextDownload();
    const p = useDownloads.getState().syncPinnedPlaylists(async () => [5, 6].map((n) => makeTrack(n) as Track));
    await until(() => audioCalls().length === 1, "first download");
    setTestConnection({ baseUrl: "http://10.0.0.2:8787", serverId: PORTABLE });
    finish();
    await p;
    expect(audioCalls()).toHaveLength(1);
    expect(savedIndex().some((e) => e.trackId === 1 && e.serverId === HOME)).toBe(true);
  });

  it("同じサーバーのままなら最後まで取る", async () => {
    await useDownloads.getState().downloadMany([5, 6, 7].map((n) => makeTrack(n) as Track));
    expect(audioCalls()).toHaveLength(3);
    expect(Object.keys(useDownloads.getState().entries).sort()).toEqual(["5", "6", "7"]);
  });
});

/** SecureStore に 2 台の登録情報を入れる（アクティブ無し＝切断して一覧に残した状態）。 */
function seedRegistry(extra: Record<string, unknown> = {}, active: string | null = null) {
  const kv = new Map<string, string>([
    [
      SERVERS_STORE_KEYS.servers,
      JSON.stringify({
        v: 1,
        servers: [SERVERS[HOME], SERVERS[PORTABLE]],
        lastServerId: HOME,
        legacyServerId: null,
        pendingBaseUrl: null,
        ...extra,
      }),
    ],
    [serverTokenKey(HOME), "home-tok"],
    [serverTokenKey(PORTABLE), "portable-tok"],
  ]);
  if (active) kv.set(SERVERS_STORE_KEYS.activeServerId, active);
  (SecureStore.getItemAsync as jest.Mock).mockImplementation(async (k: string) => kv.get(k) ?? null);
}

describe("切断状態で再起動したとき", () => {
  beforeEach(() => {
    files.set("index.json", JSON.stringify([dlEntry(1, HOME), dlEntry(3, PORTABLE)]));
    seedRegistry();
  });

  it("直前のサーバー（lastServerId）の分だけを見せる（downloads → connection の順）", async () => {
    await useDownloads.getState().hydrate();
    await useConnection.getState().hydrate();
    expect(useConnection.getState().activeServerId).toBeNull();
    expect(Object.keys(useDownloads.getState().entries)).toEqual(["1"]);
    expect(useDownloads.getState().otherServers).toEqual({ count: 1, bytes: 10, playlists: 0 });
  });

  it("connection → downloads の順でも同じ", async () => {
    await useConnection.getState().hydrate();
    await useDownloads.getState().hydrate();
    expect(Object.keys(useDownloads.getState().entries)).toEqual(["1"]);
  });

  it("オフライン編集はその曲のダウンロードを記録したサーバーのものとして積む", async () => {
    await useDownloads.getState().hydrate();
    await useConnection.getState().hydrate();
    // 見えている曲 1 は HOME の分。
    usePendingEdits.getState().enqueue({ kind: "rating", trackId: 1, rating: 80, baseRating: null });
    // 他サーバーの記録が見えている（スコープ外の記録が混ざった）場合も、その記録のサーバーへ。
    useDownloads.setState({ entries: { ...useDownloads.getState().entries, 3: dlEntry(3, PORTABLE) } });
    usePendingEdits.getState().enqueue({ kind: "rating", trackId: 3, rating: 60, baseRating: null });
    // 記録の無い曲は直前のサーバー。
    usePendingEdits.getState().enqueue({ kind: "rating", trackId: 9, rating: 20, baseRating: null });
    const owners = Object.fromEntries(usePendingEdits.getState().ops.map((o) => [o.trackId, o.serverId]));
    expect(owners).toEqual({ 1: HOME, 3: PORTABLE, 9: HOME });
  });
});

describe("serverId を返さない旧サーバー（合成 id）からの DL", () => {
  const synth = "url-0badc0de";
  function activateSynthetic() {
    setTestConnection({ baseUrl: "http://10.0.0.3:8787" });
    useConnection.setState({
      servers: { ...SERVERS, [synth]: server(synth, "http://10.0.0.3:8787") },
      activeServerId: synth,
      serverId: null,
      legacyServerId: null,
    });
  }

  it("合成 id で記録し、別サーバーに切り替えても採用されない", async () => {
    activateSynthetic();
    await useDownloads.getState().downloadTrack(makeTrack(5) as Track);
    expect(useDownloads.getState().entries[5].serverId).toBe(synth);
    expect(String(audioCalls()[0][1].uri)).toContain(`/${synth}/5.`);

    useConnection.setState({ activeServerId: PORTABLE, serverId: PORTABLE, legacyServerId: null });
    expect(useDownloads.getState().entries[5]).toBeUndefined();
    expect(savedIndex().find((e) => e.trackId === 5)?.serverId).toBe(synth);

    useConnection.setState({ activeServerId: synth, serverId: null });
    expect(useDownloads.getState().entries[5].serverId).toBe(synth);
  });

  it("合成 id の別の旧サーバーの記録は見せない", async () => {
    const other = "url-12345678";
    files.set("index.json", JSON.stringify([dlEntry(5, other), dlEntry(6, synth)]));
    await useDownloads.getState().hydrate();
    activateSynthetic();
    useConnection.setState({
      servers: { ...useConnection.getState().servers, [other]: server(other, "http://10.0.0.4:8787") },
    });
    expect(Object.keys(useDownloads.getState().entries)).toEqual(["6"]);
  });

  it("移行時刻より後に作られた serverId 無しの記録は旧データとして採用しない", async () => {
    seedRegistry({ migratedAt: 1000, legacyServerId: HOME }, HOME);
    const fresh = { ...dlEntry(3), createdAt: 5000 };
    files.set("index.json", JSON.stringify([dlEntry(2), fresh]));
    await useDownloads.getState().hydrate();
    await useConnection.getState().hydrate(); // HOME は不達（オフライン）だがアクティブ
    expect(useConnection.getState().activeServerId).toBe(HOME);
    const saved = savedIndex();
    expect(saved.find((e) => e.trackId === 2)?.serverId).toBe(HOME);
    expect(saved.find((e) => e.trackId === 3)?.serverId).toBeUndefined();
  });
});

describe("削除したサーバーのダウンロード", () => {
  let deleteSpy: jest.SpyInstance;
  const deleted: string[] = [];
  beforeEach(async () => {
    deleted.length = 0;
    deleteSpy = jest.spyOn(File.prototype, "delete").mockImplementation(function (this: MockFileThis) {
      deleted.push(this.uri);
    });
    files.set("index.json", JSON.stringify([dlEntry(1, HOME), dlEntry(2, PORTABLE), dlEntry(3, PORTABLE)]));
    files.set("playlists.json", JSON.stringify([playlist(10, [2], PORTABLE)]));
    await useDownloads.getState().hydrate();
    activate(HOME);
  });
  afterEach(() => deleteSpy.mockRestore());

  it("他サーバーの分の件数・容量を出す", () => {
    expect(useDownloads.getState().otherServers).toEqual({ count: 2, bytes: 20, playlists: 1 });
    expect(useDownloads.getState().serverBytes(PORTABLE)).toBe(20);
    expect(useDownloads.getState().serverBytes(HOME)).toBe(10);
  });

  it("removeServer でそのサーバーの記録とファイルを消す（他は残る）", async () => {
    await useConnection.getState().removeServer(PORTABLE);
    expect(savedIndex().map((e) => `${e.trackId}@${e.serverId}`)).toEqual([`1@${HOME}`]);
    expect(savedPlaylists()).toEqual([]);
    expect(deleted.sort()).toEqual([dlEntry(2, PORTABLE).localUri, dlEntry(3, PORTABLE).localUri].sort());
    expect(useDownloads.getState().otherServers).toEqual({ count: 0, bytes: 0, playlists: 0 });
    expect(useDownloads.getState().entries[1]).toBeDefined();
  });

  it("clearOtherServers で今見えていない分だけを消す（プレイリストも）", async () => {
    await useDownloads.getState().clearOtherServers();
    expect(savedIndex().map((e) => `${e.trackId}@${e.serverId}`)).toEqual([`1@${HOME}`]);
    expect(savedPlaylists()).toEqual([]);
    expect(deleted).toHaveLength(2);
    expect(useDownloads.getState().otherServers).toEqual({ count: 0, bytes: 0, playlists: 0 });
    expect(Object.keys(useDownloads.getState().entries)).toEqual(["1"]);
  });

  it("アクティブを removeServer したら見えている分を消す（他サーバーの分は残す）", async () => {
    await useConnection.getState().removeServer(HOME);
    expect(savedIndex().map((e) => `${e.trackId}@${e.serverId}`).sort()).toEqual([`2@${PORTABLE}`, `3@${PORTABLE}`]);
    expect(deleted).toEqual([dlEntry(1, HOME).localUri]);
    expect(useDownloads.getState().entries).toEqual({});
  });

  it("「切断して一覧から削除」（disconnect）でもそのサーバーの分を消し、一覧に残す切断では消さない", async () => {
    useConnection.setState({ baseUrl: "http://10.0.0.1:8787" });
    await useConnection.getState().disconnect({ keepUrl: true, keepToken: true });
    expect(deleted).toEqual([]);
    activate(HOME);
    useConnection.setState({ baseUrl: "http://10.0.0.1:8787" });
    await useConnection.getState().disconnect();
    expect(deleted).toEqual([dlEntry(1, HOME).localUri]);
    expect(savedIndex().every((e) => e.serverId === PORTABLE)).toBe(true);
  });

  it("採用された旧データは、採用したサーバーの削除で一緒に消える", async () => {
    files.set("index.json", JSON.stringify([dlEntry(1, HOME), dlEntry(2, PORTABLE), dlEntry(3)]));
    await useDownloads.getState().hydrate();
    activate(HOME, null); // 移行元が無い → 最初に serverId が分かった HOME が採用
    expect(useDownloads.getState().entries[3].serverId).toBe(HOME);
    useConnection.setState({ baseUrl: "http://10.0.0.1:8787" });
    await useConnection.getState().disconnect();
    expect(deleted.sort()).toEqual([dlEntry(1, HOME).localUri, dlEntry(3).localUri].sort());
    expect(savedIndex().map((e) => `${e.trackId}@${e.serverId}`)).toEqual([`2@${PORTABLE}`]);
  });

  it("移行元の削除で消す serverId 無しの記録は、移行時刻より前のもの（旧データ）だけ", async () => {
    const synth = "url-0badc0de";
    seedRegistry({ migratedAt: 1000 });
    await useConnection.getState().hydrate(); // 移行時刻を読み込む
    useConnection.setState({
      servers: { ...SERVERS, [synth]: server(synth, "http://10.0.0.3:8787") },
      activeServerId: HOME,
      legacyServerId: synth,
    });
    const fresh = { ...dlEntry(5), createdAt: 5000 };
    files.set("index.json", JSON.stringify([dlEntry(1, HOME), dlEntry(4), fresh]));
    await useDownloads.getState().hydrate();
    await useConnection.getState().removeServer(synth);
    expect(savedIndex().map((e) => e.trackId).sort()).toEqual([1, 5]);
    expect(deleted).toEqual([dlEntry(4).localUri]);
  });

  it("DL 中にそのサーバー（アクティブ）を削除したら、終わった DL を記録せずファイルも消す", async () => {
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const finish = holdNextDownload();
    const p = useDownloads.getState().downloadTrack(makeTrack(7) as Track);
    await until(() => audioCalls().length === 1, "download");
    await useConnection.getState().removeServer(HOME);
    finish();
    await p;
    expect(useDownloads.getState().entries[7]).toBeUndefined();
    expect(savedIndex().some((e) => e.trackId === 7)).toBe(false);
    expect(deleted).toContain("file:///mock/downloaded");
  });

  it("切替後に DL が終わる前に元のサーバーを削除しても、記録を残さない", async () => {
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const finish = holdNextDownload();
    const p = useDownloads.getState().downloadTrack(makeTrack(7) as Track);
    await until(() => audioCalls().length === 1, "download");
    setTestConnection({ baseUrl: "http://10.0.0.2:8787", serverId: PORTABLE });
    await useConnection.getState().removeServer(HOME);
    finish();
    await p;
    expect(savedIndex().some((e) => e.trackId === 7)).toBe(false);
    expect(useDownloads.getState().otherServers.count).toBe(0);
  });

  it("取り直し（redownloadTrack）中にそのサーバー（アクティブ）を削除したら、新しいファイルを消して記録しない", async () => {
    const warn = jest.spyOn(console, "warn").mockImplementation(() => {});
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const finish = holdNextDownload();
    const p = useDownloads.getState().redownloadTrack(1, "aac192");
    await until(() => audioCalls().length === 1, "download");
    await useConnection.getState().removeServer(HOME);
    finish();
    expect(await p).toBe(false);
    expect(deleted.sort()).toEqual([dlEntry(1, HOME).localUri, "file:///mock/downloaded"].sort());
    expect(useDownloads.getState().entries[1]).toBeUndefined();
    expect(savedIndex().some((e) => e.trackId === 1)).toBe(false);
    expect(useDownloads.getState().downloading[1]).toBeUndefined();
    warn.mockRestore();
  });

  it("取り直し先が同じパスでも、削除の後に書き終えたファイルを消す", async () => {
    const warn = jest.spyOn(console, "warn").mockImplementation(() => {});
    const same = "file:///mock/downloaded";
    files.set("index.json", JSON.stringify([{ ...dlEntry(1, HOME), localUri: same }, dlEntry(2, PORTABLE)]));
    await useDownloads.getState().hydrate();
    activate(HOME);
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const finish = holdNextDownload();
    const p = useDownloads.getState().redownloadTrack(1, "aac192");
    await until(() => audioCalls().length === 1, "download");
    await useConnection.getState().removeServer(HOME);
    const before = deleted.length; // 削除で旧ファイル（同じパス）は消えた。DL がこの後に書き直す。
    finish();
    expect(await p).toBe(false);
    expect(deleted.slice(before)).toEqual([same]);
    expect(savedIndex().some((e) => e.trackId === 1)).toBe(false);
    warn.mockRestore();
  });

  it("取り直し中にサーバーを切り替えたら、別パスの新しいファイルだけ消して旧記録は元のサーバー側に残す", async () => {
    const warn = jest.spyOn(console, "warn").mockImplementation(() => {});
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const finish = holdNextDownload();
    const p = useDownloads.getState().redownloadTrack(1, "aac192");
    await until(() => audioCalls().length === 1, "download");
    setTestConnection({ baseUrl: "http://10.0.0.2:8787", serverId: PORTABLE });
    finish();
    expect(await p).toBe(false);
    expect(deleted).toEqual(["file:///mock/downloaded"]);
    expect(savedIndex().find((e) => e.trackId === 1 && e.serverId === HOME)?.localUri).toBe(dlEntry(1, HOME).localUri);
    warn.mockRestore();
  });

  it("取り直し中にサーバーを切り替えても、同じパスなら旧記録のファイルは消さない", async () => {
    const warn = jest.spyOn(console, "warn").mockImplementation(() => {});
    const same = "file:///mock/downloaded";
    files.set("index.json", JSON.stringify([{ ...dlEntry(1, HOME), localUri: same }, dlEntry(2, PORTABLE)]));
    await useDownloads.getState().hydrate();
    activate(HOME);
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const finish = holdNextDownload();
    const p = useDownloads.getState().redownloadTrack(1, "aac192");
    await until(() => audioCalls().length === 1, "download");
    setTestConnection({ baseUrl: "http://10.0.0.2:8787", serverId: PORTABLE });
    finish();
    expect(await p).toBe(false);
    expect(deleted).toEqual([]);
    expect(savedIndex().find((e) => e.trackId === 1 && e.serverId === HOME)?.localUri).toBe(same);
    warn.mockRestore();
  });

  it("取り直し中に削除して同じ id をまた登録しても、書き終えたファイルを消して記録しない", async () => {
    const warn = jest.spyOn(console, "warn").mockImplementation(() => {});
    const same = "file:///mock/downloaded";
    files.set("index.json", JSON.stringify([{ ...dlEntry(1, HOME), localUri: same }, dlEntry(2, PORTABLE)]));
    await useDownloads.getState().hydrate();
    activate(HOME);
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const finish = holdNextDownload();
    const p = useDownloads.getState().redownloadTrack(1, "aac192");
    await until(() => audioCalls().length === 1, "download");
    await useConnection.getState().removeServer(HOME);
    // 同じサーバーをまた登録してつなぐ（ペアリングし直し）。
    activate(HOME);
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const before = deleted.length;
    finish();
    expect(await p).toBe(false);
    expect(deleted.slice(before)).toEqual([same]);
    expect(savedIndex().some((e) => e.trackId === 1)).toBe(false);
    expect(useDownloads.getState().entries[1]).toBeUndefined();
    warn.mockRestore();
  });

  it("DL 中に削除して同じ id をまた登録しても、終わった DL を記録しない", async () => {
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const finish = holdNextDownload();
    const p = useDownloads.getState().downloadTrack(makeTrack(7) as Track);
    await until(() => audioCalls().length === 1, "download");
    await useConnection.getState().removeServer(HOME);
    activate(HOME);
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    finish();
    await p;
    expect(useDownloads.getState().entries[7]).toBeUndefined();
    expect(savedIndex().some((e) => e.trackId === 7)).toBe(false);
    expect(deleted).toContain("file:///mock/downloaded");
  });

  it("削除→再登録後に同じ曲を DL し直した記録のファイルを、削除前の古い DL が消さない", async () => {
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const finishOld = holdNextDownload();
    const old = useDownloads.getState().downloadTrack(makeTrack(7) as Track);
    await until(() => audioCalls().length === 1, "old download");
    await useConnection.getState().removeServer(HOME);
    activate(HOME);
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    await useDownloads.getState().downloadTrack(makeTrack(7) as Track); // 新しい DL（同じパス）が先に記録
    expect(useDownloads.getState().entries[7]?.localUri).toBe("file:///mock/downloaded");
    const before = deleted.length;
    finishOld();
    await old;
    expect(deleted.slice(before)).toEqual([]);
    expect(useDownloads.getState().entries[7]?.localUri).toBe("file:///mock/downloaded");
    expect(savedIndex().some((e) => e.trackId === 7 && e.serverId === HOME)).toBe(true);
  });

  it("削除→再登録後の新しい DL がまだ書き込み中なら、古い DL はそのファイルを消さない", async () => {
    /** 保存先と同じ uri を返す DL を止める。 */
    const holdToDest = () => {
      let finish: () => void = () => undefined;
      downloadFileAsync.mockImplementationOnce(
        (_url: string, dest: { uri: string }) =>
          new Promise((resolve) => {
            finish = () => resolve({ uri: dest.uri, size: 1, exists: true });
          }),
      );
      return () => finish();
    };
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const finishOld = holdToDest();
    const old = useDownloads.getState().downloadTrack(makeTrack(7) as Track);
    await until(() => audioCalls().length === 1, "old download");
    await useConnection.getState().removeServer(HOME);
    activate(HOME);
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    const finishNew = holdToDest();
    const fresh = useDownloads.getState().downloadTrack(makeTrack(7) as Track);
    await until(() => audioCalls().length === 2, "new download");
    const dest = String((audioCalls()[1][1] as { uri: string }).uri);
    const before = deleted.length;
    finishOld();
    await old;
    expect(deleted.slice(before)).not.toContain(dest);
    finishNew();
    await fresh;
    expect(useDownloads.getState().entries[7]?.localUri).toBe(dest);
    expect(deleted.slice(before)).not.toContain(dest);
  });

  it("新しい DL がアルバムアートを取得中（音源は書き終えた）でも、古い DL はそのファイルを消さない", async () => {
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    let finishOld: () => void = () => undefined;
    downloadFileAsync.mockImplementationOnce(
      (_url: string, dest: { uri: string }) =>
        new Promise((resolve) => {
          finishOld = () => resolve({ uri: dest.uri, size: 1, exists: true });
        }),
    );
    const old = useDownloads.getState().downloadTrack(makeTrack(7) as Track);
    await until(() => audioCalls().length === 1, "old download");
    await useConnection.getState().removeServer(HOME);
    activate(HOME);
    setTestConnection({ baseUrl: "http://10.0.0.1:8787", serverId: HOME });
    // 新しい DL: 音源はすぐ書き終え、アルバムアートの取得で止める。
    downloadFileAsync.mockImplementationOnce(async (_url: string, dest: { uri: string }) => ({
      uri: dest.uri,
      size: 1,
      exists: true,
    }));
    let finishArt: () => void = () => undefined;
    downloadFileAsync.mockImplementationOnce(
      (_url: string, dest: { uri: string }) =>
        new Promise((resolve) => {
          finishArt = () => resolve({ uri: dest.uri, size: 1, exists: true });
        }),
    );
    const fresh = useDownloads.getState().downloadTrack(makeTrack(7) as Track);
    const artCalls = () => downloadFileAsync.mock.calls.filter((c) => String(c[0]).includes("/artwork")).length;
    await until(() => artCalls() === 1, "new artwork");
    const dest = String((audioCalls()[1][1] as { uri: string }).uri);
    const before = deleted.length;
    finishOld();
    await old;
    expect(deleted.slice(before)).not.toContain(dest);
    finishArt();
    await fresh;
    expect(useDownloads.getState().entries[7]?.localUri).toBe(dest);
    expect(deleted.slice(before)).not.toContain(dest);
  });

  it("移行元サーバーを削除したら、未採用の旧データ（serverId 無し）も消す", async () => {
    const synth = "url-0badc0de";
    // 移行元（合成 id）がまだ繋がっていない間は採用されない。
    useConnection.setState({
      servers: { ...SERVERS, [synth]: server(synth, "http://10.0.0.3:8787") },
      activeServerId: HOME,
      legacyServerId: synth,
    });
    files.set("index.json", JSON.stringify([dlEntry(1, HOME), dlEntry(4)]));
    await useDownloads.getState().hydrate();
    expect(savedIndex().find((e) => e.trackId === 4)?.serverId).toBeUndefined();
    await useConnection.getState().removeServer(synth);
    expect(savedIndex().map((e) => e.trackId)).toEqual([1]);
  });
});
