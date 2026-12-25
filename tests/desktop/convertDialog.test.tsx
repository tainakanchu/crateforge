// @vitest-environment jsdom
/**
 * 変換ダイアログの「形式」の選択肢を確かめる。
 * - 「置き換え」では Opus を選べない (アプリで再生できない)。「書き出し」では選べる
 * - 書き出しで Opus を選んだまま「置き換え」に切り替えると MP3 に戻り、Opus のまま実行しない
 */
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { ConvertMode } from "../../src/types";

const convertApi = vi.hoisted(() => ({
  convertTracks: vi.fn(async () => {}),
  convertReplaceTracks: vi.fn(async () => "job-1"),
  onConvertProgress: vi.fn(async () => () => {}),
  onConvertReplaceProgress: vi.fn(async () => () => {}),
}));
vi.mock("../../src/api/convert", () => convertApi);
vi.mock("../../src/api/library", () => ({ getTracksByIds: vi.fn(async () => []) }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

beforeAll(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
});

let root: Root | null = null;
let container: HTMLDivElement | null = null;

async function mount(initialMode: ConvertMode) {
  const { ConvertDialog } = await import("../../src/components/ConvertDialog");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(
      <ConvertDialog trackIds={[1]} initialMode={initialMode} onClose={() => {}} onLibraryChanged={() => {}} />,
    );
  });
}

/** 見出し (「方式」「形式」) の行にあるセレクト。 */
function selectOf(label: string): HTMLSelectElement {
  const row = Array.from(container!.querySelectorAll("label")).find(
    (l) => l.querySelector("span")?.textContent === label,
  );
  return row!.querySelector("select")!;
}

const formats = () => Array.from(selectOf("形式").options).map((o) => o.value);

async function choose(label: string, value: string) {
  const select = selectOf(label);
  await act(async () => {
    select.value = value;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

async function start() {
  await act(async () => {
    container!.querySelector<HTMLButtonElement>(".modal-footer .primary")!.click();
  });
}

beforeEach(() => {
  vi.clearAllMocks();
});

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

test("「置き換え」の形式に Opus は出ず、「書き出し」に切り替えると出る", async () => {
  await mount("replace");
  expect(formats()).toEqual(["mp3", "aac", "flac", "alac", "wav"]);
  await choose("方式", "export");
  expect(formats()).toEqual(["mp3", "aac", "opus", "flac", "alac", "wav"]);
});

test("書き出しで Opus を選んだまま「置き換え」に切り替えると MP3 に戻り、MP3 で実行する", async () => {
  await mount("export");
  await choose("形式", "opus");
  expect(selectOf("形式").value).toBe("opus");
  await choose("方式", "replace");
  expect(selectOf("形式").value).toBe("mp3");
  await start();
  expect(convertApi.convertReplaceTracks).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ trackIds: [1], format: "mp3" }),
  );
});

test("「置き換え」でも選べる形式は、方式を切り替えても変わらない", async () => {
  await mount("export");
  await choose("形式", "flac");
  await choose("方式", "replace");
  expect(selectOf("形式").value).toBe("flac");
});
