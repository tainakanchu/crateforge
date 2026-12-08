// コマンドパレットの絞り込み用の単純な fuzzy マッチ (#130)。
//
// クエリの文字が順に (飛び飛びでもよい) 含まれていれば一致 (サブシーケンス一致)。
// スコアは次のボーナスの合計。大きいほど上位。
// - 1 文字ごとの基本点
// - 直前の文字に続けて一致 (連続一致)
// - 単語の頭で一致 (先頭・空白や記号の直後・小文字→大文字の境目)
// - 文字列の先頭から一致 (先頭一致)
// - 短い文字列ほど少し上 (同点のとき "similar" を "similar tab" より上にする)
// 大文字小文字は区別しない。空のクエリはすべてに一致 (スコア 0)。

const BASE = 1;
const CONSECUTIVE = 8;
const WORD_START = 8;
const PREFIX = 6;
const GAP_PENALTY = 0.2;

function isWordBoundary(text: string, i: number): boolean {
  if (i === 0) return true;
  const prev = text[i - 1];
  const cur = text[i];
  if (/[\s\-_/.()（）・:]/.test(prev)) return true;
  // camelCase の境目
  return prev === prev.toLowerCase() && cur !== cur.toLowerCase();
}

// 同じクエリで全候補を順に調べるので、正規化した結果を 1 つだけ覚えておく。
let lastQuery = "";
let lastNormalized = "";
function normalizeQuery(query: string): string {
  if (query !== lastQuery) {
    lastQuery = query;
    lastNormalized = query.trim().toLowerCase().replace(/\s+/g, "");
  }
  return lastNormalized;
}

/**
 * text に query がサブシーケンスとして含まれればスコア、含まれなければ null。
 * クエリの空白は無視する ("get info" は "getinfo" として探す)。
 *
 * 一致のさせ方 (クエリの各文字を text のどの位置に当てるか) のうち、スコアが最大のものを動的計画法で求める。
 * (以前の貪欲な探し方は、後ろの単語の頭へ飛んだ結果残りが続かないと、
 *  ほかの当て方があっても null にしていた: "mer" が "Summer Mix" に一致しない、など)
 */
export function fuzzyScore(query: string, text: string): number | null {
  const q = normalizeQuery(query);
  if (q === "") return 0;
  const lower = text.toLowerCase();
  const n = lower.length;
  // text より長いクエリは一致しようがない (長い文字列を貼り付けても全ラベルで DP を回さない)。
  if (q.length > n) return null;
  // toLowerCase で長さが変わる文字 (İ など) があると添字がずれるので、そのときは lower で境目を見る。
  const boundarySrc = text.length === n ? text : lower;
  const NONE = Number.NEGATIVE_INFINITY;

  // prev[j]: クエリの直前の文字を text[j] に当てたときの最大スコア (当てられなければ NONE)。
  let prev: number[] = new Array<number>(n).fill(NONE);
  for (let j = 0; j < n; j++) {
    if (lower[j] !== q[0]) continue;
    prev[j] = BASE + (isWordBoundary(boundarySrc, j) ? WORD_START : 0) + (j === 0 ? PREFIX : 0);
  }
  for (let qi = 1; qi < q.length; qi++) {
    const cur: number[] = new Array<number>(n).fill(NONE);
    // 飛び飛びの一致: prev[k] - GAP_PENALTY * (j - k - 1) の k <= j - 2 での最大を、
    // prev[k] + GAP_PENALTY * k の累積最大として持つ。
    let runMax = NONE;
    for (let j = 0; j < n; j++) {
      if (j >= 2 && prev[j - 2] !== NONE) runMax = Math.max(runMax, prev[j - 2] + GAP_PENALTY * (j - 2));
      if (lower[j] !== q[qi]) continue;
      let best = NONE;
      if (j >= 1 && prev[j - 1] !== NONE) best = prev[j - 1] + CONSECUTIVE;
      if (runMax !== NONE) best = Math.max(best, runMax - GAP_PENALTY * (j - 1));
      if (best === NONE) continue;
      cur[j] = best + BASE + (isWordBoundary(boundarySrc, j) ? WORD_START : 0);
    }
    prev = cur;
    // この文字をどこにも当てられなければ、残りを見るまでもなく不一致。
    if (!cur.some((v) => v !== NONE)) return null;
  }
  let best = NONE;
  for (const v of prev) if (v > best) best = v;
  if (best === NONE) return null;
  // 短いほど少し上 (最大 1 点。ボーナス 1 つより小さい)。
  return best + 1 / (1 + n / 10);
}

/** ラベルと別名のうち最もよく一致したもののスコア。別名は少しだけ割り引く。 */
export function fuzzyScoreAny(query: string, label: string, keywords: readonly string[] = []): number | null {
  let best = fuzzyScore(query, label);
  for (const k of keywords) {
    const s = fuzzyScore(query, k);
    if (s !== null && (best === null || s * 0.95 > best)) best = s * 0.95;
  }
  return best;
}
