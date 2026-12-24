import { defineStories } from "behoove";

export const shortcuts = defineStories({
  id: "shortcuts",
  title: "キーボードショートカット",
  refs: ["docs/ui-spec.md §4.2", "website/src/content/docs/guide/customize.md"],
  stories: {
    searchAndLibraryKeys: {
      title: "`/` か `Ctrl/Cmd+F` を押すと検索欄にフォーカスが移り、`Ctrl/Cmd+L` を押すと「すべての曲」の一覧へ移る",
    },
    clearsSearch: {
      title: "検索欄で `Esc` を押すと検索が解除されてフォーカスが外れ、`Ctrl/Cmd+L` で「すべての曲」へ移ったときも検索が解除される",
      deviation: {
        current: "文字を打ってから 300 ミリ秒以内に押すと、どちらのキーでも検索が解除されず、打った文字で検索が始まる",
      },
    },
    singleKeysIgnoredWhileTyping: {
      title: "検索欄に文字を打っている間は、`/`・`A`・`S`・`R` を押してもショートカットが働かない",
    },
    playbackKeys: {
      title: "`Space` は再生 / 一時停止、`J` は前の曲、`K` は次の曲、`S` はシャッフルの切り替え、`R` はリピートの切り替えに割り当てられている",
    },
    repeatKeyCycles: {
      title: "`R` を押すたびに、リピートがオフ → 全曲 → 1 曲 → オフの順に切り替わる",
    },
    volumeKeys: {
      title: "`Ctrl/Cmd+↑` を押すと音量（0〜1）が 0.05 上がり、`Ctrl/Cmd+↓` を押すと 0.05 下がる",
    },
    openPanelKeys: {
      title: "`Ctrl/Cmd+I` は情報を見る / 編集、`Ctrl/Cmd+,` は設定、`Ctrl/Cmd+]` は右ペインの表示、`?` はショートカット一覧に割り当てられている",
    },
  },
});
