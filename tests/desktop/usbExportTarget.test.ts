import { test } from "vitest";
import { covers } from "behoove";
import assert from "node:assert/strict";
import {
  LEGACY_MAX_TRACKS,
  legacyCheckLines,
  legacyFileSystemWarning,
  legacyUnreadableFileSystem,
  rememberTargetPlayer,
  resolveTargetPlayer,
  targetPlayerKey,
} from "../../src/lib/usbExport.ts";
import { usbExport } from "./usbExport.test-stories.ts";

// ---- 対象のプレーヤー (#283, docs/ui-spec.md の USB 書き出し) ----

test("USB ごとの記録のキーはボリューム名 (名前の無い USB・フォルダは null)", () => {
  covers(usbExport.stories.targetPlayerRememberedPerUsb);
  assert.equal(targetPlayerKey({ name: " DJ STICK " }), "DJ STICK");
  assert.equal(targetPlayerKey({ name: "  " }), null);
  assert.equal(targetPlayerKey(null), null);
  assert.equal(targetPlayerKey(undefined), null);
});

test("USB の記録 → 無ければ最後に使った設定", () => {
  covers(usbExport.stories.targetPlayerRememberedPerUsb);
  const s = { targetPlayer: "modern" as const, targetPlayerByDevice: { OLD: "legacy" as const } };
  assert.equal(resolveTargetPlayer(s, "OLD"), "legacy");
  assert.equal(resolveTargetPlayer(s, "NEW"), "modern");
  assert.equal(resolveTargetPlayer(s, null), "modern");
  assert.equal(resolveTargetPlayer({ ...s, targetPlayer: "legacy" }, "NEW"), "legacy");
});

test("選ぶと最後に使った設定とその USB の記録を更新する", () => {
  covers(usbExport.stories.targetPlayerRememberedPerUsb);
  const s = { targetPlayer: "modern" as const, targetPlayerByDevice: { A: "modern" as const } };
  assert.deepEqual(rememberTargetPlayer(s, "B", "legacy"), {
    targetPlayer: "legacy",
    targetPlayerByDevice: { A: "modern", B: "legacy" },
  });
  // フォルダ (キー無し) は最後に使った設定だけ。
  assert.deepEqual(rememberTargetPlayer(s, null, "legacy"), {
    targetPlayer: "legacy",
    targetPlayerByDevice: { A: "modern" },
  });
  // 元の設定は変えない。
  assert.deepEqual(s.targetPlayerByDevice, { A: "modern" });
});

test("古い機種が読めないファイルシステムは exFAT / NTFS だけ (不明は何も言わない)", () => {
  covers(usbExport.stories.olderPlayersConvertAndPlanNotes);
  assert.equal(legacyUnreadableFileSystem("exFAT"), "exFAT");
  assert.equal(legacyUnreadableFileSystem("exfat"), "exFAT");
  assert.equal(legacyUnreadableFileSystem("NTFS"), "NTFS");
  assert.equal(legacyUnreadableFileSystem("ntfs3"), "NTFS");
  for (const fs of ["FAT32", "vfat", "msdos", "FAT16", "hfs", "", null, undefined]) {
    assert.equal(legacyUnreadableFileSystem(fs), null, String(fs));
  }
  assert.equal(legacyFileSystemWarning("exFAT"), "exFAT の USB は古い機種で読めません（FAT32 にフォーマット）");
  assert.equal(legacyFileSystemWarning("FAT32"), null);
});

const base = { fileSystem: "FAT32", conversion: null, toCopy: 0, free: null, totalTracks: 100 };

test("問題が無ければ何も出さない", () => {
  covers(usbExport.stories.olderPlayersConvertAndPlanNotes);
  assert.deepEqual(legacyCheckLines(base), []);
  assert.deepEqual(legacyCheckLines({ ...base, conversion: { tracks: 0, addedBytes: 0 } }), []);
});

test("当てはまる行だけを出す", () => {
  covers(usbExport.stories.olderPlayersConvertAndPlanNotes);
  const lines = legacyCheckLines({
    fileSystem: "exFAT",
    conversion: { tracks: 1234, addedBytes: 1.8 * 1024 ** 3 },
    toCopy: 1024 ** 3,
    free: 10 * 1024 ** 3,
    totalTracks: LEGACY_MAX_TRACKS + 1,
  });
  assert.deepEqual(lines, [
    { tone: "warn", text: "exFAT の USB は古い機種で読めません（FAT32 にフォーマット）" },
    { tone: "info", text: "1,234 曲を AIFF に変換します（約 +1.80 GB）" },
    { tone: "warn", text: "曲数が 10,000 を超えています（XDJ-RX の上限）" },
  ]);
  // ちょうど上限は警告しない。
  assert.deepEqual(legacyCheckLines({ ...base, totalTracks: LEGACY_MAX_TRACKS }), []);
});

test("変換で空き容量を超えそうなら警告に変える (空き不明なら情報のまま)", () => {
  covers(usbExport.stories.olderPlayersConvertAndPlanNotes);
  const conversion = { tracks: 3, addedBytes: 600 };
  assert.deepEqual(legacyCheckLines({ ...base, conversion, toCopy: 500, free: 1000 }), [
    { tone: "warn", text: "3 曲を AIFF に変換します（約 +600 B）。空き容量が足りない見込みです" },
  ]);
  assert.equal(legacyCheckLines({ ...base, conversion, toCopy: 500, free: null })[0].tone, "info");
  // 増える分が分からない (0) ならサイズは出さない。
  assert.deepEqual(legacyCheckLines({ ...base, conversion: { tracks: 2, addedBytes: 0 } }), [
    { tone: "info", text: "2 曲を AIFF に変換します" },
  ]);
});
