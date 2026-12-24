import { test } from "vitest";
import { covers } from "behoove";
import assert from "node:assert/strict";
import { fuzzyScore } from "../../src/lib/fuzzy.ts";
import {
  PALETTE_CLOSED,
  activatePalette,
  isPaletteToggleKey,
  paletteCommandIds,
  paletteEntries,
  paletteKeyIntent,
  paletteReducer,
  paletteToggleDecision,
  rankEntries,
  rootEntries,
} from "../../src/lib/commandPalette.ts";
import type { PaletteEntry, PaletteKeyEvent, PaletteState } from "../../src/lib/commandPalette.ts";
import {
  COMMAND_SPECS,
  NO_SELECTION,
  commandEnabled,
  runCommand,
} from "../../src/commands/actions.ts";
import type { CommandContext, CommandUi } from "../../src/commands/actions.ts";
import {
  COMMAND_IDS,
  command,
  commandKeyCombos,
  shortcutRows,
} from "../../src/commands/registry.ts";
import type { CommandId } from "../../src/commands/registry.ts";
import { SHORTCUT_GROUPS } from "../../src/commands/shortcutGroups.ts";
import { activityUi } from "./activityUi.test-stories.ts";
import { commandPalette } from "./commandPalette.test-stories.ts";
import { rating } from "./rating.test-stories.ts";

// ---- フェイクの ctx (API・画面操作の呼び出しを記録する) ----

function fakeContext(over: Partial<CommandContext> = {}) {
  const calls: string[] = [];
  const rec =
    (name: string, result: unknown = undefined) =>
    (...args: unknown[]) => {
      calls.push(`${name}(${args.map((a) => JSON.stringify(a)).join(",")})`);
      return result;
    };
  const recAsync =
    (name: string, result: unknown = undefined) =>
    async (...args: unknown[]) =>
      rec(name, result)(...args);
  const ui = new Proxy({} as CommandUi, {
    get: (_t, prop: string) => {
      if (prop === "hasHandler") return () => true;
      if (prop === "invokeHandler") return rec("invokeHandler", true);
      return rec(prop);
    },
  });
  const ctx: CommandContext = {
    selectedTrackIds: [],
    viewMode: "library",
    displayMode: "list",
    selectedPlaylistId: null,
    playlists: [
      { playlistId: 1, name: "Warmup", isFolder: false, isSmart: false },
      { playlistId: 2, name: "Peak Time", isFolder: false, isSmart: false },
      { playlistId: 3, name: "Smart 5★", isFolder: false, isSmart: true },
      { playlistId: 4, name: "Gigs", isFolder: true, isSmart: false },
    ],
    recentPlaylistIds: [2],
    rightRailVisible: true,
    crateCount: 0,
    currentTrackId: null,
    isPlaying: false,
    api: {
      ensureNormalPlay: recAsync("ensureNormalPlay"),
      setQueue: recAsync("setQueue"),
      playTrack: recAsync("playTrack"),
      enqueueTracks: recAsync("enqueueTracks"),
      enqueueTracksNext: recAsync("enqueueTracksNext"),
      setTracksRating: recAsync("setTracksRating"),
      addTracksToPlaylist: async (playlistId: number, ids: number[]) => {
        rec("addTracksToPlaylist")(playlistId, ids);
        return ids.length;
      },
      analyzeTracks: recAsync("analyzeTracks"),
      pause: recAsync("pause"),
      resume: recAsync("resume"),
      playPrev: recAsync("playPrev"),
      playNext: recAsync("playNext"),
    },
    ui,
    notify: rec("notify"),
    ...over,
  };
  return { ctx, calls };
}

const keyEv = (key: string, mods: Partial<PaletteKeyEvent> = {}): PaletteKeyEvent => ({
  key,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  shiftKey: false,
  ...mods,
});

/** キー 1 つをパレットに送る (コンポーネントの onKeyDown と同じ流れ)。実行する処理があれば返す。 */
function pressKey(state: PaletteState, ctx: CommandContext, e: PaletteKeyEvent) {
  const entries = paletteEntries(state, ctx);
  const intent = paletteKeyIntent(e, state, entries.length);
  if (!intent) return { state, run: null };
  if (intent.type === "activate") return activatePalette(state, entries);
  return { state: paletteReducer(state, intent), run: null };
}

