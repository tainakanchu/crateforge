//! 自然順 (natural order) の文字列比較 (D10)。
//!
//! 曲名・アーティスト・アルバムの並びで "Bulk Song 2" < "Bulk Song 10" となるよう、
//! 連続した ASCII 数字を数値として比べる。文字は大文字小文字を区別しない
//! (従来の `COLLATE NOCASE` と同じ感覚。非 ASCII も小文字化して比べる)。
//!
//! SQLite には `NATSORT` 照合順序として登録し (`db::register_functions`)、
//! 一覧のソート (`ORDER BY name COLLATE NATSORT`) とスマートプレイリストの並び
//! (`smart::compare_field`) で同じ比較を使う。
//!
//! 性能: 確保 (allocation) をせず 1 文字ずつ比べる。10 万曲の ORDER BY でも
//! 比較回数は n log n ≒ 170 万回程度で、1 回あたり数十 ns に収まる (テスト参照)。

use std::borrow::Cow;
use std::cmp::Ordering;

#[inline]
fn fold(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

/// 自然順で比較する。数字の並びは数値として比べ (先頭の 0 は無視、値が同じなら 0 の
/// 少ない方が先)、それ以外の文字は大文字小文字を区別せずに比べる。
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        let (ca, cb) = match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) => (ca, cb),
        };
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let mut zeros_a = 0usize;
            while ai.peek() == Some(&'0') {
                ai.next();
                zeros_a += 1;
            }
            let mut zeros_b = 0usize;
            while bi.peek() == Some(&'0') {
                bi.next();
                zeros_b += 1;
            }
            // 有効桁を先頭から比べる。桁数が多い方が大きい。桁数が同じなら最初に違った桁で決まる。
            let mut first_diff = Ordering::Equal;
            loop {
                let da = ai.peek().copied().filter(char::is_ascii_digit);
                let db = bi.peek().copied().filter(char::is_ascii_digit);
                match (da, db) {
                    (Some(x), Some(y)) => {
                        if first_diff == Ordering::Equal {
                            first_diff = x.cmp(&y);
                        }
                        ai.next();
                        bi.next();
                    }
                    (Some(_), None) => return Ordering::Greater,
                    (None, Some(_)) => return Ordering::Less,
                    (None, None) => break,
                }
            }
            if first_diff != Ordering::Equal {
                return first_diff;
            }
            if zeros_a != zeros_b {
                return zeros_a.cmp(&zeros_b);
            }
            continue;
        }
        let (la, lb) = (fold(ca), fold(cb));
        if la != lb {
            return la.cmp(&lb);
        }
        ai.next();
        bi.next();
    }
}

/// 並べ替えに使う文字列 (#156)。読み (`sort_name` などの Sort 項目) があればそれ、
/// 無ければ表示値。どちらも空 (NULL・空白のみ) なら `None`。
///
/// 選んだ値は [`fold_for_sort`] で畳む。比較は [`natural_cmp`] (SQLite の `NATSORT`) で行うので、
/// 大文字小文字・数字の並びはそちらが扱う。
pub fn sort_key<'a>(explicit: Option<&'a str>, display: Option<&'a str>) -> Option<Cow<'a, str>> {
    let nonblank = |v: Option<&'a str>| v.map(str::trim).filter(|s| !s.is_empty());
    nonblank(explicit)
        .or_else(|| nonblank(display))
        .map(fold_for_sort)
}

