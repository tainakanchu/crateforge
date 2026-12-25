import { defineStories } from "behoove";

export const albumsGrid = defineStories({
  id: "albumsGrid",
  title: "アルバム表示",
  refs: ["docs/ui-spec.md §2.5, §3.10", "docs/library-list/design.md §6", "#281"],
  stories: {
    namedAlbumPerArtistAndTitle: {
      title: "名前のあるアルバムは、アルバムアーティスト（無ければアーティスト）とアルバム名の組ごとに 1 枚、コンピレーションはアーティストによらずアルバム名だけで 1 枚のカードになる",
    },
    albumGroupingIgnoresCase: {
      title: "アーティスト名やアルバム名の大文字小文字（A〜Z）だけが違う曲は、アルバム表示で同じ 1 枚にまとめる",
    },
    untaggedAlbumPerArtistOrFolder: {
      title: "アルバムタグの無い曲は 1 枚にまとめず、アーティストごと、アーティストも無ければファイルの親フォルダごとの「不明なアルバム」に分ける（`\\` と `/` や英字の大文字小文字だけが違うフォルダは同じとみなし、パスの無い曲は 1 つにまとめる）",
    },
    albumsCountOnlyTracksInScope: {
      title: "プレイリストや検索結果の中のアルバム表示は、その範囲の曲だけで束ね、カードの曲数も展開した曲一覧も範囲内の曲だけになる（プレイリストに同じ曲が複数回あっても 1 曲）",
    },
    memoryListsGroupTheSameWay: {
      title: "Inbox と最近再生した曲のアルバム表示も、ライブラリ・プレイリスト・検索結果と同じ規則で曲を束ねる",
    },
    tracksInDiscThenTrackOrder: {
      title: "ライブラリ・プレイリスト・検索結果でアルバムを展開した曲一覧は、ディスク番号の順、同じディスクの中は曲番号の順に並ぶ",
    },
    expansionStaysBelowItsCard: {
      title: "アルバムを展開した曲一覧は、そのカードがある行のすぐ下に 1 つだけ入り、一覧を取り直して位置がずれても付いていく（読み込み済みの中に見つからなければ閉じる）",
    },
    cardFocusMoves: {
      title: "アルバムのカードのフォーカスは、→ で 1 枚、↑ ↓ で 1 行、Home / End で先頭 / 末尾へ動く（真下にカードが無いときの ↓ は次の行の末尾のカードへ）",
    },
    arrowsEnterAndLeaveTrackList: {
      title: "展開中のアルバムの曲一覧へは、同じ行のカードの ↓ で先頭の曲に、真下のカードの ↑ で末尾の曲に入り、先頭の曲の ↑ で展開中のカードへ、末尾の曲の ↓ で次の行のカードへ出る（次の行が無ければ動かない）",
    },
    trackCursorSelects: {
      title: "展開したアルバムの曲一覧では、キーで動かした曲だけを選択し、Shift を押していればアルバムの中で起点からの範囲を選択する（曲の行のクリックも同じで、Ctrl / Cmd + クリックは選択に足し引きする）",
    },
    enterAndEscKeys: {
      title: "アルバムのカードで Enter を押すと曲一覧を展開 / 閉じ（選択中の曲は再生しない）、展開した曲一覧で Enter を押すとアルバムの曲をキューにしてその曲から再生し、Esc を押すとカードへ戻る",
    },
    deleteAndCopyTargetSelection: {
      title: "展開したアルバムの曲一覧の Delete と Ctrl/Cmd + C は、選択中のこのアルバムの曲（無ければカーソルの曲）を対象にする",
    },
    menuKeyTargetsSelection: {
      title: "展開したアルバムの曲一覧でアプリケーションキーか Shift + F10 を押すと、Delete と同じく、選択中のこのアルバムの曲（無ければカーソルの曲）を対象にしたメニューが開く",
      deviation: {
        current: "カーソルの曲が選択に入っていないと、ほかに選択中の曲があっても、カーソルの曲だけを対象にしたメニューが開く",
      },
    },
    yieldsKeysToOtherControls: {
      title: "アルバム表示のキー操作は、フォーカスがアルバム表示の中かどこにも無いときに受け（メニューやポップオーバーが開いているあいだは受けない）、サイドバーやツールバーのボタンにあるときは矢印と Home / End だけを受ける",
    },
  },
});
