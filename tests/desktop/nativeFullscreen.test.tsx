// @vitest-environment jsdom
// macOS のフルスクリーンの検知 (docs/ui-spec.md §2.3.2)。
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, test, vi } from "vitest";

const win = vi.hoisted(() => ({
  replies: [] as ((v: boolean) => void)[],
  onResize: null as (() => void) | null,
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isFullscreen: () => new Promise<boolean>((resolve) => win.replies.push(resolve)),
    onResized: async (cb: () => void) => {
      win.onResize = cb;
      return () => {
        win.onResize = null;
      };
    },
  }),
}));

import { useNativeFullscreen } from "../../src/hooks/useNativeFullscreen";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let value: boolean | null = null;
function Probe({ enabled }: { enabled: boolean }) {
  value = useNativeFullscreen(enabled);
  return null;
}
const reply = (i: number, v: boolean) => act(async () => win.replies[i](v));

test("macOS だけサイズ変更のたびに問い合わせ、古い応答では上書きしない", async () => {
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Probe enabled={false} />));
  expect(win.replies.length).toBe(0);
  expect(win.onResize).toBeNull();

  await act(async () => root.render(<Probe enabled />));
  expect(win.replies.length).toBe(1);
  await reply(0, true); // フルスクリーンのまま復元された
  expect(value).toBe(true);

  await act(async () => {
    win.onResize!(); // 解除の途中 (まだ true)
    win.onResize!(); // 解除後
  });
  await reply(2, false);
  await reply(1, true);
  expect(value).toBe(false);

  await act(async () => root.unmount());
  expect(win.onResize).toBeNull();
});
