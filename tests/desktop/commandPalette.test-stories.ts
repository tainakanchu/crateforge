import { defineStories } from "behoove";

export const commandPalette = defineStories({
  id: "commandPalette",
  title: "コマンドパレット",
  refs: ["docs/ui-spec.md §4.5", "#130"],
  stories: {
    toggleWithCtrlK: {
      title: "`Ctrl/Cmd+K` を押すとコマンドパレットが開き、開いている間にもう一度押すと閉じる（修飾キーなしの `K` では開かない）",
    },
    opensWhileTyping: {
      title: "検索欄などに文字を入力している間でも、`Ctrl/Cmd+K` でコマンドパレットが開く",
    },
    staysClosedOverDialogs: {
      title: "ほかのダイアログを開いている間は、`Ctrl/Cmd+K` を押してもコマンドパレットは開かない",
    },
    suspendsPlaybackKeys: {
      title: "コマンドパレットを開いている間は、再生のショートカット（`Space`・`J`・`S`・`R`）も Triage のキー（`D`・`C` など）も効かない",
    },
    suspendsListKeys: {
      title: "コマンドパレットを開いている間は、一覧のキー（`↑` `↓`・`Ctrl/Cmd+A`・`Delete` など）が効かず、選択中の曲が変わらない",
    },
    findsByLabelOrAlias: {
      title: "コマンドパレットで文字を打つと、日本語のラベルか別名（英語名など）に、その文字が飛び飛びでも順に含まれるコマンドだけが残る（`sim` で「似た曲を探す」、`prepare gig` で「本番前チェック」）",
    },
    ranksCloserMatchesFirst: {
      title: "コマンドパレットの候補は、先頭・単語の頭・連続した文字で一致したものほど上に並ぶ",
    },
    choosesByKeyboard: {
      title: "コマンドパレットの候補は `↑` `↓`（`Ctrl+P` / `Ctrl+N`）で選んで `Enter` で実行し、`Esc` で閉じる（日本語入力の変換を確定する `Enter` では実行しない）",
    },
    unavailableCommandsDoNotRun: {
      title: "コマンドパレットでは、いま使えないコマンド（曲を選んでいないときの「再生」、Crate が 2 曲以下のときの「Crate を整列」など）は使える候補の後ろに並び、選んでも実行されない",
    },
    goesThroughSecondStep: {
      title: "コマンドパレットで「プレイリストに追加…」「プレイリストを開く…」「レーティング…」を選ぶと、パレットの中で次の候補（プレイリスト / 星の数）へ進み、空欄で `Backspace` か `Esc` を押すと 1 段戻る",
    },
    addToPlaylistChoices: {
      title: "コマンドパレットの「プレイリストに追加…」は、フォルダとスマートプレイリストを除き、前回入れたプレイリストを先頭にして候補を出し、選んだプレイリストに選択中の曲を追加する",
    },
    deleteAsksForConfirmation: {
      title: "コマンドパレットの「ライブラリから削除…」は、選んでもすぐには曲を消さない",
    },
  },
});
