// flushPending の衝突 / 冪等 / タグ適用テスト。ApiClient はモック。

import { ApiClient, ApiError, resetConnection, useConnection } from "@crateforge/core";

import { usePendingEdits } from "@/store/pendingEdits";
import { flushPending, keepMine, keepServer } from "../syncPending";

/** 既定のアクティブサーバー（編集はこのサーバーで積む）。 */
const SRV = "srv-a";

/** client を SRV の接続としてアクティブにしてから flush する。 */
function flush(client: ApiClient, serverId: string = SRV) {
  useConnection.setState({ activeServerId: serverId, client, status: "connected" });
  return flushPending(client, serverId);
}

function mockClient(overrides: Partial<ApiClient> = {}): ApiClient {
  return {
    getTrack: jest.fn(),
    setRating: jest.fn(async () => undefined),
    addTrackTags: jest.fn(async () => ({ updated: 1 })),
    removeTrackTags: jest.fn(async () => ({ updated: 1 })),
    ...overrides,
  } as unknown as ApiClient;
}

beforeEach(() => {
  resetConnection();
  useConnection.setState({ activeServerId: SRV, legacyServerId: null });
  usePendingEdits.setState({
    ops: [],
    conflicts: [],
    flushing: false,
    hydrated: true,
  });
});

describe("flushPending rating", () => {
  it("base 一致なら setRating してキューから消す", async () => {
    usePendingEdits.getState().enqueue({
      kind: "rating",
      trackId: 1,
      rating: 100,
      baseRating: 80,
      trackName: "A",
    });
    const client = mockClient({
      getTrack: jest.fn(async () => ({ id: 1, rating: 80 }) as never),
    });

    const result = await flush(client);
    expect(result.applied).toBe(1);
    expect(result.conflicts).toBe(0);
    expect(client.setRating).toHaveBeenCalledWith(1, 100);
    expect(usePendingEdits.getState().ops).toHaveLength(0);
  });

  it("既に目的値なら setRating を呼ばず消す", async () => {
    usePendingEdits.getState().enqueue({
      kind: "rating",
      trackId: 2,
      rating: 60,
      baseRating: 40,
    });
    const client = mockClient({
      getTrack: jest.fn(async () => ({ id: 2, rating: 60 }) as never),
    });

    const result = await flush(client);
    expect(result.applied).toBe(1);
    expect(client.setRating).not.toHaveBeenCalled();
    expect(usePendingEdits.getState().ops).toHaveLength(0);
  });

  it("真の衝突は setRating せず conflicts に移す", async () => {
    usePendingEdits.getState().enqueue({
      kind: "rating",
      trackId: 3,
      rating: 100,
      baseRating: 80,
      trackName: "Conflict Song",
    });
    const client = mockClient({
      getTrack: jest.fn(async () => ({ id: 3, rating: 40 }) as never),
    });

    const result = await flush(client);
    expect(result.conflicts).toBe(1);
    expect(result.applied).toBe(0);
    expect(client.setRating).not.toHaveBeenCalled();
    expect(usePendingEdits.getState().ops).toHaveLength(0);
    expect(usePendingEdits.getState().conflicts).toHaveLength(1);
    expect(usePendingEdits.getState().conflicts[0].serverRating).toBe(40);
  });
});

describe("flushPending tags", () => {
  it("tag-add を適用して消す", async () => {
    usePendingEdits.getState().enqueue({
      kind: "tag-add",
      trackId: 9,
      tag: "mood:chill",
    });
    const client = mockClient();
    const result = await flush(client);
    expect(result.applied).toBe(1);
    expect(client.addTrackTags).toHaveBeenCalledWith([9], "mood:chill");
    expect(usePendingEdits.getState().ops).toHaveLength(0);
  });

  it("review-later は review:later タグとして書き戻す", async () => {
    usePendingEdits.getState().enqueue({
      kind: "review-later",
      trackId: 5,
    });
    const client = mockClient();
    await flush(client);
    expect(client.addTrackTags).toHaveBeenCalledWith([5], "review:later");
  });

  it("タグ API 404 は unsupported として捨てる", async () => {
    usePendingEdits.getState().enqueue({
      kind: "tag-add",
      trackId: 1,
      tag: "x",
    });
    const client = mockClient({
      addTrackTags: jest.fn(async () => {
        throw new ApiError(404, "not found");
      }),
    });
    const result = await flush(client);
    expect(result.skippedUnsupported).toBe(1);
    expect(usePendingEdits.getState().ops).toHaveLength(0);
  });
});

describe("conflict resolution", () => {
  it("keepMine は setRating して conflict を消す", async () => {
    usePendingEdits.setState({
      conflicts: [
        {
          id: "c1",
          op: {
            id: "c1",
            kind: "rating",
            trackId: 7,
            rating: 100,
            baseRating: 80,
            createdAt: "t",
            serverId: SRV,
          },
          serverRating: 40,
          detectedAt: "t",
        },
      ],
    });
    const client = mockClient();
    useConnection.setState({ client });
    const ok = await keepMine(client, SRV, "c1");
    expect(ok).toBe(true);
    expect(client.setRating).toHaveBeenCalledWith(7, 100);
    expect(usePendingEdits.getState().conflicts).toHaveLength(0);
  });

  it("keepServer は conflict を捨てるだけ", () => {
    usePendingEdits.setState({
      conflicts: [
        {
          id: "c2",
          op: {
            id: "c2",
            kind: "rating",
            trackId: 8,
            rating: 100,
            baseRating: 80,
            createdAt: "t",
          },
          serverRating: 20,
          detectedAt: "t",
        },
      ],
    });
    keepServer("c2");
    expect(usePendingEdits.getState().conflicts).toHaveLength(0);
  });
});

