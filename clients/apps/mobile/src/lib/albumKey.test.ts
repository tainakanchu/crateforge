// core/src/lib/albumKey.ts のテスト（core に jest 設定が無いため mobile のテストツリーに置く）。
// サーバー（ALBUM_KEY_EXPR）・デスクトップ（src/lib/albumKey.ts）と同じ共通テストベクタで確かめる（#281）。

import {
  albumKeyOf,
  albumSubtitle,
  compareAlbumsByName,
  filterAlbumTracksByKey,
  parentDirOf,
  type Track,
} from "@crateforge/core";

// リポジトリ直下の共通テストベクタ。
import vectors from "../../../../../tests/vectors/album-key.json";

describe("albumKeyOf（共通テストベクタ）", () => {
  it("サーバーと同じ束ねキーを作る", () => {
    expect(vectors.cases.length).toBeGreaterThanOrEqual(10);
    for (const c of vectors.cases) {
      expect([c.name, albumKeyOf(c.track)]).toEqual([c.name, c.key]);
      const folder = (c as { folderPath?: string }).folderPath;
      if (folder) expect([c.name, parentDirOf(c.track.locationPath)]).toEqual([c.name, folder]);
    }
  });
});

describe("albumSubtitle", () => {
  it("アルバムアーティスト、無ければフォルダ名", () => {
    expect(albumSubtitle({ albumArtist: "Alpha", folderPath: "C:\\Rips\\Disc" })).toBe("Alpha");
    expect(albumSubtitle({ albumArtist: null, folderPath: "C:\\Rips\\Disc" })).toBe("Disc");
    expect(albumSubtitle({ albumArtist: null })).toBe("");
  });
});

describe("filterAlbumTracksByKey", () => {
  const t = (o: Partial<Track>) => ({ album: null, artist: null, albumArtist: null, compilation: false, locationPath: null, ...o }) as Track;
  it("albumKey があればキーで、無ければ album 名の完全一致で絞る", () => {
    const tracks = [
      t({ trackId: 1, artist: "A" }),
      t({ trackId: 2, artist: "B" }),
      t({ trackId: 3, album: "X", artist: "A" }),
    ];
    expect(filterAlbumTracksByKey(tracks, "", "unka:a").map((x) => x.trackId)).toEqual([1]);
    expect(filterAlbumTracksByKey(tracks, "", null).map((x) => x.trackId)).toEqual([1, 2]);
    expect(filterAlbumTracksByKey(tracks, "X").map((x) => x.trackId)).toEqual([3]);
  });
});

describe("compareAlbumsByName: 不明なアルバムの行（#281）", () => {
  it("名前のあるアルバム → 不明（アーティスト名順）→ 不明（フォルダごと、キー順）", () => {
    const rows = [
      { album: "", albumArtist: null, albumKey: "unkd:/b" },
      { album: "", albumArtist: "Zeta", albumKey: "unka:zeta" },
      { album: "", albumArtist: null, albumKey: "unkd:/a" },
      { album: "Blue", albumArtist: "C" },
      { album: "", albumArtist: "alpha", albumKey: "unka:alpha" },
    ];
    expect([...rows].sort(compareAlbumsByName).map((a) => a.albumKey ?? a.album)).toEqual([
      "Blue",
      "unka:alpha",
      "unka:zeta",
      "unkd:/a",
      "unkd:/b",
    ]);
  });
});
