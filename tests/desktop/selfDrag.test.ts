import { test } from "vitest";
import assert from "node:assert/strict";
import {
  STARTING_TIMEOUT_MS,
  SelfDragMachine,
  notCarriedMessage,
} from "../../src/lib/selfDrag.ts";
import type { SelfDragEffect } from "../../src/lib/selfDrag.ts";

// docs/drag-out/design.md §7.1 / §11.1

const started = { kind: "started", fileCount: 3, noPath: 0, overCap: 0, knownMissing: 0 } as const;
const types = (effs: SelfDragEffect[]) => effs.map((e) => e.type);

function begin(m: SelfDragMachine, ids = [1, 2, 3], now = 0) {
  return m.begin({ trackIds: ids, source: "tracks" }, now).session;
}

test("starting の間から自己ドラッグとして扱う (OS の enter が Started より先に届いても)", () => {
  const m = new SelfDragMachine();
  assert.equal(m.isSelfDrag(), false);
  const s = begin(m);
  assert.equal(s.phase, "starting");
  assert.equal(m.isSelfDrag(), true);
  m.onChannel(s.id, started);
  assert.equal(m.session?.phase, "active");
  assert.equal(m.isSelfDrag(), true);
});

test("アプリ内へのドロップ → Ended(dropped): 閉じるがトーストは出さない", () => {
  const m = new SelfDragMachine();
  const s = begin(m);
  m.onChannel(s.id, { ...started, noPath: 2 });
  m.markDroppedInApp();
  assert.ok(m.session, "drop ではセッションを閉じない (Ended で閉じる)");
  const effs = m.onChannel(s.id, { kind: "ended", result: "dropped" });
  assert.deepEqual(types(effs), ["closed"]);
  assert.equal(m.session, null);
});

test("外へのドロップ: 運べなかった曲があればトースト、無ければ出さない", () => {
  const m = new SelfDragMachine();
  let s = begin(m);
  m.onChannel(s.id, { ...started, noPath: 1, overCap: 500, knownMissing: 2 });
  let effs = m.onChannel(s.id, { kind: "ended", result: "dropped" });
  assert.deepEqual(types(effs), ["closed", "notCarriedToast"]);
  const toast = effs[1];
  assert.equal(toast.type, "notCarriedToast");
  if (toast.type === "notCarriedToast") {
    assert.equal(
      toast.message,
      "503 曲はアプリの外へ運べませんでした (ファイルなし 1 / 1,000 曲を超えたぶん 500 / 見つからない 2)",
    );
  }

  s = begin(m);
  m.onChannel(s.id, started);
  effs = m.onChannel(s.id, { kind: "ended", result: "dropped" });
  assert.deepEqual(types(effs), ["closed"]);
});

test("Ended(cancel) はトーストしない", () => {
  const m = new SelfDragMachine();
  const s = begin(m);
  m.onChannel(s.id, { ...started, noPath: 4 });
  assert.deepEqual(types(m.onChannel(s.id, { kind: "ended", result: "cancel" })), ["closed"]);
});

test("Missing が Ended より先ならトーストに含める。後に来たらトーストを更新する", () => {
  const m = new SelfDragMachine();
  let s = begin(m);
  m.onChannel(s.id, started);
  m.onChannel(s.id, { kind: "missing", count: 2 });
  let effs = m.onChannel(s.id, { kind: "ended", result: "dropped" });
  assert.deepEqual(types(effs), ["closed", "notCarriedToast"]);

  s = begin(m);
  m.onChannel(s.id, { ...started, noPath: 1 });
  effs = m.onChannel(s.id, { kind: "ended", result: "dropped" });
  assert.deepEqual(types(effs), ["closed", "notCarriedToast"]);
  effs = m.onChannel(s.id, { kind: "missing", count: 3 });
  assert.deepEqual(types(effs), ["notCarriedToast"]);
  const t = effs[0];
  if (t.type === "notCarriedToast") {
    assert.equal(t.sessionId, s.id, "同じセッションのトーストを差し替える");
    assert.match(t.message, /^4 曲/);
  }
  // 見つからない曲が 0 なら更新しない。
  s = begin(m);
  m.onChannel(s.id, started);
  m.onChannel(s.id, { kind: "ended", result: "dropped" });
  assert.deepEqual(m.onChannel(s.id, { kind: "missing", count: 0 }), []);
  // アプリ内へのドロップの後の Missing もトーストしない。
  s = begin(m);
  m.onChannel(s.id, started);
  m.markDroppedInApp();
  m.onChannel(s.id, { kind: "ended", result: "dropped" });
  assert.deepEqual(m.onChannel(s.id, { kind: "missing", count: 5 }), []);
});

test("leave ではセッションを閉じない (ウィンドウの外へ出て戻ってくる)", () => {
  // leave はホバー表示を消すだけで、状態機械には入力が無い = セッションはそのまま。
  const m = new SelfDragMachine();
  const s = begin(m);
  m.onChannel(s.id, started);
  assert.equal(m.isSelfDrag(), true);
});

