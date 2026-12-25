// @vitest-environment jsdom
/**
 * Get Info (TrackEditor) で複数の曲のジャンルを編集して保存したとき、どの API を何で呼ぶかを確かめる。
 */
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { covers } from "behoove";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { Track } from "../../src/types";
import { genre } from "./genre.test-stories.ts";

const libraryApi = vi.hoisted(() => ({
  getAllGenreTags: vi.fn(async () => []),
  getAllTags: vi.fn(async () => []),
  getTrackTags: vi.fn(async () => []),
  updateTracks: vi.fn(async () => {}),
  editGenreTags: vi.fn(async () => ({ updated: 1, fileWriteFailed: 0 })),
}));
vi.mock("../../src/api/library", () => libraryApi);

beforeAll(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
});

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function unmount() {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
}

async function settle(ms = 20) {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms));
  });
}

/** ジャンルが genres の曲 (id は 1 から) をまとめて Get Info で開く。 */
async function mount(genres: string[]) {
  unmount();
  const { TrackEditor } = await import("../../src/components/TrackEditor");
  const tracks = genres.map((g, i) => ({ trackId: i + 1, name: `Song ${i + 1}`, genre: g }) as Track);
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(<TrackEditor tracks={tracks} onClose={() => {}} onSaved={() => {}} />);
  });
  await settle();
}

const genreField = () =>
  Array.from(container!.querySelectorAll(".track-editor-field")).find(
    (el) => el.querySelector(".track-editor-label")?.textContent === "ジャンル",
  )!;

/** ジャンル欄にタグを打って Enter で足す。 */
async function addTag(tag: string) {
  const input = genreField().querySelector<HTMLInputElement>("input")!;
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setter.call(input, tag);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => {
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
  });
}

async function removeTag(tag: string) {
  await act(async () => {
    genreField().querySelector<HTMLButtonElement>(`button[aria-label="remove ${tag}"]`)!.click();
  });
}

async function save() {
  await act(async () => {
    container!.querySelector<HTMLButtonElement>(".modal-footer .primary")!.click();
  });
  await settle();
}

beforeEach(() => {
  vi.clearAllMocks();
});

afterEach(unmount);

describe("Get Info で複数の曲のジャンルを編集する", () => {
  test("仕様: 足したタグと外したタグだけを各曲に反映し、ジャンルを丸ごとは置き換えない", async () => {
    covers(genre.stories.multiTrackGetInfoAppliesDifference);
    // ジャンルが違う曲をまとめて開くと欄は空から始まる。もともとのタグは外したことにならない。
    await mount(["House Techno", "House"]);
    await addTag("Techno");
    await save();
    expect(libraryApi.editGenreTags).toHaveBeenLastCalledWith([1, 2], ["Techno"], [], expect.any(String));

    await mount(["House Techno", "House Techno"]);
    await removeTag("House");
    await addTag("Trance");
    await save();
    expect(libraryApi.editGenreTags).toHaveBeenLastCalledWith([1, 2], ["Trance"], ["House"], expect.any(String));

    for (const [, edits] of libraryApi.updateTracks.mock.calls as unknown[][]) {
      expect(edits).not.toHaveProperty("genre");
    }
  });

  // いまはジャンルのほかに変更が無くても updateTracks を呼び、全曲のファイルのタグを書き直す。
  // 直したら .fails とストーリーの deviation を外す。
  test.fails("仕様: ジャンルだけを変えて保存したら、ジャンルが変わらない曲のファイルは書き換えない", async () => {
    covers(genre.stories.multiTrackGetInfoSkipsUnchangedFiles);
    await mount(["House Techno", "House"]);
    await addTag("Techno");
    await save();
    expect(libraryApi.updateTracks).not.toHaveBeenCalled();
  });
});
