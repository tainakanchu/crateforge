// @vitest-environment jsdom
/**
 * スマートプレイリストのエディタで、条件の項目を日付の項目に切り替えたときの初期値を確かめる。
 */
import { afterEach, beforeAll, beforeEach, describe, expect, test } from "vitest";
import { covers } from "behoove";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { relativeDate } from "./relativeDate.test-stories.ts";

beforeAll(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
});

let root: Root | null = null;
let container: HTMLDivElement | null = null;

beforeEach(async () => {
  const { SmartPlaylistEditor } = await import("../../src/components/SmartPlaylistEditor");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(<SmartPlaylistEditor playlistId={null} onClose={() => {}} onSaved={() => {}} />);
  });
});

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

/** 最初の条件のセレクト。1 番目は「すべて / いずれかに一致」なので、項目は 2 番目、演算子は 3 番目。 */
const ruleSelect = (which: "field" | "op") =>
  container!.querySelectorAll("select")[which === "field" ? 1 : 2];

async function choose(which: "field" | "op", value: string) {
  await act(async () => {
    const select = ruleSelect(which);
    select.value = value;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(ruleSelect(which).value).toBe(value);
}

/** 項目 field・演算子 op の条件を「追加日」に切り替えたあとの、演算子と値。 */
async function switchToDateAdded(field: string, op: string) {
  await choose("field", field);
  await choose("op", op);
  await choose("field", "dateAdded");
  const value = (label: string) =>
    container!.querySelector<HTMLInputElement | HTMLSelectElement>(`[aria-label="${label}"]`)?.value;
  return { op: ruleSelect("op").value, count: value("期間の長さ"), unit: value("期間の単位") };
}

const LAST_30_DAYS = { op: "inLast", count: "30", unit: "d" };

describe("条件の項目を日付の項目に切り替えたとき", () => {
  test("仕様: 数値の大小比較からは「過去 30 日以内」になり、文字列の演算子はそのまま残る", async () => {
    covers(relativeDate.stories.dateFieldDefaultsToInLast);
    expect(await switchToDateAdded("playCount", "gt")).toEqual(LAST_30_DAYS);
    expect((await switchToDateAdded("artist", "contains")).op).toBe("contains");
  });

  // いまは日付にも「一致」「一致しない」があるので演算子がそのまま残り、値は空になる。
  // 直したら .fails とストーリーの deviation を外す。
  test.fails("仕様: 「プレイリストに含まれる / 含まれない」からも「過去 30 日以内」になる", async () => {
    covers(relativeDate.stories.playlistRuleDefaultsToInLast);
    const switched = {
      is: await switchToDateAdded("playlist", "is"),
      isNot: await switchToDateAdded("playlist", "isNot"),
    };
    expect(switched).toEqual({ is: LAST_30_DAYS, isNot: LAST_30_DAYS });
  });
});
