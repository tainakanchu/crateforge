import { defineStories } from "behoove";

export const relativeDate = defineStories({
  id: "relativeDate",
  title: "スマートプレイリストの相対日付",
  refs: ["docs/ui-spec.md §2.2", "website/src/content/docs/guide/smart-playlists.md"],
  stories: {
    conditionFormat: {
      title: "相対日付の条件は、演算子 inLast（過去…以内）/ notInLast（過去…以内でない）と、正の整数に単位 d（日）/ w（週）/ m（か月）を付けた値（\"30d\" など）で表し、36500 日 / 5200 週 / 1200 か月ちょうどまで使える",
    },
    invalidConditionMatchesNothing: {
      title: "値が読めない条件（空・\"0d\"・単位なしの \"30\" など）と、追加日・更新日・最終再生以外の項目に付いた条件は、「過去…以内」でも「過去…以内でない」でもどの曲にも一致しない",
    },
    outOfRangePeriodIsNotSaved: {
      title: "エディタは、期間が 1 未満か上限（36500 日 / 5200 週 / 1200 か月）を超える条件が 1 つでもあれば、スマートプレイリストを保存しない",
    },
    daysAndWeeksBoundary: {
      title: "「過去 N 日 / 週」は評価する時刻から 24 時間 × N（1 週は 7 日）さかのぼった時刻を境界とし、ちょうど境界の日付と未来の日付は「以内」に、境界より前の日付は「以内でない」に一致する",
    },
    monthsFollowCalendar: {
      title: "「過去 N か月」は暦の月で N か月さかのぼった時刻を境界とし、その月に同じ日が無ければ月末に丸める（3/31 の 1 か月前は 2/28）",
    },
    monthsUseLocalTime: {
      title: "「過去 N か月」をさかのぼる起点の日付は、UTC ではなく、アプリを動かしているパソコンのローカル時刻で決める",
    },
    tracksWithoutDate: {
      title: "日付が無い曲と日付として読めない曲は、「過去…以内」には一致せず「過去…以内でない」に一致する（一度も再生していない曲は「最終再生が過去 30 日以内でない」に入る）",
    },
    singleNowPerEvaluation: {
      title: "スマートプレイリストの 1 回の評価では、現在時刻を最初に一度だけ取り、参照先のスマートプレイリストも同じ時刻で判定する",
    },
    staleResultIsReevaluated: {
      title: "スマートプレイリストの評価結果は覚えておいて使い回すが、60 秒を過ぎるか、曲やプレイリストが変わったら、使わずに評価し直す",
    },
    openListNotRefreshedByTime: {
      title: "開いたままのスマートプレイリストの一覧は、時間がたっただけでは取り直さない",
    },
    sidebarCountsRefresh: {
      title: "サイドバーのスマートプレイリストの件数は、曲やプレイリストが変わったときと、前回から 60 秒以上たってアプリに戻ったとき（ウィンドウのフォーカスか表示）に数え直す",
    },
    bareIntegerBecomesDays: {
      title: "エディタに読み込む相対日付の値が単位なしの整数（\"30\"）なら、日数（\"30d\"）に直す",
    },
    dateFieldDefaultsToInLast: {
      title: "エディタで条件の項目を日付の項目に切り替えたとき、元の演算子が日付で使えなければ（数値の大小比較など）「過去 30 日以内」になり、「含む」などの文字列の演算子ならそのまま残る",
    },
    playlistRuleDefaultsToInLast: {
      title: "エディタで「プレイリストに含まれる / 含まれない」の条件を日付の項目に切り替えると、「過去 30 日以内」になる",
      deviation: {
        current: "演算子が「が次と一致」/「が次と一致しない」のまま残り、値は空になる",
      },
    },
    valueResetsWithOperatorKind: {
      title: "エディタで演算子を相対日付（「過去…以内」「過去…以内でない」）とそれ以外のあいだで切り替えると、値は初期化される（相対日付にすると 30 日、それ以外にすると空）",
    },
    dateAddedFromItunes: {
      title: "iTunes XML から取り込んだ曲の追加日には、取り込んだ日時ではなく XML の Date Added をそのまま使う",
    },
    itunesRelativeDateConverted: {
      title: "iTunes XML の取り込みとスマート条件の復元では、追加日・最終再生の「過去 N 日 / 週 / 月以内」を「過去…以内」に、その否定を「過去…以内でない」に変換し、iTunes の「月」（2628000 秒）は暦の月として扱う",
    },
    itunesUnsupportedRelativeDateDropped: {
      title: "iTunes の相対日付の条件のうち、単位が分からないもの・期間が 0 のもの・上限（1200 か月など）を超えるものは、警告を付けて除外する",
    },
  },
});