const typeQuery = (state: PaletteState, query: string) =>
  paletteReducer(state, { type: "setQuery", query });

// ---- fuzzy ----

test("fuzzy: サブシーケンスなら一致、順序が違えば不一致", () => {
  covers(commandPalette.stories.findsByLabelOrAlias);
  assert.notEqual(fuzzyScore("fsm", "find similar"), null);
  assert.equal(fuzzyScore("msf", "find similar"), null);
  assert.equal(fuzzyScore("", "anything"), 0);
});

test("fuzzy: 先頭一致・単語頭・連続一致が上", () => {
  const prefix = fuzzyScore("sim", "similar")!;
  const wordStart = fuzzyScore("sim", "find similar")!;
  const scattered = fuzzyScore("sim", "sync library item")!;
  assert.ok(prefix > wordStart, `${prefix} > ${wordStart}`);
  assert.ok(wordStart > scattered, `${wordStart} > ${scattered}`);
  // 大文字小文字は区別しない。
  assert.equal(fuzzyScore("SIM", "Similar"), fuzzyScore("sim", "similar"));
});

test("fuzzy: 部分文字列は必ず一致する (後ろの単語の頭へ飛んで取りこぼさない)", () => {
  covers(commandPalette.stories.findsByLabelOrAlias);
  // 以前の実装はこれらをすべて null にしていた。
  const cases: [string, string][] = [
    ["ab", "xab a"],
    ["mer", "Summer Mix"],
    ["mm", "Summer Mix"],
    ["store", "restore smart playlist"],
    ["xport", "export itunes xml"],
    ["pen", "open playlist"],
  ];
  for (const [q, t] of cases) assert.notEqual(fuzzyScore(q, t), null, `${q} in ${t}`);
  // 部分文字列でも、単語の頭からの一致のほうが上。
  assert.ok(fuzzyScore("mix", "Summer Mix")! > fuzzyScore("mer", "Summer Mix")!);
});

test("fuzzy: 登録コマンドのラベル・別名のどの部分文字列でも一致する", () => {
  covers(commandPalette.stories.findsByLabelOrAlias);
  const texts = new Set<string>();
  for (const id of COMMAND_IDS) {
    const meta = command(id);
    texts.add(meta.label);
    for (const k of meta.keywords ?? []) texts.add(k);
  }
  texts.add("Summer Mix");
  const misses: string[] = [];
  for (const t of texts) {
    for (let i = 0; i < t.length; i++) {
      for (let j = i + 1; j <= t.length; j++) {
        const sub = t.slice(i, j);
        if (sub.trim() === "") continue;
        if (fuzzyScore(sub, t) === null) misses.push(`${JSON.stringify(sub)} in ${JSON.stringify(t)}`);
      }
    }
  }
  assert.deepEqual(misses.slice(0, 10), []);
});

test("fuzzy: 飛び飛びのサブシーケンスも、どの当て方でも一致する", () => {
  covers(commandPalette.stories.findsByLabelOrAlias);
  // 先頭から貪欲に当てると失敗し、別の当て方なら成立する例。
  assert.notEqual(fuzzyScore("aab", "a xa ab"), null);
  assert.notEqual(fuzzyScore("sp", "s xs p"), null);
  assert.equal(fuzzyScore("ba", "ab"), null);
});

