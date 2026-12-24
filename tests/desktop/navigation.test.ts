import { test } from "vitest";
import { covers } from "behoove";
import assert from "node:assert/strict";
import { goView, openPlaylist } from "../../src/lib/navigation.ts";
import {
  hasCommandHandler,
  invokeCommandHandler,
  registerCommandHandler,
} from "../../src/commands/handlers.ts";
import { shortcuts } from "./shortcuts.test-stories.ts";

function fakeStore() {
  const calls: string[] = [];
  return {
    calls,
    exitTriage: () => calls.push("exitTriage"),
    setViewMode: (m: string) => calls.push(`view:${m}`),
    setSelectedPlaylistId: (id: number | null) => calls.push(`playlist:${id}`),
    setSearchQuery: (q: string) => calls.push(`query:${JSON.stringify(q)}`),
  };
}

test("goView: Triage を閉じ、プレイリスト選択と検索を解除してビューを切り替える", () => {
  covers(shortcuts.stories.clearsSearch);
  const s = fakeStore();
  goView(s, "inbox");
  assert.deepEqual(s.calls, ["exitTriage", "view:inbox", "playlist:null", 'query:""']);
});

test("openPlaylist: プレイリスト表示にして ID を選ぶ", () => {
  const s = fakeStore();
  openPlaylist(s, 12);
  assert.deepEqual(s.calls, ["exitTriage", "view:playlist", "playlist:12", 'query:""']);
});

test("commandHandlers: 登録したものだけ呼べ、解除後は呼べない (別の登録は外さない)", () => {
  let n = 0;
  const off = registerCommandHandler("rescanFiles", () => n++);
  assert.equal(hasCommandHandler("rescanFiles"), true);
  assert.equal(invokeCommandHandler("rescanFiles"), true);
  const off2 = registerCommandHandler("rescanFiles", () => (n += 10));
  off(); // 古い登録の解除は新しい登録を外さない
  assert.equal(invokeCommandHandler("rescanFiles"), true);
  assert.equal(n, 11);
  off2();
  assert.equal(invokeCommandHandler("rescanFiles"), false);
});
