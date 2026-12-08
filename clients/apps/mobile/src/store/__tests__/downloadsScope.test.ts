// 複数サーバー対応（#92）のダウンロード: アクティブサーバー分だけを見せ、index.json には全サーバー分を残す。
// - 切替で entries / playlists が入れ替わる
// - 同じ trackId が別サーバーで衝突しない（保存先・記録とも）
// - serverId の無い旧データは移行元サーバーに採用する
// - pin 同期が別サーバーのプレイリストと混ざらない

import { File } from "expo-file-system";

import {
  useConnection,
  useDownloads,
  useSettings,
  type DownloadEntry,
  type DownloadedPlaylist,
  type ServerEntry,
  type Track,
} from "@crateforge/core";
import { resetTestState, setTestConnection } from "@/test-utils";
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
