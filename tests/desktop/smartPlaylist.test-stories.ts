import { defineStories } from "behoove";

export const smartPlaylist = defineStories({
  id: "smartPlaylist",
  title: "スマートプレイリスト・Rules・iTunes の条件",
  refs: ["docs/ui-spec.md §2.2, §3.7", "website/src/content/docs/guide/smart-playlists.md", "website/src/content/docs/guide/import.md"],
  stories: {
    evaluatesCurrentLibrary: {
      title: "スマートプレイリストの曲目と曲数（API の `trackCount` も）、iTunes XML に書き出す曲目は、その時点のライブラリ全体から条件に合う曲を選び直した結果になる",
    },
    allAnyAndNestedGroups: {
      title: "「すべてに一致」は全部の条件を満たす曲に、「いずれかに一致」はどれか 1 つを満たす曲に一致し、入れ子のグループも同じように判定する（A かつ（B または C）など）",
    },
    missingValueMatchesNegation: {
      title: "項目の値が無い曲は、「一致しない」「含まない」の条件には一致し、「一致」「含む」や大小比較の条件には一致しない",
    },
    textIgnoresVariantsAndCase: {
      title: "文字列の条件は検索と同じ字体ゆれ吸収の設定で比べ（「標準」なら「国」が「國楽」に一致する）、どの設定でも半角英字の大文字と小文字は区別しない",
    },
    bpmAndKeyPreferUserValues: {
      title: "BPM の条件はタグの BPM（無い曲は解析した BPM）で、Key の条件は手動で上書きした Key（無い曲は解析した Key）で判定する",
    },
    genreTagVersusWholeText: {
      title: "ジャンルの条件「がタグとして次を持つ」は検索の `genre:` と同じくタグ単位で判定し（House は DeepHouse だけの曲に一致しない）、「含む」はジャンルの文字列全体から探す（House は DeepHouse の曲にも一致する）",
    },
    playlistMembershipReference: {
      title: "「プレイリストに含まれる / 含まれない」の条件は、参照先がスマートならその時点の結果（上限で残った曲だけ）、フォルダなら中のプレイリスト全体、通常のプレイリストならその曲目で判定し、参照が循環したらその参照を空とみなす",
    },
    sortDefinesListOrder: {
      title: "スマートプレイリストの曲は、条件の「並び替え」で決めた順に並ぶ",
      deviation: {
        current: "デスクトップの一覧は、列で並べ替えていない限り曲名の昇順になり、「並び替え」の設定が効くのは、上限で残す曲の選び方と、書き出し・API の並びだけ",
      },
    },
    limitKeepsFirstInSortOrder: {
      title: "上限を付けたスマートプレイリストには「並び替え」の順で先頭から N 曲だけが入り、一覧の並び順を変えても入る曲は変わらない",
    },
    itunesConditionsConverted: {
      title: "iTunes XML を取り込むと、スマートプレイリストは条件（入れ子・「プレイリストに含まれる」・曲数の上限を含む）ごと取り込まれ、変換できない条件（「ラブ」など）だけが外れる",
    },
    itunesUnconvertibleKeepsTracks: {
      title: "iTunes のスマートプレイリストに変換できる条件が 1 つも残らないときは、条件を付けずに、XML に書かれた曲目のまま取り込む",
    },
    restoreKeepsExistingConditions: {
      title: "「スマートプレイリストを復元」は、取り込み済みのプレイリストに iTunes XML の条件を設定し、既に条件があるものは「上書き」をオンにしたときだけ置き換える",
    },
    rulesUpsertByPath: {
      title: "Rules（YAML）を適用し直すと、`namespace` のフォルダの中で同じパスのプレイリストは ID を保って条件だけが変わり、ルールに無いものは削除される（`removeExistingNamespace: false` なら残る）",
    },
    rulesPreviewIsDryRun: {
      title: "Rules のプレビューは、作成・更新の件数と各プレイリストの曲数を適用したときと同じ値で出し、ライブラリは変えない",
    },
  },
});
