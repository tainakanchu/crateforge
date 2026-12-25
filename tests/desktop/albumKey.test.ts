import { test } from "vitest";
import { covers } from "behoove";
import assert from "node:assert/strict";
import vectors from "../vectors/album-key.json";
import {
  albumDirKey,
  albumKeyOf,
  dirName,
  folderNameOf,
  isUnknownAlbumKey,
  isUnknownDirAlbumKey,
  parentDirOf,
} from "../../src/lib/albumKey.ts";
import { albumsGrid } from "./albumsGrid.test-stories.ts";

// サーバの ALBUM_KEY_EXPR (Rust テスト album_key_vectors) と同じ表で、TS 版の束ねキーを確かめる (#281)。
test("束ねキー: 共通テストベクタ (tests/vectors/album-key.json) とサーバと同じキー", () => {
  covers(albumsGrid.stories.memoryListsGroupTheSameWay);
  assert.ok(vectors.cases.length >= 10);
  for (const c of vectors.cases) {
    assert.equal(albumKeyOf(c.track), c.key, c.name);
    const folder = (c as { folderPath?: string }).folderPath;
    if (folder) assert.equal(parentDirOf(c.track.locationPath), folder, c.name);
  }
});

test("不明なアルバム: アーティストごと / フォルダごとに分かれ、数千曲の 1 グループにならない", () => {
  covers(albumsGrid.stories.untaggedAlbumPerArtistOrFolder);
  const keys = new Set(
    [
      { album: "", artist: "A" },
      { album: null, artist: "B" },
      { album: "", locationPath: "C:\\Music\\X\\1.mp3" },
      { album: "", locationPath: "C:\\Music\\Y\\1.mp3" },
    ].map(albumKeyOf),
  );
  assert.equal(keys.size, 4);
  assert.ok([...keys].every(isUnknownAlbumKey));
  assert.equal(isUnknownDirAlbumKey("unkd:c:/music/x"), true);
  assert.equal(isUnknownDirAlbumKey("unka:a"), false);
  assert.equal(isUnknownAlbumKey("al:a\u001fb"), false);
});

test("フォルダ: キーは区切り・ASCII の大文字小文字をそろえ、見出しはフォルダ名だけ", () => {
  covers(albumsGrid.stories.untaggedAlbumPerArtistOrFolder);
  assert.equal(albumDirKey("C:\\Music\\Rips\\01.mp3"), albumDirKey("c:/music/RIPS/02.mp3"));
  assert.equal(albumDirKey(null), "");
  assert.equal(folderNameOf("C:\\Music\\Rips\\01.mp3"), "Rips");
  assert.equal(folderNameOf("/home/u/Folder A/x.mp3"), "Folder A");
  assert.equal(folderNameOf("x.mp3"), "");
  assert.equal(folderNameOf(null), "");
  // フォルダのパスそのもの (/api/albums の folderPath・AlbumVM.folderPath) は最後の名前。
  assert.equal(dirName("C:\\Music\\Rips"), "Rips");
  assert.equal(dirName("/"), "/");
  assert.equal(dirName(null), "");
});