test("fuzzy: 貼り付けた長いクエリでも、全候補の絞り込みがすぐ終わる", () => {
  covers(commandPalette.stories.findsByLabelOrAlias);
  const { ctx } = fakeContext({ selectedTrackIds: [1] });
  const long = "あいうえお playlist ".repeat(200); // 約 3400 文字
  const playlists = Array.from({ length: 3000 }, (_, i) => ({
    playlistId: i + 1,
    name: `Playlist ${i} ${"x".repeat(i % 40)}`,
    isFolder: false,
    isSmart: false,
  }));
  const t0 = performance.now();
  const root = paletteEntries(typeQuery({ ...PALETTE_CLOSED, open: true }, long), ctx);
  let state: PaletteState = { ...PALETTE_CLOSED, open: true };
  state = paletteReducer(state, { type: "push", commandId: "addToPlaylist", title: "プレイリストに追加…" });
  const choices = paletteEntries(typeQuery(state, long), { ...ctx, playlists, recentPlaylistIds: [] });
  const elapsed = performance.now() - t0;
  assert.equal(root.length, 0);
  assert.equal(choices.length, 0);
  // 以前は 3000 件の候補で 3〜5 秒かかっていた (並列実行の揺れを見込んで余裕を持たせる)。
  assert.ok(elapsed < 1500, `${elapsed}ms`);
  // 長いだけで一致しうるもの (text より短いクエリ) は従来どおり一致する。
  assert.notEqual(fuzzyScore("a".repeat(50), "a".repeat(60)), null);
  assert.equal(fuzzyScore("a".repeat(61), "a".repeat(60)), null);
});

test("二段階: プレイリスト名の途中の文字 (mer) でも Summer Mix を絞り込める", () => {
  const { ctx } = fakeContext({
    selectedTrackIds: [1],
    playlists: [
      { playlistId: 1, name: "Summer Mix", isFolder: false, isSmart: false },
      { playlistId: 2, name: "Warmup", isFolder: false, isSmart: false },
    ],
    recentPlaylistIds: [],
  });
  let state: PaletteState = { ...PALETTE_CLOSED, open: true };
  state = paletteReducer(state, { type: "push", commandId: "addToPlaylist", title: "プレイリストに追加…" });
  state = typeQuery(state, "mer");
  const labels = paletteEntries(state, ctx).map((e) => e.label);
  assert.ok(labels.includes("Summer Mix"), labels.join(","));
});

test("順位: sim → 似た曲を探す が先頭", () => {
  covers(commandPalette.stories.findsByLabelOrAlias);
  const { ctx } = fakeContext({ selectedTrackIds: [10] });
  const list = paletteEntries(typeQuery({ ...PALETTE_CLOSED, open: true }, "sim"), ctx);
  assert.equal(list[0].commandId, "findSimilar");
});

test("順位: 別名 (英語) とラベル (日本語) の両方で引ける", () => {
  covers(commandPalette.stories.findsByLabelOrAlias);
  const { ctx } = fakeContext({ selectedTrackIds: [10] });
  const open = { ...PALETTE_CLOSED, open: true };
  assert.equal(paletteEntries(typeQuery(open, "get info"), ctx)[0].commandId, "getInfo");
  assert.equal(paletteEntries(typeQuery(open, "設定"), ctx)[0].commandId, "openSettings");
  assert.equal(paletteEntries(typeQuery(open, "prepare gig"), ctx)[0].commandId, "gigReadiness");
});

test("順位: 使えない候補は一致度が高くても使える候補の後ろ", () => {
  covers(commandPalette.stories.unavailableCommandsDoNotRun);
  const entry = (key: string, label: string, disabled: boolean): PaletteEntry => ({
    key,
    label,
    keys: [],
    keywords: [],
    disabledReason: disabled ? "x" : null,
    hasChoices: false,
    destructive: false,
    run: () => {},
  });
  const ranked = rankEntries([entry("a", "similar", true), entry("b", "find similar things", false)], "sim");
  assert.deepEqual(
    ranked.map((e) => e.key),
    ["b", "a"],
  );
});

// ---- enabled / disabled ----

test("選択が無いと曲のコマンドは無効 (理由つき)、選択があれば有効", () => {
  covers(commandPalette.stories.unavailableCommandsDoNotRun);
  const trackCommands: CommandId[] = [
    "play",
    "preview",
    "rate",
    "addToCrate",
    "addToPlaylist",
    "analyze",
    "findSimilar",
    "getInfo",
    "addTag",
    "convert",
    "deleteTracks",
  ];
  const none = fakeContext().ctx;
  const some = fakeContext({ selectedTrackIds: [1, 2] }).ctx;
  for (const id of trackCommands) {
    assert.equal(commandEnabled(id, none), NO_SELECTION, id);
    assert.equal(commandEnabled(id, some), true, id);
  }
  // 選択に関係ないコマンドは常に有効。
  assert.equal(commandEnabled("goInbox", none), true);
  assert.equal(commandEnabled("openSettings", none), true);
});

