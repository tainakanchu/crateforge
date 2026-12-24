import { defineStories } from "behoove";

export const rating = defineStories({
  id: "rating",
  title: "評価（星）",
  refs: ["docs/ui-spec.md §5.2", "website/src/content/docs/guide/playback.md", "#199"],
  stories: {
    starScale: {
      title: "評価は 0〜100 の値で保存し、星 1 つを 20、半星を 10 と数える（★4 は 80、3.5 星は 70）",
    },
    clickSetsHalfStar: {
      title: "★の左半分をクリックすると半星（4 つ目なら 3.5 星）、右半分なら整数の星が付き、今の値と同じ位置をクリックすると 0 に戻る",
    },
    starConditionRange: {
      title: "星で書く条件は、検索の `rating:` でもスマートプレイリストの「評価」でも、整数 n を n〜n.5 星のまとまり、小数点付きをちょうどその値として比べる（`3` は評価 60〜79、`>3` は 80 以上、`<=3` は 79 以下、`3.0` は 60 だけ、`>3.0` は 61 以上）",
    },
    unratedTracks: {
      title: "評価の無い曲は、検索の `rating:` では 0 星として数え（`rating:0` に一致する）、スマートプレイリストでは「≠」のような否定の条件だけに一致する（「= 0」「< 3」には一致しない）",
    },
    outOfRangeRating: {
      title: "0〜100 の範囲外の評価を送ると、`POST /api/tracks/{id}/rating` は 100 を超える値を 100 に収めて保存し、`PATCH /api/tracks`（単体・一括）は 400 で拒否して、一緒に送ったほかの項目も書かない",
    },
    keepsDateModified: {
      title: "評価だけを変えても曲の更新日（`dateModified`）は進まず、ほかの項目も一緒に変えると進む",
    },
    rulesAndItunesUseExactValue: {
      title: "Rules（YAML）と iTunes の評価の条件は、0〜100 の値をそのまま境界にする（`gte: 60` は 60 以上、`gt: 65` は 66 以上、`equals: 60` は 60 だけで、3.5 星の 70 は含まない）",
    },
    upgradeKeepsStarConditions: {
      title: "v0.24 までに保存したスマートプレイリストの星の条件は、更新後の初回起動で 1 回だけ新しい数え方に合わせて書き換えられ（`> 3` は `> 3.0` になる）、一致する曲は変わらない",
    },
  },
});
