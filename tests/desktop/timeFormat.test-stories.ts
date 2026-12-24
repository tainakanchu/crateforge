import { defineStories } from "behoove";

export const timeFormat = defineStories({
  id: "timeFormat",
  title: "時間表示",
  refs: ["docs/ui-spec.md §3.8"],
  stories: {
    hourBoundary: {
      title: "曲の長さ・合計時間・再生位置のどれも、1 時間未満は m:ss、1 時間以上（ちょうどを含む）は h:mm:ss で表示する（59:59 の次は 1:00:00）",
    },
    subSecondTruncated: {
      title: "時間の秒未満は四捨五入せず切り捨てて表示する（59.999 秒は 0:59）",
    },
    unknownTrackLengthBlank: {
      title: "曲の長さが分からないときは、0:00 ではなく空欄にする（Get Info・トリアージ・重複確認のツールチップを除く）",
    },
    unknownLengthInLabeledFields: {
      title: "曲の長さが分からないとき、Get Info とトリアージでは「—」、重複確認のツールチップでは「-」と表示する",
    },
    emptyTotalShowsZero: {
      title: "合計時間（Crate・次に再生・Gig Readiness のセット）は、合計が 0（長さの分からない曲だけ）のときも空欄にせず 0:00 と表示する",
    },
    playerTimeWithoutValue: {
      title: "プレイヤーバーの再生位置は値が無いとき 0:00、残り時間は先頭に - を付け、値が無いときは -0:00 と表示する",
    },
  },
});
