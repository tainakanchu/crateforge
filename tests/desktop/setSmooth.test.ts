import { test } from "vitest";
import assert from "node:assert/strict";
import { smoothCrateOrder } from "../../src/lib/setSmooth.ts";

const reverse = async (ids: number[]) => [...ids].reverse();

test("smoothCrateOrder: 3 曲未満は何もしない", async () => {
  let called = false;
  const r = await smoothCrateOrder(
    { trackIds: [1, 2], anchors: {}, sections: [], isAnalyzed: () => true },
    async (ids) => {
      called = true;
      return ids;
    },
  );
  assert.equal(r, null);
  assert.equal(called, false);
});

test("smoothCrateOrder: Anchor が無ければ全体を並べ替え、解析済みの数を文言に出す", async () => {
  const r = await smoothCrateOrder(
    { trackIds: [1, 2, 3], anchors: {}, sections: [], isAnalyzed: (id) => id !== 2 },
    reverse,
  );
  assert.deepEqual(r, { ids: [3, 2, 1], message: "2/3 曲をスムーズに並び替えました" });
});

test("smoothCrateOrder: Anchor があれば固定位置を保つ", async () => {
  const r = await smoothCrateOrder(
    { trackIds: [1, 2, 3, 4], anchors: { 1: "opening" }, sections: [], isAnalyzed: () => true },
    reverse,
  );
  assert.equal(r?.ids[0], 1);
  assert.match(r!.message, /^Anchor を保持して並び替え \(4\/4\)$/);
});
