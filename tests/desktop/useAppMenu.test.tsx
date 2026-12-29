// @vitest-environment jsdom
// macOS のメニューバーのコマンドの受け取り (docs/headless/design.md §4d)。
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, expect, test, vi } from "vitest";

const bridge = vi.hoisted(() => ({
  isTauri: true,
  isMac: true,
  log: [] as string[],
  emit: null as ((id: string) => void) | null,
  pending: null as string | null,
}));
vi.mock("../../src/lib/env", () => ({
  get isTauri() {
    return bridge.isTauri;
  },
}));
vi.mock("../../src/commands/registry", () => ({
  get IS_MAC() {
    return bridge.isMac;
  },
}));
vi.mock("../../src/api/appMenu", () => ({
  onMenuCommand: async (cb: (id: string) => void) => {
    bridge.log.push("listen");
    bridge.emit = cb;
    return () => {
      bridge.emit = null;
    };
  },
  takePendingMenuCommand: async () => {
    bridge.log.push("take");
    return bridge.pending;
  },
}));

import { useAppMenu } from "../../src/hooks/useAppMenu";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function Probe({ onCommand }: { onCommand: (id: string) => void }) {
  useAppMenu(onCommand);
  return null;
}

beforeEach(() => {
  Object.assign(bridge, { isTauri: true, isMac: true, log: [], emit: null, pending: null });
});

test("購読してから、先に選ばれていたコマンドを受け取る。以後は最新のハンドラへ渡す", async () => {
  bridge.pending = "openSettings";
  const first = vi.fn();
  const second = vi.fn();
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Probe onCommand={first} />));
  expect(bridge.log).toEqual(["listen", "take"]);
  expect(first.mock.calls).toEqual([["openSettings"]]);

  await act(async () => root.render(<Probe onCommand={second} />));
  bridge.emit!("goInbox");
  expect(first).toHaveBeenCalledTimes(1);
  expect(second.mock.calls).toEqual([["goInbox"]]);
  // 描き直しでは購読し直さない。
  expect(bridge.log).toEqual(["listen", "take"]);

  await act(async () => root.unmount());
  expect(bridge.emit).toBeNull();
});

test("macOS のデスクトップ版でなければ何もしない", async () => {
  for (const off of [{ isMac: false }, { isTauri: false }]) {
    Object.assign(bridge, { isTauri: true, isMac: true }, off);
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Probe onCommand={vi.fn()} />));
    await act(async () => root.unmount());
  }
  expect(bridge.log).toEqual([]);
});