/// 並べ替え用に畳む: 全角・半角 (NFKC)・カタカナ→ひらがな・大文字小文字
/// ([`crate::text_fold::fold`] の Light。検索の字体ゆれ設定とは無関係に常に同じ)。
/// ひらがなは Unicode の並びがほぼ五十音順 (清音・濁音・小書きが隣り合う) なので、かなの曲名は
/// かな順に近く並ぶ。漢字は読みが分からないので文字コード順のまま (読みは Sort 項目で与える)。
/// 先頭の "The " などは取り除かない。ASCII だけの文字列は何も変わらないのでそのまま返す。
pub fn fold_for_sort(s: &str) -> Cow<'_, str> {
    use unicode_normalization::{is_nfkc_quick, IsNormalized, UnicodeNormalization};
    if s.is_ascii() {
        return Cow::Borrowed(s);
    }
    // NFKC 済みかを先に確かめる (全角英数・半角カナなどが無ければ正規化の確保を省く)。
    // スマートプレイリストの並べ替えは比較のたびにこれを呼ぶので、よくある文字列を安く済ませる。
    let normalized: Cow<'_, str> = if is_nfkc_quick(s.chars()) == IsNormalized::Yes {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(s.nfkc().collect())
    };
    Cow::Owned(
        normalized
            .to_lowercase()
            .chars()
            .map(crate::text_fold::kata_to_hira)
            .collect(),
    )
}