test("無効なコマンドもパレットには出る (グレーアウト用の理由つき)・実行はしない", async () => {
  covers(commandPalette.stories.unavailableCommandsDoNotRun);
  const { ctx, calls } = fakeContext();
  const entries = rootEntries(ctx);
  const similar = entries.find((e) => e.commandId === "findSimilar")!;
  assert.equal(similar.disabledReason, NO_SELECTION);
  const r = activatePalette({ ...PALETTE_CLOSED, open: true, index: entries.indexOf(similar) }, entries);
  assert.equal(r.run, null);
  assert.equal(r.state.open, true);
  assert.equal(await runCommand("findSimilar", ctx), false);
  assert.deepEqual(calls, []);
});

test("その他の有効条件: Smooth は Crate 3 曲以上・右ペイン・表示モード", () => {
  covers(commandPalette.stories.unavailableCommandsDoNotRun);
  assert.notEqual(commandEnabled("smoothCrate", fakeContext({ crateCount: 2 }).ctx), true);
  assert.equal(commandEnabled("smoothCrate", fakeContext({ crateCount: 3 }).ctx), true);
  assert.notEqual(commandEnabled("toggleRightPane", fakeContext({ rightRailVisible: true }).ctx), true);
  assert.equal(commandEnabled("hideRightPane", fakeContext({ rightRailVisible: true }).ctx), true);
  assert.notEqual(commandEnabled("showList", fakeContext({ displayMode: "list" }).ctx), true);
  assert.equal(commandEnabled("showAlbums", fakeContext({ displayMode: "list" }).ctx), true);
  assert.notEqual(commandEnabled("showAlbums", fakeContext({ viewMode: "artists" }).ctx), true);
});

// ---- 二段階 ----

test("二段階: プレイリストに追加… → プレイリストを選ぶと addTracksToPlaylist が正しい引数で呼ばれる", async () => {
  covers(commandPalette.stories.goesThroughSecondStep, commandPalette.stories.addToPlaylistChoices);
  const { ctx, calls } = fakeContext({ selectedTrackIds: [7, 8] });
  let state: PaletteState = paletteReducer(PALETTE_CLOSED, { type: "open" });
  state = typeQuery(state, "add to playlist");
  let r = pressKey(state, ctx, keyEv("Enter"));
  assert.equal(r.run, null, "1 段目では実行しない");
  state = r.state;
  assert.equal(state.stack.length, 1);
  assert.equal(state.stack[0].commandId, "addToPlaylist");
  assert.equal(state.query, "");

  // 候補はフォルダ・スマートを除き、前回入れたプレイリストが先頭。
  const choices = paletteEntries(state, ctx);
  assert.deepEqual(
    choices.map((c) => c.label),
    ["Peak Time", "Warmup"],
  );

  state = typeQuery(state, "warm");
  r = pressKey(state, ctx, keyEv("Enter"));
  assert.equal(r.state.open, false, "実行したら閉じる");
  assert.ok(r.run);
  await r.run!(ctx);
  assert.ok(calls.includes("addTracksToPlaylist(1,[7,8])"), calls.join("\n"));
  assert.ok(calls.includes("rememberPlaylist(1)"));
  assert.ok(calls.includes("libraryChanged()"));
  // 成功はここでは知らせない: 操作履歴の記録のトーストが出る (戻せないときも要約だけの成功トースト。
  // lib/activity.ts の activityToastView、#126)。二重に出さない。
  assert.ok(!calls.some((c) => c.startsWith('notify("success"')));
});

