/**
 * 並べ替えのキー (#156)。サーバーの `natural_sort::sort_key` / `natural_cmp`
 * (SQLite の `sort_key(読み, 表示値) COLLATE NATSORT`) と同じ規則で、クライアント側で
 * 束ねた一覧 (Inbox / 最近再生のアルバム表示) もサーバーの一覧と同じ並びにする。
 *
 * - 読み (Sort Name / Sort Artist / Sort Album / Sort Album Artist) があればそれ、無ければ表示値。
 * - 全角半角 (NFKC)・大文字小文字・カタカナ→ひらがなを畳む。かなはほぼ五十音順に並ぶ。
 *   漢字は読みが分からないので文字コード順 (読みは Sort 項目で与える)。先頭の "The " は取らない。
 * - 比較は自然順 ("Song 2" < "Song 10")。
 */

/** カタカナ (U+30A1..U+30F6) をひらがなへ。 */
function kataToHira(s: string): string {
  return s.replace(/[\u30a1-\u30f6]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0x60));
}

/** 並べ替え用に畳む (サーバーの `fold_for_sort` と同じ)。 */
export function foldForSort(s: string): string {
  // eslint-disable-next-line no-control-regex
  if (/^[\x00-\x7f]*$/.test(s)) return s;
  return kataToHira(s.normalize("NFKC").toLowerCase());
}

/** 読み → 表示値の順に、空白のみでない最初の値を畳んで返す。どちらも空なら null。 */
export function sortKeyOf(
  explicit: string | null | undefined,
  display: string | null | undefined,
): string | null {
  const pick = (v: string | null | undefined) => {
    const t = (v ?? "").trim();
    return t ? t : null;
  };
  const v = pick(explicit) ?? pick(display);
  return v == null ? null : foldForSort(v);
}

function isDigit(c: string | undefined): boolean {
  return c !== undefined && c >= "0" && c <= "9";
}

/** 1 文字の小文字 (サーバーと同じく小文字化した先頭の 1 文字) のコードポイント。 */
function foldChar(c: string): number {
  const lower = c.toLowerCase();
  return lower.codePointAt(0) ?? 0;
}

/** 自然順の比較 (サーバーの `natural_cmp`)。数字の並びは数値として、文字は大文字小文字を区別せずに比べる。 */
export function naturalCompare(a: string, b: string): number {
  const as = Array.from(a);
  const bs = Array.from(b);
  let i = 0;
  let j = 0;
  for (;;) {
    if (i >= as.length && j >= bs.length) return 0;
    if (i >= as.length) return -1;
    if (j >= bs.length) return 1;
    const ca = as[i];
    const cb = bs[j];
    if (isDigit(ca) && isDigit(cb)) {
      let za = 0;
      while (as[i] === "0") {
        i++;
        za++;
      }
      let zb = 0;
      while (bs[j] === "0") {
        j++;
        zb++;
      }
      let firstDiff = 0;
      for (;;) {
        const da = isDigit(as[i]) ? as[i] : undefined;
        const db = isDigit(bs[j]) ? bs[j] : undefined;
        if (da !== undefined && db !== undefined) {
          if (firstDiff === 0 && da !== db) firstDiff = da < db ? -1 : 1;
          i++;
          j++;
        } else if (da !== undefined) {
          return 1;
        } else if (db !== undefined) {
          return -1;
        } else {
          break;
        }
      }
      if (firstDiff !== 0) return firstDiff;
      if (za !== zb) return za < zb ? -1 : 1;
      continue;
    }
    const la = foldChar(ca);
    const lb = foldChar(cb);
    if (la !== lb) return la < lb ? -1 : 1;
    i++;
    j++;
  }
}

/** 読みを考慮した比較。どちらも空なら "" として比べる (値なしを末尾に置くのは呼び出し側)。 */
export function compareWithSort(
  aExplicit: string | null | undefined,
  aDisplay: string | null | undefined,
  bExplicit: string | null | undefined,
  bDisplay: string | null | undefined,
): number {
  return naturalCompare(sortKeyOf(aExplicit, aDisplay) ?? "", sortKeyOf(bExplicit, bDisplay) ?? "");
}