test("NotStarted(noLocalFiles) で PointerEvent の経路へ。それ以外の NotStarted で閉じる", () => {
  const m = new SelfDragMachine();
  let s = begin(m);
  let effs = m.onChannel(s.id, { kind: "notStarted", reason: "noLocalFiles" });
  assert.deepEqual(types(effs), ["switchToPointer"]);
  assert.equal(m.session?.transport, "pointer");
  assert.equal(m.isSelfDrag(), false, "pointer の経路の間の drag-drop イベントは外部のもの");
  assert.deepEqual(types(m.endPointer()), ["closed"]);
  assert.equal(m.session, null);

  for (const reason of ["buttonReleased", "busy"] as const) {
    s = begin(m);
    effs = m.onChannel(s.id, { kind: "notStarted", reason });
    assert.deepEqual(types(effs), ["closed"], reason);
    assert.equal(m.session, null);
  }
  s = begin(m);
  effs = m.onChannel(s.id, { kind: "notStarted", reason: "error", message: "boom" });
  assert.deepEqual(types(effs), ["closed", "errorToast"]);

  // Started の後でもボタンが離されていれば NotStarted で閉じる (Rust は Started を先に送る)。
  s = begin(m);
  m.onChannel(s.id, started);
  assert.deepEqual(types(m.onChannel(s.id, { kind: "notStarted", reason: "buttonReleased" })), ["closed"]);
});

test("見張り: is_drag_active = false でセッションを捨て、続く drop は取り込みに回る", () => {
  const m = new SelfDragMachine();
  const s = begin(m);
  // starting の間は捨てない (Rust がまだ ACTIVE を立てていないかもしれない)。
  assert.deepEqual(m.onActiveAnswer(s.id, false), []);
  m.onChannel(s.id, started);
  assert.deepEqual(m.onActiveAnswer(s.id, true), []);
  assert.deepEqual(types(m.onActiveAnswer(s.id, false)), ["closed"]);
  assert.equal(m.isSelfDrag(), false);
  // 閉じたセッションの遅れた Ended は無視。
  assert.deepEqual(m.onChannel(s.id, { kind: "ended", result: "dropped" }), []);
});

test("starting のまま 3 秒 Started / NotStarted が来なければ閉じる", () => {
  const m = new SelfDragMachine();
  const s = begin(m, [1], 1000);
  assert.deepEqual(m.tick(1000 + STARTING_TIMEOUT_MS - 1), []);
  assert.deepEqual(types(m.tick(1000 + STARTING_TIMEOUT_MS)), ["closed"]);
  assert.equal(m.session, null);
  // active になっていれば時間では閉じない。
  const s2 = begin(m, [1], 0);
  m.onChannel(s2.id, started);
  assert.deepEqual(m.tick(60_000), []);
  void s;
});

test("時間切れの後に Started が来たら開き直す (Rust の ACTIVE が正)。NotStarted / 別のセッション中なら開き直さない", () => {
  const m = new SelfDragMachine();
  const s = begin(m, [1, 2], 0);
  m.tick(STARTING_TIMEOUT_MS);
  assert.equal(m.session, null);
  assert.deepEqual(types(m.onChannel(s.id, { ...started, noPath: 1 })), ["reopened"]);
  assert.equal(m.session?.id, s.id);
  assert.equal(m.session?.phase, "active");
  assert.equal(m.session?.notCarried.noPath, 1);
  assert.equal(m.isSelfDrag(), true);
  assert.deepEqual(types(m.onChannel(s.id, { kind: "ended", result: "cancel" })), ["closed"]);
  assert.deepEqual(m.onChannel(s.id, started), [], "Ended の後の Started で開き直さない");

  // 時間切れの後に NotStarted なら、その後は何もしない。
  const t = begin(m, [1], 0);
  m.tick(STARTING_TIMEOUT_MS);
  assert.deepEqual(m.onChannel(t.id, { kind: "notStarted", reason: "buttonReleased" }), []);
  assert.deepEqual(m.onChannel(t.id, started), []);
  assert.equal(m.session, null);

  // 別のセッションが始まっていたら、そちらを置き換えない。
  const u = begin(m, [1], 0);
  m.tick(STARTING_TIMEOUT_MS);
  const v = begin(m, [2], STARTING_TIMEOUT_MS);
  assert.deepEqual(m.onChannel(u.id, started), []);
  assert.equal(m.session?.id, v.id);
});

test("アプリ内のドロップ先へ渡す trackId 列に件数の上限は無い (1,500 件をそのまま渡す)", () => {
  const m = new SelfDragMachine();
  const ids = Array.from({ length: 1500 }, (_, i) => i + 1);
  const s = begin(m, ids);
  m.onChannel(s.id, { ...started, fileCount: 1000, overCap: 500 });
  assert.equal(m.session?.trackIds.length, 1500);
  assert.deepEqual(m.session?.trackIds, ids);
});

test("新しいセッションは古いものを置き換え、古いセッションの Channel は無視する", () => {
  const m = new SelfDragMachine();
  const a = begin(m);
  const { session: b, effects } = m.begin({ trackIds: [9], source: "crate", sourceIndex: 2 }, 0);
  assert.deepEqual(types(effects), ["closed"]);
  assert.deepEqual(m.onChannel(a.id, { kind: "ended", result: "dropped" }), []);
  assert.equal(m.session?.id, b.id);
  assert.equal(m.session?.sourceIndex, 2);
});

test("運べなかった曲の文言: 0 の項目は出さない。全部 0 なら出さない", () => {
  assert.equal(notCarriedMessage({ noPath: 0, overCap: 0, knownMissing: 0, missing: null }), null);
  assert.equal(
    notCarriedMessage({ noPath: 0, overCap: 0, knownMissing: 1, missing: 2 }),
    "3 曲はアプリの外へ運べませんでした (見つからない 3)",
  );
  assert.equal(
    notCarriedMessage({ noPath: 2, overCap: 0, knownMissing: 0, missing: null }),
    "2 曲はアプリの外へ運べませんでした (ファイルなし 2)",
  );
});