test("二段階: Backspace (空欄) / Esc で 1 段戻り、元のクエリに戻る。最初の段の Esc で閉じる", () => {
  covers(commandPalette.stories.goesThroughSecondStep);
  const { ctx } = fakeContext({ selectedTrackIds: [7] });
  let state = typeQuery(paletteReducer(PALETTE_CLOSED, { type: "open" }), "rating");
  state = pressKey(state, ctx, keyEv("Enter")).state;
  assert.equal(state.stack[0]?.commandId, "rate");
  assert.equal(paletteEntries(state, ctx).length, 6); // ★5 … 0

  // クエリがあるうちの Backspace は文字の削除 (入力欄に任せる)。
  state = typeQuery(state, "3");
  assert.equal(paletteKeyIntent(keyEv("Backspace"), state, 1), null);
  state = typeQuery(state, "");
  state = pressKey(state, ctx, keyEv("Backspace")).state;
  assert.equal(state.stack.length, 0);
  assert.equal(state.query, "rating");

  state = pressKey(state, ctx, keyEv("Enter")).state;
  state = pressKey(state, ctx, keyEv("Escape")).state;
  assert.equal(state.stack.length, 0);
  assert.equal(state.open, true);
  state = pressKey(state, ctx, keyEv("Escape")).state;
  assert.equal(state.open, false);
});

test("二段階: Rating → ★4 で選択曲に rating 80 を付ける", async () => {
  covers(rating.stories.starScale, commandPalette.stories.goesThroughSecondStep);
  const { ctx, calls } = fakeContext({ selectedTrackIds: [5, 6] });
  let state = typeQuery(paletteReducer(PALETTE_CLOSED, { type: "open" }), "rating");
  state = pressKey(state, ctx, keyEv("Enter")).state;
  state = typeQuery(state, "4");
  const r = pressKey(state, ctx, keyEv("Enter"));
  await r.run!(ctx);
  assert.ok(calls.includes("setTracksRating([5,6],80)"), calls.join("\n"));
  assert.ok(calls.includes("libraryChanged()"));
});

// ---- 破壊的な操作 ----

test("削除は確認 UI を開くだけで、API を直接呼ばない", async () => {
  covers(commandPalette.stories.deleteAsksForConfirmation);
  const { ctx, calls } = fakeContext({ selectedTrackIds: [3, 4] });
  assert.equal(COMMAND_SPECS.deleteTracks?.destructive, true);
  const state = typeQuery(paletteReducer(PALETTE_CLOSED, { type: "open" }), "delete");
  const r = pressKey(state, ctx, keyEv("Enter"));
  assert.ok(r.run);
  await r.run!(ctx);
  assert.deepEqual(calls, ["confirmDeleteTracks([3,4])"]);
});

// ---- ショートカット表示 ----

test("パレットのキー表記は registry と同じ、ShortcutHelp にも同じキー・ラベルで載っている", () => {
  const { ctx } = fakeContext({ selectedTrackIds: [1] });
  const entries = rootEntries(ctx);
  const helpRows = SHORTCUT_GROUPS.flatMap((g) => g.items);
  const helpHas = (keys: string[]) => helpRows.some((r) => JSON.stringify(r.keys) === JSON.stringify(keys));

  for (const e of entries) {
    const id = e.commandId!;
    assert.deepEqual(e.keys, commandKeyCombos(id), id);
    // キーのあるコマンドは、一覧にも同じキー列で載っている。
    for (const combo of e.keys) assert.ok(helpHas(combo), `${id}: ${combo.join("+")} が一覧に無い`);
  }

  // ラベルを上書きしていない行は registry のラベルそのもの。
  for (const id of ["togglePlay", "prevTrack", "nextTrack", "focusSearch", "getInfo", "railCrate"] as const) {
    for (const row of shortcutRows(id)) {
      assert.ok(
        helpRows.some((r) => r.label === row.label && JSON.stringify(r.keys) === JSON.stringify(row.keys)),
        id,
      );
    }
  }
  // 既存のショートカットがキー表記を持つ (表示が一致するよう registry に寄せたもの)。
  const expectKeys: [CommandId, string[]][] = [
    ["focusSearch", ["/"]],
    ["togglePlay", ["Space"]],
    ["play", ["Enter"]],
    ["prevTrack", ["J"]],
    ["nextTrack", ["K"]],
    ["toggleShuffle", ["S"]],
    ["cycleRepeat", ["R"]],
    ["toggleAudition", ["A"]],
    ["openShortcutHelp", ["?"]],
  ];
  for (const [id, keys] of expectKeys) assert.deepEqual(commandKeyCombos(id)[0], keys, id);
  assert.equal(commandKeyCombos("focusSearch").length, 2); // / と Ctrl/Cmd+F
  // パレット自身のキー (Ctrl/Cmd+K) は一覧に載り、パレットの候補には出さない。
  assert.ok(helpHas(commandKeyCombos("openCommandPalette")[0]));
  assert.ok(!paletteCommandIds().includes("openCommandPalette"));
});

