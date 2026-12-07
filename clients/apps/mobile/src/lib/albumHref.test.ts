import { albumHref, albumKeyFromParams, artistHref, nameFromParams } from "./albumHref";

describe("albumHref", () => {
  it("album 名のみ（albumArtist では絞らない = 一覧と同じ粒度）", () => {
    expect(albumHref("A B")).toBe("/album/A%20B");
    expect(albumHref("Foo & Bar / Mix")).toBe("/album/Foo%20%26%20Bar%20%2F%20Mix");
  });

  it("空のアルバム名（不明なアルバム）は空セグメントにせず unknown=1 で表す", () => {
    expect(albumHref("")).toBe("/album/_?unknown=1");
    expect(albumHref("   ")).toBe("/album/_?unknown=1");
    expect(albumHref(null)).toBe("/album/_?unknown=1");
  });
});

describe("artistHref", () => {
  it("通常のアーティスト名はエンコードしてパスに載せる", () => {
    expect(artistHref("AC/DC")).toBe("/artist/AC%2FDC");
  });

  it("空のアーティスト名（不明なアーティスト）は unknown=1", () => {
    expect(artistHref("")).toBe("/artist/_?unknown=1");
    expect(artistHref(undefined)).toBe("/artist/_?unknown=1");
  });
});

describe("nameFromParams", () => {
  it("unknown=1 は空名（不明なグループ）として扱う", () => {
    expect(nameFromParams({ name: "_", unknown: "1" })).toBe("");
  });

  it("実在の \"_\" という名前とはフラグで区別する", () => {
    expect(nameFromParams({ name: "_" })).toBe("_");
  });

  it("通常はデコードした名前、name 無しは null", () => {
    expect(nameFromParams({ name: "A%20B" })).toBe("A B");
    expect(nameFromParams({})).toBeNull();
  });
});

describe("不明なアルバムの albumKey (#281)", () => {
  it("不明なアルバムは albumKey を key に付ける（名前のあるアルバムには付けない）", () => {
    expect(albumHref("", "unka:daft punk")).toBe("/album/_?unknown=1&key=unka%3Adaft%20punk");
    expect(albumHref("", "unkd:c:/music/rips")).toBe("/album/_?unknown=1&key=unkd%3Ac%3A%2Fmusic%2Frips");
    expect(albumHref("", null)).toBe("/album/_?unknown=1");
    expect(albumHref("Dawn", "unka:x")).toBe("/album/Dawn");
  });

  it("albumKeyFromParams は unknown=1 のときだけキーを返す", () => {
    expect(albumKeyFromParams({ unknown: "1", key: "unka%3Adaft%20punk" })).toBe("unka:daft punk");
    expect(albumKeyFromParams({ unknown: "1" })).toBeNull();
    expect(albumKeyFromParams({ key: "unka%3Ax" })).toBeNull();
  });
});
