/**
 * 書き戻しの確認画面 (SyncWritebackDialog) の値の表示 (#195)。
 * - Key の手動上書き (keyCamelotUser) は設定の Key 表記で出し、null は「なし（ファイルのキーか解析値）」
 * - ほかの項目の表示は従来どおり
 */
import { describe, expect, test, vi } from "vitest";

vi.mock("../../src/api/sync", () => ({}));

const { formatValue, formatDiffValue } = await import("../../src/components/SyncWritebackDialog");

describe("Key の手動上書き", () => {
  test("値は Key 表記に合わせる", () => {
    expect(formatValue("keyCamelotUser", "8A")).toBe("8A");
    expect(formatValue("keyCamelotUser", "8A", "openkey")).toBe("1m");
    expect(formatDiffValue("keyCamelotUser", "8B", "classic")).toBe("C");
  });

  test("null・空は上書きなし (ファイルのキーか解析値に戻る)", () => {
    expect(formatValue("keyCamelotUser", null)).toBe("なし（ファイルのキーか解析値）");
    expect(formatDiffValue("keyCamelotUser", null)).toBe("なし（ファイルのキーか解析値）");
    expect(formatDiffValue("keyCamelotUser", "")).toBe("なし（ファイルのキーか解析値）");
  });
});

test("ほかの項目は従来どおり", () => {
  expect(formatValue("rating", null)).toBe("未設定");
  expect(formatDiffValue("genre", null)).toBe("（なし）");
  expect(formatValue("compilation", true)).toBe("はい");
  expect(formatDiffValue("name", "Song")).toBe("Song");
});