test("登録したコマンドは全部ラベルとアイコンを持ち、パレット対象は実行か次の候補を持つ", () => {
  for (const id of COMMAND_IDS) {
    const meta = command(id);
    assert.ok(meta.label.length > 0 && meta.icon.length > 0, id);
  }
  for (const id of paletteCommandIds()) {
    const spec = COMMAND_SPECS[id]!;
    assert.ok(!!spec.run !== !!spec.choices, `${id}: run と choices のどちらか一方`);
  }
});

// ---- 開閉キー ----

test("Ctrl/Cmd+K だけがパレットの開閉。単独の K・Shift / Alt 付きは対象外", () => {
  covers(commandPalette.stories.toggleWithCtrlK, commandPalette.stories.staysClosedOverDialogs);
  const ev = (mods: Partial<PaletteKeyEvent>, key = "k") => ({ ...keyEv(key), ...mods });
  assert.equal(isPaletteToggleKey(ev({ ctrlKey: true })), true);
  assert.equal(isPaletteToggleKey(ev({ metaKey: true }, "K")), true);
  assert.equal(isPaletteToggleKey(ev({})), false); // 単独の K は「次の曲」
  assert.equal(isPaletteToggleKey(ev({ ctrlKey: true, shiftKey: true })), false);
  assert.equal(isPaletteToggleKey(ev({ ctrlKey: true, altKey: true })), false);
  assert.equal(paletteToggleDecision(false, false), "open");
  assert.equal(paletteToggleDecision(true, true), "close");
  assert.equal(paletteToggleDecision(false, true), "ignore");
});

test("↑↓ は折り返して移動、Ctrl+N / Ctrl+P も同じ。IME 変換中の Enter は実行しない", () => {
  covers(commandPalette.stories.choosesByKeyboard);
  let state: PaletteState = { ...PALETTE_CLOSED, open: true };
  const move = (e: PaletteKeyEvent) => {
    const i = paletteKeyIntent(e, state, 3)!;
    state = paletteReducer(state, i as Parameters<typeof paletteReducer>[1]);
  };
  move(keyEv("ArrowUp"));
  assert.equal(state.index, 2);
  move(keyEv("ArrowDown"));
  assert.equal(state.index, 0);
  move(keyEv("n", { ctrlKey: true }));
  assert.equal(state.index, 1);
  move(keyEv("p", { ctrlKey: true }));
  assert.equal(state.index, 0);
  assert.equal(paletteKeyIntent(keyEv("Enter", { isComposing: true }), state, 3), null);
  // WebKit (macOS) は変換を確定する Enter を isComposing = false・keyCode 229 で届ける。
  assert.equal(paletteKeyIntent(keyEv("Enter", { keyCode: 229 }), state, 3), null);
  assert.equal(paletteKeyIntent(keyEv("ArrowDown", { keyCode: 229 }), state, 3), null);
  assert.deepEqual(paletteKeyIntent(keyEv("Enter", { keyCode: 13 }), state, 3), { type: "activate" });
  // 入力中に setQuery すると先頭へ戻る。
  state = paletteReducer({ ...state, index: 2 }, { type: "setQuery", query: "x" });
  assert.equal(state.index, 0);
});

// ---- 結合: キーボードだけで 開く → 絞り込む → 選ぶ → 実行 → 閉じる ----