/// 読み (Sort 項目) を考慮した自然順の比較。空 (どちらも無い) は `""` として比べる
/// (値なしを末尾に置くのは呼び出し側)。スマートプレイリストの並び (`smart::compare_field`) が使い、
/// 一覧の `ORDER BY sort_key(...) COLLATE NATSORT` と同じ並びにする。
pub fn cmp_with_sort(
    a_explicit: Option<&str>,
    a_display: Option<&str>,
    b_explicit: Option<&str>,
    b_display: Option<&str>,
) -> Ordering {
    let a = sort_key(a_explicit, a_display);
    let b = sort_key(b_explicit, b_display);
    natural_cmp(a.as_deref().unwrap_or(""), b.as_deref().unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(mut v: Vec<&str>) -> Vec<&str> {
        v.sort_by(|a, b| natural_cmp(a, b));
        v
    }

    #[test]
    fn numbers_compare_by_value() {
        assert_eq!(
            sorted(vec![
                "Bulk Song 10",
                "Bulk Song 2",
                "Bulk Song 1",
                "Bulk Song 100"
            ]),
            vec![
                "Bulk Song 1",
                "Bulk Song 2",
                "Bulk Song 10",
                "Bulk Song 100"
            ]
        );
        assert_eq!(natural_cmp("Track 9", "Track 10"), Ordering::Less);
        assert_eq!(natural_cmp("a10b2", "a10b10"), Ordering::Less);
        // 先頭の 0 は値として無視し、同値なら 0 が少ない方が先。
        assert_eq!(natural_cmp("01", "1"), Ordering::Greater);
        assert_eq!(natural_cmp("007", "8"), Ordering::Less);
        assert_eq!(natural_cmp("0", "00"), Ordering::Less);
        assert_eq!(natural_cmp("0", "1"), Ordering::Less);
        // 非常に長い数字列でも桁あふれしない。
        assert_eq!(
            natural_cmp("x 99999999999999999999999", "x 100000000000000000000000"),
            Ordering::Less
        );
    }

    #[test]
    fn letters_ignore_case_like_nocase() {
        assert_eq!(natural_cmp("abc", "ABC"), Ordering::Equal);
        assert_eq!(natural_cmp("apple", "Banana"), Ordering::Less);
        assert_eq!(natural_cmp("Ärger", "ärger"), Ordering::Equal);
        assert_eq!(natural_cmp("", "a"), Ordering::Less);
        assert_eq!(natural_cmp("song", "song 2"), Ordering::Less);
        // 数字は文字より前 (ASCII 順と同じ)。
        assert_eq!(natural_cmp("2 Unlimited", "ABBA"), Ordering::Less);
    }

    /// 10 万件のソートが現実的な時間で終わること (debug ビルドでも数百 ms 程度)。
    #[test]
    fn sorts_100k_quickly() {
        let mut v: Vec<String> = (0..100_000u32)
            .map(|i| format!("Bulk Song {} {}", (i * 7919) % 100_000, i % 13))
            .collect();
        let start = std::time::Instant::now();
        v.sort_by(|a, b| natural_cmp(a, b));
        let elapsed = start.elapsed();
        assert!(v
            .windows(2)
            .all(|w| natural_cmp(&w[0], &w[1]) != Ordering::Greater));
        assert!(elapsed.as_secs() < 10, "{elapsed:?}");
    }

    fn by_key(mut v: Vec<(Option<&'static str>, &'static str)>) -> Vec<&'static str> {
        v.sort_by(|a, b| cmp_with_sort(a.0, Some(a.1), b.0, Some(b.1)));
        v.into_iter().map(|(_, d)| d).collect()
    }

    /// 表示値の畳み込み: カタカナ・ひらがな・半角カナ・全角英数・大文字小文字を同じに扱う (#156)。
    // covers: trackList.nameSortOrder
    #[test]
    fn sort_key_folds_kana_width_and_case() {
        let k = |s: &str| sort_key(None, Some(s)).unwrap().into_owned();
        assert_eq!(k("サクラ"), k("さくら"));
        assert_eq!(k("ｻｸﾗ"), k("さくら"));
        assert_eq!(natural_cmp(&k("ＡＢＣ"), &k("abc")), Ordering::Equal);
        assert_eq!(natural_cmp(&k("Abc"), &k("aBC")), Ordering::Equal);
        // 全角数字も自然順の数字になる。
        assert_eq!(natural_cmp(&k("曲 ２"), &k("曲 10")), Ordering::Less);
        // ASCII は確保しない。
        assert!(matches!(
            sort_key(None, Some("Song")),
            Some(Cow::Borrowed("Song"))
        ));
        // 空白のみ・NULL は値なし。
        assert_eq!(sort_key(None, Some("  ")), None);
        assert_eq!(sort_key(Some(""), None), None);
    }

    /// 畳み方は検索の字体ゆれ吸収の Light (`text_fold::fold`) と同じ。
    #[test]
    fn fold_for_sort_matches_light_fold() {
        use crate::text_fold::{fold, FoldLevel};
        for s in [
            "サクラ",
            "ｻｸﾞﾗ",
            "ＡＢＣ　ｄｅｆ",
            "Ärger",
            "ヴァイオリン",
            "東京 Tokyo",
            "ｶﾞｷﾞ",
        ] {
            assert_eq!(fold_for_sort(s), fold(s, FoldLevel::Light), "{s}");
        }
    }

    /// 読み (Sort 項目) があれば表示値より優先する。空白のみの読みは無いのと同じ。
    #[test]
    fn explicit_sort_value_wins() {
        assert_eq!(
            sort_key(Some("あいう"), Some("漢字")).as_deref(),
            Some("あいう")
        );
        assert_eq!(
            sort_key(Some("アイウ"), Some("漢字")).as_deref(),
            Some("あいう")
        );
        assert_eq!(sort_key(Some("  "), Some("Beta")).as_deref(), Some("Beta"));
        assert_eq!(
            sort_key(Some("Beatles"), Some("The Beatles")).as_deref(),
            Some("Beatles")
        );
    }

    /// かな順に近い並び: カタカナとひらがなが混ざっても五十音順に、漢字は読みを与えればその位置に。
    #[test]
    fn japanese_titles_sort_by_kana() {
        assert_eq!(
            by_key(vec![
                (None, "さくら"),
                (None, "アイ"),
                (None, "かぜ"),
                (None, "ガラス"),
                (None, "Zebra"),
                (None, "apple"),
            ]),
            vec!["apple", "Zebra", "アイ", "かぜ", "ガラス", "さくら"]
        );
        // 漢字は読みが無いと文字コード順 (かなより後ろ)。読みを付けるとその位置に入る。
        assert_eq!(
            by_key(vec![(None, "さくら"), (None, "海"), (None, "あめ")]),
            vec!["あめ", "さくら", "海"]
        );
        assert_eq!(
            by_key(vec![(None, "さくら"), (Some("うみ"), "海"), (None, "あめ")]),
            vec!["あめ", "海", "さくら"]
        );
    }
}
