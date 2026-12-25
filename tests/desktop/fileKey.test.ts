/**
 * ファイルのタグから読んだキー (keyCamelotFile)。
 * - 実効キーは 手動上書き ?? ファイルのキー ?? 解析値 (仕様)
 * - ファイルのキーは手動上書き扱いにしない
 * - 編集画面の「上書きしない」選択肢の文言と、Set Lint の判定
 */
import { describe, expect, test } from "vitest";
import {
  effectiveKeyCamelot,
  fileKeyCamelot,
  isKeyOverridden,
  noKeyOverrideLabel,
} from "../../src/lib/keyNotation";
import { lintSet } from "../../src/lib/setLint";
import type { Track } from "../../src/types";

type Keys = { user?: string | null; file?: string | null };
const track = ({ user = null, file = null }: Keys = {}) => ({
  keyCamelotUser: user,
  keyCamelotFile: file,
});
const analysis = (keyCamelot: string | null, { user, file }: Keys = {}) => ({
  keyCamelot,
  // サーバーは値が無い項目を省く。
  ...(user != null && { keyCamelotUser: user }),
  ...(file != null && { keyCamelotFile: file }),
});

describe("実効キーの順 (手動上書き > ファイルのキー > 解析値)", () => {
  test("手動上書きが最優先", () => {
    const t = track({ user: "1A", file: "2A" });
    expect(effectiveKeyCamelot(t, analysis("3A", { user: "1A", file: "2A" }))).toBe("1A");
    expect(effectiveKeyCamelot(t, null)).toBe("1A");
  });

  test("解析行があれば、手動上書きは解析行の値を使う", () => {
    // Track 側が古くても、解析行で解除されていればファイルのキーになる。
    expect(effectiveKeyCamelot(track({ user: "1A", file: "2A" }), analysis("3A"))).toBe("2A");
  });

  test("上書きが無ければファイルのキー、それも無ければ解析値", () => {
    expect(effectiveKeyCamelot(track({ file: "2A" }), analysis("3A"))).toBe("2A");
    expect(effectiveKeyCamelot(track(), analysis("3A"))).toBe("3A");
    expect(effectiveKeyCamelot(null, analysis("3A"))).toBe("3A");
  });

  test("未解析でもファイルのキーを使う", () => {
    expect(effectiveKeyCamelot(track({ file: "2A" }), undefined)).toBe("2A");
  });

  test("ファイルのキーは Track の値を先に見て、無ければ解析行の値", () => {
    expect(effectiveKeyCamelot(track({ file: "2A" }), analysis("3A", { file: "4A" }))).toBe("2A");
    expect(effectiveKeyCamelot(track(), analysis("3A", { file: "4A" }))).toBe("4A");
    expect(fileKeyCamelot(null, analysis("3A", { file: "4A" }))).toBe("4A");
  });

  test("空文字・空白だけの値は無いものとして次を見る", () => {
    for (const blank of ["", "  "]) {
      const t = track({ user: blank, file: blank });
      expect(effectiveKeyCamelot(t, analysis("3A", { user: blank, file: blank }))).toBe("3A");
      expect(effectiveKeyCamelot(t, analysis("3A", { file: "4A" }))).toBe("4A");
      expect(effectiveKeyCamelot(t, null)).toBeNull();
      expect(fileKeyCamelot(t, null)).toBeNull();
    }
  });

  test("どれも無ければ null", () => {
    expect(effectiveKeyCamelot(track(), analysis(null))).toBeNull();
    expect(effectiveKeyCamelot(track(), null)).toBeNull();
    expect(effectiveKeyCamelot(null, null)).toBeNull();
  });
});

test("ファイルのキーは手動上書き扱いにしない", () => {
  const t = track({ file: "2A" });
  expect(isKeyOverridden(t, null)).toBe(false);
  expect(isKeyOverridden(t, analysis("3A", { file: "2A" }))).toBe(false);
});

test("編集画面の「上書きしない」選択肢の文言", () => {
  expect(noKeyOverrideLabel(1, "8A")).toBe("ファイルのキーを使う（上書きなし）");
  expect(noKeyOverrideLabel(1, null)).toBe("解析値を使う（上書きなし）");
  expect(noKeyOverrideLabel(2, null)).toBe("上書きなし（ファイルのキー、無ければ解析値）");
});

test("Set Lint はファイルのキーで相性を判定する", () => {
  const crate = (fileKeys: (string | null)[]) =>
    fileKeys.map(
      (file, i) =>
        ({
          trackId: i + 1,
          name: `Song ${i + 1}`,
          artist: `Artist ${i + 1}`,
          fileExists: true,
          ...track({ file }),
        }) as Track,
    );
  // 解析値どうしは相性が良い (8A → 8A)。
  const analyses = new Map([1, 2].map((id) => [id, { ...analysis("8A"), bpm: null, energy: null }]));
  const keyWarnings = (tracks: Track[]) =>
    lintSet(tracks, analyses, { title: "", targetDurationMin: null, notes: "" }, {})
      .filter((i) => i.key.startsWith("key-incompat"))
      .map((i) => i.message);

  expect(keyWarnings(crate([null, null]))).toEqual([]);
  expect(keyWarnings(crate(["8A", "2B"]))).toEqual(["ハーモニック非互換: 8A → 2B"]);
});