describe("複数サーバー (#92)", () => {
  function enqueueRating(trackId: number) {
    return usePendingEdits.getState().enqueue({ kind: "rating", trackId, rating: 100, baseRating: 80 });
  }

  it("編集には積んだときのアクティブサーバーが記録される", () => {
    expect(enqueueRating(1).serverId).toBe(SRV);
  });

  it("別サーバーの編集は送らず、キューに残す", async () => {
    enqueueRating(1);
    const clientB = mockClient({ getTrack: jest.fn(async () => ({ id: 1, rating: 80 }) as never) });
    const result = await flush(clientB, "srv-b");
    expect(result.applied).toBe(0);
    expect(clientB.getTrack).not.toHaveBeenCalled();
    expect(clientB.setRating).not.toHaveBeenCalled();
    expect(usePendingEdits.getState().ops).toHaveLength(1);

    // 元のサーバーに戻ったら送る。
    const clientA = mockClient({ getTrack: jest.fn(async () => ({ id: 1, rating: 80 }) as never) });
    const again = await flush(clientA, SRV);
    expect(again.applied).toBe(1);
    expect(clientA.setRating).toHaveBeenCalledWith(1, 100);
  });

  it("serverId が無い旧データは移行元サーバー（legacyServerId）にだけ送る", async () => {
    usePendingEdits.setState({
      ops: [{ id: "old", kind: "tag-add", trackId: 3, tag: "x", createdAt: "t" }],
    });
    useConnection.setState({ legacyServerId: "srv-old" });
    const other = mockClient();
    await flush(other, "srv-b");
    expect(other.addTrackTags).not.toHaveBeenCalled();

    const legacy = mockClient();
    await flush(legacy, "srv-old");
    expect(legacy.addTrackTags).toHaveBeenCalledWith([3], "x");
  });

  it("移行元が分からない旧データ・持ち主不明の編集はどこにも送らない", async () => {
    usePendingEdits.setState({
      ops: [
        { id: "old", kind: "tag-add", trackId: 3, tag: "x", createdAt: "t" },
        { id: "unknown", kind: "tag-add", trackId: 4, tag: "y", createdAt: "t", serverId: null },
      ],
    });
    const client = mockClient();
    await flush(client, SRV);
    expect(client.addTrackTags).not.toHaveBeenCalled();
    expect(usePendingEdits.getState().ops).toHaveLength(2);
  });

  it("serverId が null（アクティブ無し）なら何もしない", async () => {
    enqueueRating(1);
    const client = mockClient();
    const result = await flushPending(client, null);
    expect(result.applied).toBe(0);
    expect(client.getTrack).not.toHaveBeenCalled();
  });

  it("送信中にサーバーが切り替わったら残りは送らない", async () => {
    usePendingEdits.getState().enqueue({ kind: "tag-add", trackId: 1, tag: "a" });
    usePendingEdits.getState().enqueue({ kind: "tag-add", trackId: 2, tag: "b" });
    const client = mockClient({
      addTrackTags: jest.fn(async () => {
        // 1 件目の送信中に別サーバーへ切替。
        useConnection.setState({ activeServerId: "srv-b", client: mockClient() });
        return { updated: 1 };
      }),
    });
    await flush(client, SRV);
    expect(client.addTrackTags).toHaveBeenCalledTimes(1);
    expect(usePendingEdits.getState().ops.map((o) => o.trackId)).toEqual([2]);
  });

  it("同じ trackId でもサーバーが違えば置き換えない", () => {
    enqueueRating(1);
    useConnection.setState({ activeServerId: "srv-b" });
    enqueueRating(1);
    expect(usePendingEdits.getState().ops.map((o) => o.serverId)).toEqual([SRV, "srv-b"]);
  });

  it("keepMine は別サーバーの衝突を送らない", async () => {
    usePendingEdits.setState({
      conflicts: [
        {
          id: "c1",
          op: { id: "c1", kind: "rating", trackId: 7, rating: 100, baseRating: 80, createdAt: "t", serverId: SRV },
          serverRating: 40,
          detectedAt: "t",
        },
      ],
    });
    const client = mockClient();
    expect(await keepMine(client, "srv-b", "c1")).toBe(false);
    expect(client.setRating).not.toHaveBeenCalled();
    expect(usePendingEdits.getState().conflicts).toHaveLength(1);
  });

  it("合成 id の付け替えに追従する（remapServerId）", () => {
    usePendingEdits.getState().enqueue({ kind: "tag-add", trackId: 1, tag: "a", serverId: "url-1234abcd" });
    usePendingEdits.getState().remapServerId("url-1234abcd", "srv-real");
    expect(usePendingEdits.getState().ops[0].serverId).toBe("srv-real");
  });
});
