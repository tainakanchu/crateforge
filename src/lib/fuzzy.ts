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

/** text に query がサブシーケンスとして含まれればスコア、含まれなければ null。 */
export function fuzzyScore(query: string, text: string): number | null {
  const q = query.trim().toLowerCase();
  if (q === "") return 0;
  const lower = text.toLowerCase();

  // 貪欲に先頭から拾うと「単語の頭」を取り逃すので、各位置から始めた一致のうち最良を取る。
  let best: number | null = null;
  for (let start = lower.indexOf(q[0]); start !== -1; start = lower.indexOf(q[0], start + 1)) {
    let score = 0;
    let ti = start;
    let prevMatch = -2;
    let ok = true;
    for (let qi = 0; qi < q.length; qi++) {
      const ch = q[qi];
      if (ch === " ") continue;
      // 単語の頭で一致する位置を優先して探し、無ければ最初の位置。
      let found = -1;
      for (let j = ti; j < lower.length; j++) {
        if (lower[j] !== ch) continue;
        if (found === -1) found = j;
        if (j === prevMatch + 1 || isWordBoundary(text, j)) {
          found = j;
          break;
        }
      }
      if (found === -1) {
        ok = false;
        break;
      }
      score += BASE;
      if (found === prevMatch + 1) score += CONSECUTIVE;
      if (isWordBoundary(text, found)) score += WORD_START;
      if (found === 0 && qi === 0) score += PREFIX;
      if (prevMatch >= 0) score -= GAP_PENALTY * (found - prevMatch - 1);
      prevMatch = found;
      ti = found + 1;
    }
    if (!ok) break; // これより後ろから始めても足りない
    // 短いほど少し上 (最大 1 点。ボーナス 1 つより小さい)。
    score += 1 / (1 + lower.length / 10);
    if (best === null || score > best) best = score;
  }
  return best;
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
