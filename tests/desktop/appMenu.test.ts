/**
 * macOS のメニューバー (docs/ui-spec.md §2.8) と、フロントのコマンドの突き合わせ。
 * 項目の一覧は Rust (src-tauri/src/app_menu/logic.rs) にあるので、ファイルを読んで確かめる。
 */
import { readFileSync } from "node:fs";
import { expect, test, vi } from "vitest";
import { COMMAND_SPECS, type CommandContext } from "../../src/commands/actions";
import { command, COMMAND_IDS, type CommandId } from "../../src/commands/registry";
import { isAppMenuKey, planMenuCommand } from "../../src/lib/appMenu";

const source = readFileSync(new URL("../../src-tauri/src/app_menu/logic.rs", import.meta.url), "utf8")
  .split("\n")
  .filter((line) => !line.trimStart().startsWith("//"))
  .join("\n");
const ITEMS = [...source.matchAll(/\bitem\("(\w+)", "([^"]+)", (?:None|Some\("CmdOrCtrl\+([^"]+)"\))\)/g)].map(
  ([, id, label, key]) => ({ id: id as CommandId, label, key: key as string | undefined }),
);

const ctx = (over: Partial<CommandContext> = {}): CommandContext =>
  ({
    selectedTrackIds: [],
    viewMode: "library",
    displayMode: "list",
    playlists: [],
    rightRailVisible: false,
    ui: { hasHandler: () => true, invokeHandler: vi.fn(() => true) },
    ...over,
  }) as unknown as CommandContext;

test("メニューバーの項目はすべて、そのまま実行できる登録済みのコマンド", () => {
  // 正規表現が一覧を拾えていること (書き方を変えたら気付くように、定義の数と比べる)。
  expect(ITEMS.length).toBe([...source.matchAll(/\bitem\(\s*"/g)].length);
  expect(ITEMS.length).toBeGreaterThan(20);
  for (const { id } of ITEMS) {
    expect(COMMAND_IDS, id).toContain(id);
    expect(COMMAND_SPECS[id]?.run, id).toBeTypeOf("function");
    // 選択中の曲に対する操作は、画面を見ずに選べるメニューバーには置かない。
    expect(command(id).group, id).not.toBe("track");
  }
});

test("メニューに出すキーは、フロントのショートカットと同じ", () => {
  const withKey = ITEMS.filter((i) => i.key);
  expect(withKey.length).toBeGreaterThan(0);
  for (const { id, key } of withKey) {
    const meta = command(id);
    const combos = [meta.keys, ...(meta.altKeys ?? [])].map((c) => c?.join("+").toLowerCase());
    expect(combos, id).toContain(`mod+${key}`);
    const ev = { key: key!, metaKey: true, ctrlKey: false, altKey: false, shiftKey: false };
    expect(isAppMenuKey(ev), id).toBe(true);
    // Windows / Linux のショートカット (Ctrl) と、修飾キー無しには関わらない。
    expect(isAppMenuKey({ ...ev, metaKey: false, ctrlKey: true })).toBe(false);
    expect(isAppMenuKey({ ...ev, metaKey: false })).toBe(false);
  }
  const extra = [..."abcdefghijklmnopqrstuvwxyz0123456789,./;[]"].filter((key) =>
    isAppMenuKey({ key, metaKey: true, ctrlKey: false, altKey: false, shiftKey: false }),
  );
  expect(extra.sort()).toEqual(withKey.map((i) => i.key).sort());
});

test("右ペインの項目は、出ていれば隠すコマンドになる", () => {
  const plan = (visible: boolean) =>
    planMenuCommand("toggleRightPane", { dialogOpen: false, context: ctx({ rightRailVisible: visible }) });
  expect(plan(false)).toEqual({ kind: "run", id: "toggleRightPane" });
  expect(plan(true)).toEqual({ kind: "run", id: "hideRightPane" });
});

test("ダイアログが開いているあいだは再生の操作だけ実行し、ほかは理由を出す", () => {
  const plan = (id: string) => planMenuCommand(id, { dialogOpen: true, context: ctx() });
  expect(plan("openSettings").kind).toBe("notify");
  expect(plan("goInbox").kind).toBe("notify");
  expect(plan("toggleShuffle")).toEqual({ kind: "run", id: "toggleShuffle" });
});

test("使えないコマンドは理由を出し、知らない id は無視する", () => {
  const env = { dialogOpen: false, context: ctx({ viewMode: "artists" }) };
  expect(planMenuCommand("showAlbums", env)).toEqual({
    kind: "notify",
    message: "アルバム表示: この画面では切り替えられません",
  });
  expect(planMenuCommand("nope", env)).toEqual({ kind: "ignore" });
  // 二段階のコマンドは、メニューからは実行できない。
  expect(planMenuCommand("openPlaylist", env)).toEqual({ kind: "ignore" });
});
