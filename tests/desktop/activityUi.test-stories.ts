import { defineStories } from "behoove";

export const activityUi = defineStories({
  id: "activityUi",
  title: "操作履歴: 画面と元に戻すコマンド",
  refs: ["docs/ui-spec.md §4.6", "docs/activity/design.md", "#126"],
  stories: {
    toastOffersUndoOnlyWhenUndoable: {
      title: "操作の要約のトーストは、デスクトップで行った操作にだけ出し（API からの変更と母艦との同期では出さない）、「元に戻す」は戻せる操作にだけ付ける（戻せない操作と、履歴に記録できなかった操作は要約だけ）",
    },
    toastUndoRevertsOrReportsConflict: {
      title: "トーストの「元に戻す」を押すとその操作を取り消し、その後の変更と衝突したら、何も戻さずに「詳細」付きのエラーで知らせる（「詳細」を押すと履歴ダイアログを開く）",
    },
    toastsCapAtThreeAndCollapse: {
      title: "操作の要約のトーストは同時に 3 枚まで（超えたら古いものから消す）とし、評価を続けて変えるなど同じ種類の操作が続いたときと、続けて行った変更が 1 件の履歴にまとまったときは、足さずに 1 枚を置き換える",
    },
    keyOverrideUndoReloadsThatTrackOnly: {
      title: "取り消しで Key の上書きが戻ったら、その曲の解析結果（画面に出すキー）だけを引き直し、全曲は取り直さない",
    },
    undoCommandRevertsLatestDesktop: {
      title: "コマンドパレットの「元に戻す」と Ctrl+Z は、デスクトップで行った戻せる操作のうち最新の 1 件を取り消して何を戻したかを知らせ、続けて使うと 1 件ずつ遡る（戻せるものが無ければ、そう知らせる）",
    },
    undoCommandRetriesThenSkipsConflict: {
      title: "コマンドパレットと Ctrl/Cmd+Z の「元に戻す」は、その後の変更と衝突したら何も戻さずに履歴ダイアログを開き、次に使ったときにもう一度試して、解消していればその操作を、まだ衝突していればその前の操作を戻す",
    },
    undoShortcutOncePerPress: {
      title: "Ctrl/Cmd+Z を押しっぱなしにしたときの自動リピートと、取り消しの途中にもう一度押したぶんでは、重ねて戻さない（1 回押すごとに 1 件）",
    },
    undoShortcutIgnoredInInputsAndDialogs: {
      title: "Ctrl/Cmd+Z は、入力欄の中（文字の取り消しのまま）とダイアログを開いている間は、操作を取り消さない",
    },
    conflictOpensHistoryRow: {
      title: "「元に戻す」が衝突して履歴ダイアログを開いたときは、その記録が最初に読む 50 件より古くても、該当の行を展開して衝突一覧を出す",
      deviation: {
        current: "最初に読んだ 50 件の行しか出さないので、それより古い記録では、該当の行も衝突一覧も無いまま履歴ダイアログだけが開く",
      },
    },
    historyRowShowsChangesAndConflicts: {
      title: "履歴ダイアログの行を開くと変更内容（対象 · 項目: 変更前 → 変更後）が出て、取り消しが衝突した行には、衝突一覧（対象・項目・記録時の値・現在の値）と、一致する項目だけを戻す「衝突しない分だけ戻す」が出る",
    },
    historyUndoKeepsRowInPlace: {
      title: "履歴ダイアログの行から取り消すと、その行は展開を保ったまま「取り消し済み」になってその場に残り、取り消しの記録が先頭に入る",
    },
    historyReloadKeepsLoadedRows: {
      title: "履歴ダイアログは 50 件ずつ「さらに表示」で足し、開いている間に読み直しても、表示中の件数を減らさない（200 件を超えていても）",
    },
  },
});
