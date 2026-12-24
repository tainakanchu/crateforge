import { defineStories } from "behoove";

export const genre = defineStories({
  id: "genre",
  title: "ジャンル",
  refs: ["docs/genre/design.md", "docs/ui-spec.md §4.1, §4.4"],
  stories: {
    splitsIntoTags: {
      title: "ジャンルは空白と `;` `,` で区切ったタグの集まりとして読み、`/` では区切らない（`Deep House` は Deep と House の 2 つ、`R&B/Soul` は 1 つのタグになる）",
    },
    joinsTagsWithSingleSpace: {
      title: "画面で編集したときとタグを追加・削除したときは、タグを半角空白 1 つでつないだ文字列をジャンルにする（`; ` で区切られていた `House; Techno` に Trance を足すと `House Techno Trance` になる）",
    },
    addAppendsTagOnce: {
      title: "タグを追加すると、選んだ各曲のジャンルの末尾に 1 つ付き、ASCII の大文字小文字だけが違う同じタグが既にあれば重ねない",
    },
    addSpacedNameDoesNotRepeatTag: {
      title: "`Deep House` を足しても、曲に既に付いている House は重ねない",
      deviation: {
        current: "`Deep House` を分けずに 1 つのタグとして足すので、`House Deep House` になって House が 2 つになる",
      },
    },
    removeDropsOnlyThatTag: {
      title: "タグを外すと、ASCII の大文字小文字を区別せずにそのタグだけが消え、曲のほかのタグは残る",
    },
    overlappingNamesAreNotConfused: {
      title: "タグの追加・削除で、名前が重なるだけの別のジャンルを混同しない（`DeepHouse` の曲に House を足すと 2 つ目のタグとして付き、House を外しても DeepHouse は残る）",
    },
    unchangedTracksAreNotWritten: {
      title: "右クリックや genre-tags API でタグを追加・削除しても、ジャンルが変わらない曲（既にそのタグがある・もともと無い）は DB もファイルも書き換えず、更新した曲数にも数えない",
    },
    multiTrackGetInfoSkipsUnchangedFiles: {
      title: "Get Info で複数の曲のジャンルだけを変えて保存したとき、ジャンルが変わらない曲は DB もファイルも書き換えない",
      deviation: {
        current: "ジャンルを足し引きする前に、選んだ全曲のファイルへ全部のタグ項目を書き直すので、ジャンルが変わらない曲のファイルも書き換わる",
      },
    },
    multiTrackGetInfoAppliesDifference: {
      title: "Get Info で複数の曲を編集したとき、ジャンルは足したタグと外したタグだけを各曲に反映し、各曲がもともと持つほかのタグは消さない",
    },
    tagEditWritesGenreToFile: {
      title: "右クリックや genre-tags API でタグを追加・削除すると、実ファイルのジャンルのタグも DB と同じ値になり、曲名などほかのタグ項目は変わらない",
    },
    getInfoAndPatchWriteGenreToFile: {
      title: "Get Info・一覧でのジャンル編集・`PATCH` でジャンルを変えると、実ファイルのジャンルのタグも DB と同じ値になる",
    },
    failedFileWriteKeepsDbUpdate: {
      title: "タグの追加・削除は、ファイルに書けなくても DB は更新し、書けなかった曲だけを失敗の曲数に数える（ファイルが見つからない曲は数えない）",
    },
    patchReportsFailedFileWrite: {
      title: "`PATCH` でジャンルを変えてファイルに書けなかったときも DB の更新は成功とし、書けなかったことを応答の `fileWriteFailed` で知らせる",
    },
    patchReplacesWholeGenre: {
      title: "`PATCH` でジャンルを送ると、元のタグに足さず、送った内容にまるごと置き換える",
    },
    undoRestoresDbAndFile: {
      title: "ジャンルのタグの追加を元に戻すと、DB も実ファイルのジャンルのタグも元の値に戻る",
    },
    addDialogKeepsOpenedTargets: {
      title: "「ジャンルタグを追加」で入れたタグは、ダイアログを開いた時点で対象だった曲に付き、開いたあとに選択を変えても対象は変わらない",
    },
    blankTagIsRejected: {
      title: "genre-tags の追加・削除は、`tag` が空白だけなら 400 を返す",
    },
    queryMatchesWholeTagOnly: {
      title: "`genre:House`（検索）と `?genre=House`（API）は House のタグを持つ曲だけに一致し、`DeepHouse` だけの曲には一致しない（フィールド指定なしの `house` は部分一致なので一致する）",
    },
    multipleTagsMustAllMatch: {
      title: "`genre:\"House Techno\"` や `?genre=House Techno` のように複数のタグを書くと、順序に関係なく、すべてのタグを持つ曲だけに一致する",
    },
    matchFollowsFoldLevel: {
      title: "ジャンルの一致は、検索の字体ゆれ吸収の設定に従って表記の違いを無視する（全角の `Ｈｏｕｓｅ` と `house` は標準なら一致し、オフなら一致しない。オフでも ASCII の大文字小文字は無視する）",
    },
    emptyGenreParamDoesNotFilter: {
      title: "`?genre=` の値が空か空白だけなら絞り込まず、指定しないときと同じ結果を返す",
    },
    genresEndpointCountsPerTag: {
      title: "`GET /api/genres` の集計は、ジャンルをタグに分けてタグごとに数える（`DeepHouse; Techno` の曲は DeepHouse にも Techno にも 1 件と数える）",
    },
    genresEndpointKeepsSpelling: {
      title: "`GET /api/genres` は表記の違うタグをまとめず、`House` と `house`、全角と半角を別の行として数える",
    },
  },
});
