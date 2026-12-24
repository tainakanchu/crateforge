import { defineStories } from "behoove";

export const trackActions = defineStories({
  id: "trackActions",
  title: "曲操作の失敗の知らせ方",
  refs: ["docs/ui-spec.md §4.4", "website/src/content/docs/guide/playback.md"],
  stories: {
    failureToastHasReason: {
      title: "曲操作が失敗したら、操作ごとに決めた文言と理由を「<何に失敗したか>: <理由>」の形で知らせる（例:「キューへの追加に失敗しました: device busy」）",
    },
    missingFilePlayNotified: {
      title: "ファイルが見つからない曲を再生しようとしたときも、曲の一覧・カード・アルバム・アーティストのどの表示でもエラートーストで知らせ、黙って何も起きない経路を作らない",
      deviation: {
        current: "曲の一覧のダブルクリックと右クリック「再生」、再生できる曲が 1 曲も無いアルバム・アーティストの再生では何も起きず、アルバム・アーティストの曲行ではその曲の代わりにアルバムの先頭の再生できる曲が鳴り、いずれも知らせない",
      },
    },
    playFailureNamesTrack: {
      title: "再生の失敗で曲名が分かるときは、「『曲名』を再生できませんでした: <理由>」と曲名を添えて知らせる",
      deviation: {
        current: "アルバムとアーティストの曲行からの再生、曲の一覧の Enter では、どの曲か分かっていても曲名を添えず「再生に失敗しました: <理由>」と知らせる",
      },
    },
    autoAdvanceFailureNotified: {
      title: "自動送りで次の曲を再生できずに飛ばしたとき（ファイルが見つからないなど）は、その曲をトーストで知らせる",
      deviation: {
        current: "自動送りは再生できない曲を黙って飛ばして次の曲へ進み、理由を crateforge.log に残すだけでトーストを出さない",
      },
    },
    loadFailureIsNotified: {
      title: "アルバムやアーティストの操作で、先に曲やアルバムを取りに行く段階で失敗したときも、「曲を取得できませんでした: <理由>」「アルバムを取得できませんでした: <理由>」とエラートーストで知らせる",
    },
    artistAlbumFailuresMerged: {
      title: "アーティスト単位の操作で複数のアルバムの曲を取得できなかったときの知らせは「N 枚のアルバムの曲を取得できませんでした: <最初の理由>」の 1 つにまとめ、取得できたアルバムの曲は操作の対象に残す",
    },
    expansionLoadFailureCanRetry: {
      title: "展開した一覧（アルバムの曲、アーティストのアルバムとその曲）の取得に失敗したら、「Loading…」のままにせず失敗の表示に切り替え、クリックで再試行できる",
    },
    bulkRatingAllOrNothing: {
      title: "複数曲にまとめて付けるレーティングが途中で失敗したら、どの曲のレーティングも変わらない",
    },
    genreFileWriteFailureNotified: {
      title: "ジャンルタグの追加・削除でライブラリは更新できてもファイルに書き込めなかった曲があれば、「N 曲のファイルにジャンルを書き込めませんでした (ライブラリは更新済みです)」と知らせる",
    },
    contextMenuClosing: {
      title: "右クリックメニューは操作を選んだ時点で閉じて失敗しても残さず、星（レーティング）だけは付け直せるよう開いたままにして失敗したら閉じる",
    },
  },
});
