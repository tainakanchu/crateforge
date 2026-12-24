import { describe, expect, it } from "vitest";
import { covers } from "behoove";
import {
  currentM3uTarget,
  m3uExportBlockedReason,
  m3uFileName,
  m3uImportHasIssues,
  summarizeM3uExport,
  summarizeM3uImport,
} from "../../src/lib/m3u.ts";
import type { M3uImportReport, Playlist } from "../../src/types";
import { m3u } from "./m3u.test-stories.ts";

const pl = (over: Partial<Playlist> = {}): Playlist => ({
  id: 1,
  playlistId: 10,
  persistentId: "P",
  parentPersistentId: null,
  name: "Friday Set",
  isFolder: false,
  isSmart: false,
  isUserCreated: true,
  trackCount: 0,
  ...over,
});

const report = (over: Partial<M3uImportReport> = {}): M3uImportReport => ({
  playlist: pl(),
  entries: 3,
  matched: 2,
  imported: 1,
  missing: [],
  failed: [],
  skippedUrls: [],
  encoding: "UTF-8",
  ...over,
});

describe("m3uFileName (#290)", () => {
  it("adds .m3u8 and replaces characters that are not allowed in file names", () => {
    expect(m3uFileName("Friday Set")).toBe("Friday Set.m3u8");
    expect(m3uFileName('a/b\\c:d*e?"f<g>h|i')).toBe("a_b_c_d_e__f_g_h_i.m3u8");
    expect(m3uFileName("line\nbreak")).toBe("line_break.m3u8");
  });

  it("drops trailing dots / spaces and falls back to playlist", () => {
    expect(m3uFileName("vol. 2. ")).toBe("vol. 2.m3u8");
    expect(m3uFileName("   ")).toBe("playlist.m3u8");
    expect(m3uFileName("...")).toBe("playlist.m3u8");
  });
});

describe("m3u export target (#290)", () => {
  it("uses the displayed playlist only in playlist view", () => {
    const list = [pl(), pl({ playlistId: 11, name: "Other" })];
    expect(currentM3uTarget("playlist", 11, list)?.name).toBe("Other");
    expect(currentM3uTarget("library", 11, list)).toBeNull();
    expect(currentM3uTarget("playlist", null, list)).toBeNull();
    expect(currentM3uTarget("playlist", 99, list)).toBeNull();
  });

  it("blocks folders and nothing selected; smart playlists are allowed", () => {
    expect(m3uExportBlockedReason(null)).toBe("プレイリストを表示してください");
    expect(m3uExportBlockedReason(pl({ isFolder: true }))).toBe("フォルダは書き出せません");
    expect(m3uExportBlockedReason(pl({ isSmart: true }))).toBeNull();
  });
});

describe("summarizeM3uImport (#290)", () => {
  it("summarizes a clean import", () => {
    const r = report();
    expect(m3uImportHasIssues(r)).toBe(false);
    expect(summarizeM3uImport(r)).toBe(
      "プレイリスト「Friday Set」を作成しました: 3 曲（ライブラリの曲 2 / 新たに取り込み 1）",
    );
  });

  it("lists missing / failed / URLs", () => {
    covers(m3u.stories.unusableEntriesAreReported);
    const r = report({
      matched: 1,
      imported: 0,
      missing: ["/a.mp3"],
      failed: [{ path: "/b.txt", reason: "対応していない形式です" }],
      skippedUrls: ["http://x"],
    });
    expect(m3uImportHasIssues(r)).toBe(true);
    expect(summarizeM3uImport(r)).toBe(
      "プレイリスト「Friday Set」を作成しました: 1 曲（ライブラリの曲 1 / 見つからない 1 / 取り込めない 1 / URL 1 (対象外)）",
    );
  });

  it("says nothing could be imported when no playlist was created", () => {
    covers(m3u.stories.unusableEntriesAreReported);
    const r = report({ playlist: null, matched: 0, imported: 0, missing: ["/a", "/b"] });
    expect(summarizeM3uImport(r)).toBe("取り込める曲がありませんでした（見つからない 2）");
  });
});

describe("summarizeM3uExport (#290)", () => {
  it("adds notes only when something needs attention", () => {
    const base = { outputPath: "/x/set.m3u8", trackCount: 5, skipped: 0, missingFiles: 0, absoluteFallbacks: 0 };
    expect(summarizeM3uExport(base)).toBe("5 曲を書き出しました → /x/set.m3u8");
    expect(summarizeM3uExport({ ...base, missingFiles: 1, skipped: 2, absoluteFallbacks: 3 })).toBe(
      "5 曲を書き出しました（リンク切れ 1 曲を含む / 場所が不明な 2 曲は除外 / 別ドライブの 3 曲は絶対パス） → /x/set.m3u8",
    );
  });
});
