import { defineStories } from "behoove";

export const search = defineStories({
  id: "search",
  title: "検索",
  refs: ["docs/ui-spec.md §2.4, §2.5", "website/src/content/docs/guide/customize.md", "#127"],
  stories: {
    termsAreAnded: {
      title: "空白で区切った検索語と絞り込みチップは AND で結び、すべてを満たす曲だけに絞り込む（`\"daft punk\"` のように二重引用符で囲んだ部分は、空白を含めて 1 語として扱う）",
    },
    termsMatchTextFields: {
      title: "フィールド指定の無い語は曲名・アーティスト・アルバム・アルバムアーティスト・ジャンルのどれかに、`artist:`・`album:`・`albumartist:`・`comment:` を付けた語はその項目だけに、部分一致する曲に当たる",
    },
    commentsAreSearched: {
      title: "フィールド指定の無い語は、コメントだけに含まれる曲にも当たる",
    },
    rangesAndSingleValues: {
      title: "`year:`・`bpm:`・`energy:`（0〜1 でも 0〜100 でも書ける）の範囲は両端を含み、単一の値は `year:` ならその年だけ、`bpm:` なら ±2（`bpm:128` は 126〜130）、`energy:` なら ±0.05 の幅に一致する",
    },
    keyMatchesInAnyNotation: {
      title: "`key:8A` は Key が 8A の曲だけに、`key:compat:8A` は 8A とハーモニックに繋がる 8A・8B・7A・9A の曲に一致し、どちらも `1m`（Open Key）や `Am`（Classic）と書いても同じになる",
    },
    bpmAndKeyPreferUserValues: {
      title: "`bpm:` はタグの BPM（無い曲は解析した BPM）で、`key:` と `key:compat:` は手動で上書きした Key（無い曲は解析した Key）で判定する",
    },
    analyzedAndMissingFilters: {
      title: "`analyzed:yes` は解析済み、`analyzed:no` は未解析、`missing:yes` はリンク切れ（ファイルが見つからない）、`missing:no` はファイルがある曲に一致する",
    },
    tagFilter: {
      title: "`tag:dreamy` は、ジャンルとは別に付けるタグの値が dreamy の曲を名前空間を問わず拾い、`tag:mood:dreamy` は `mood:dreamy` のタグの曲を拾う（大文字小文字は区別しない）",
    },
    unreadableValueIsFreeText: {
      title: "`bpm:abc`・`rating:9`・`key:compat:99Z` のように値を読めないフィールド指定は、書いた文字列をそのままフリーテキストとして検索する",
    },
    foldsVariantsByDefault: {
      title: "フィールド指定の無い語は既定で、繁体字・簡体字・日本の漢字、ひらがなとカタカナ、全角と半角、英字の大文字と小文字の違いを無視して一致する（`图书馆` で「圖書館」、`サクラ` で「さくら」に当たる）",
    },
    searchWithinPlaylist: {
      title: "プレイリストを開いているときの検索は、範囲が「このプレイリスト」ならその中だけを同じ検索構文で絞り込み、「ライブラリ全体」なら全曲から探す（スマートプレイリストでも同じ）",
    },
    searchShowsResultsInEveryView: {
      title: "Inbox・最近再生した曲・セット履歴を開いているときに検索しても、検索結果の一覧を表示する",
      deviation: {
        current: "検索語を無視して元の画面のまま変わらず、見出しだけが「検索結果」になる",
      },
    },
    savedSearchMatchesSameTracks: {
      title: "検索をスマートプレイリストとして保存すると、絞り込みチップやプレイリストの中の検索も含めて、その検索と同じ曲に一致する条件になる（字体ゆれ吸収がオフのときの、全角英字などの大小の違いは除く）",
    },
    inexpressibleTermsBlockSaving: {
      title: "検索をスマートプレイリストとして保存するとき、同じ意味の条件にできない語（`tag:`、`%` か `_` を含む文字列、Key として読めない `key:`）が 1 つでもあれば、残りの語だけで条件を作らず、できない語をすべて理由つきで挙げる",
    },
    fullwidthWildcardsBlockSaving: {
      title: "全角の `％` や `＿` を含む検索も、半角の `%` や `_` と同じくワイルドカードとして働くので、スマートプレイリストとして保存できない",
      deviation: {
        current: "そのまま保存でき、検索とは違う曲に一致する条件になる（`１００％` は検索では「1000 Nights」にも当たるが、保存した条件では当たらない）",
      },
    },
  },
});