test("キーボードだけで: Ctrl+K → 「sim」→ ↓↑ → Enter で似た曲を探す → 閉じる", async () => {
  covers(commandPalette.stories.choosesByKeyboard);
  const { ctx, calls } = fakeContext({ selectedTrackIds: [42, 43] });
  assert.equal(isPaletteToggleKey(keyEv("k", { ctrlKey: true })), true);
  let state = paletteReducer(PALETTE_CLOSED, {
    type: paletteToggleDecision(false, false) === "open" ? "open" : "close",
  });
  assert.equal(state.open, true);
  for (const ch of "sim") state = typeQuery(state, state.query + ch);
  state = pressKey(state, ctx, keyEv("ArrowDown")).state;
  state = pressKey(state, ctx, keyEv("ArrowUp")).state;
  const r = pressKey(state, ctx, keyEv("Enter"));
  assert.equal(r.state.open, false);
  assert.deepEqual(r.state, PALETTE_CLOSED);
  await r.run!(ctx);
  assert.deepEqual(calls, ["findSimilar(42)"]);
});

test("キーボードだけで: 再生 → 試聴を抜けて選択の先頭を再生 (Enter キーと同じ処理)", async () => {
  const { ctx, calls } = fakeContext({ selectedTrackIds: [9, 10] });
  let state = paletteReducer(PALETTE_CLOSED, { type: "open" });
  state = typeQuery(state, "再生");
  const list = paletteEntries(state, ctx);
  assert.equal(list[0].commandId, "play");
  const r = pressKey(state, ctx, keyEv("Enter"));
  await r.run!(ctx);
  assert.deepEqual(calls, ["ensureNormalPlay()", "playTrack(9)"]);

  // ショートカット (App の Enter) は同じコマンドを runCommand で呼ぶ。
  const other = fakeContext({ selectedTrackIds: [9, 10] });
  assert.equal(await runCommand("play", other.ctx), true);
  assert.deepEqual(other.calls, calls);
});

test("ツールバーの処理 (取り込み等) は登録された実処理を呼ぶ", async () => {
  const { ctx, calls } = fakeContext();
  const state = typeQuery(paletteReducer(PALETTE_CLOSED, { type: "open" }), "import files");
  const r = pressKey(state, ctx, keyEv("Enter"));
  await r.run!(ctx);
  assert.deepEqual(calls, ['invokeHandler("importFiles")']);
});

test("M3U8 に書き出し (#290): 表示中のプレイリスト (スマート可) だけ、フォルダ・ライブラリ表示では無効", async () => {
  const off = (over: Partial<CommandContext>) => commandEnabled("exportM3u", fakeContext(over).ctx);
  assert.equal(off({ viewMode: "library", selectedPlaylistId: 1 }), "プレイリストを表示してください");
  assert.equal(off({ viewMode: "playlist", selectedPlaylistId: 4 }), "フォルダは書き出せません");
  assert.equal(off({ viewMode: "playlist", selectedPlaylistId: 3 }), true);
  const { ctx, calls } = fakeContext({ viewMode: "playlist", selectedPlaylistId: 2 });
  assert.equal(await runCommand("exportM3u", ctx), true);
  assert.deepEqual(calls, ["openM3uExport(2)"]);
});

// ---- 元に戻す (#126) ----

test("undo: パレットから直近の操作を戻す (実処理は ui.undoLatest)、Ctrl/Cmd+Z は一覧に載る", async () => {
  covers(activityUi.stories.undoCommandRevertsLatestDesktop);
  const { ctx, calls } = fakeContext();
  assert.ok(paletteCommandIds().includes("undo"));
  assert.equal(commandEnabled("undo", ctx), true);
  await runCommand("undo", ctx);
  assert.deepEqual(calls, ["undoLatest()"]);
  assert.deepEqual(commandKeyCombos("undo")[0].slice(1), ["Z"]);
  const helpRows = SHORTCUT_GROUPS.flatMap((g) => g.items);
  assert.ok(helpRows.some((r) => JSON.stringify(r.keys) === JSON.stringify(commandKeyCombos("undo")[0])));
});
