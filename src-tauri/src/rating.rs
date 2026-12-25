//! rating 列 (0〜100、★1 つ = 20) と星の相互変換。
//!
//! 星で書かれた条件の意味は **検索構文 `rating:` とスマートプレイリストで共通** (#199)。
//! 整数で書いた `n` は「n〜n.5 星」(rating `20n..=20n+19`)、小数点付きの値はちょうどその値:
//!
//! | 条件 | 一致する rating |
//! |---|---|
//! | `3` (整数) | 60〜79 (3 星と 3.5 星。`0` は 0〜19) |
//! | `3.0` / `3.5` (小数点付き) | 60 だけ / 70 だけ |
//! | `>=3` / `>3` / `<3` / `<=3` | 60 以上 / 80 以上 / 59 以下 / 79 以下 (区間 60〜79 の外側・内側) |
//! | `>=3.5` / `>3.5` / `<3.5` / `<=3.5` | 70 以上 / 71 以上 / 69 以下 / 70 以下 (連続値の比較) |
//! | `is not` | `is` の補集合 |
//!
//! | 関数 | 使う場所 |
//! |---|---|
//! | [`parse_star_range`] | 検索構文 `rating:` (SQL の BETWEEN に渡す区間。値は 0.5 刻みのみ) |
//! | [`rating_matches_stars`] | スマートプレイリストの条件 (同じ規則。`2.45` など格子に無い小数も可) |
//! | [`rating_to_star_literal`] | YAML ルール / iTunes 条件の境界値 (0-100) を小数点付きの星に写す |
//! | [`rating_to_stars_exact`] | 割るだけの単位換算 |
//! | [`rating_to_whole_stars`] | USB エクスポートの整数星 (半星は切り上げ。CDJ 側の表現で、条件の判定ではない) |

/// rating 列に入れてよい値の範囲 (iTunes 互換)。
pub const RATING_RANGE: std::ops::RangeInclusive<i64> = 0..=100;

/// rating を [`RATING_RANGE`] に収める。星クリック (`set_rating`)・
/// `POST /api/tracks/{id}/rating`・GUI の Get Info が使う。`PATCH /api/tracks*` は収めずに
/// 範囲外を 400 で返す (`db::tracks::CheckedTrackEdit`)。
pub fn clamp_rating(rating: i64) -> i64 {
    rating.clamp(*RATING_RANGE.start(), *RATING_RANGE.end())
}

/// rating スケールの値を **丸めずに** 星へ (20 で割るだけ)。
/// YAML ルール・iTunes の Smart Criteria の境界値をスマート条件 (星) に写すのに使う。
pub fn rating_to_stars_exact(v: f64) -> f64 {
    v / 20.0
}

/// 0–100 → 0–5 の **整数星** (半星は切り上げ)。USB エクスポート用。
pub fn rating_to_whole_stars(r: i64) -> u8 {
    ((r.clamp(0, 100) + 10) / 20) as u8
}

/// 星の値 (0..=5, 0.5 刻み) を rating 列の 10 の倍数に。範囲外/半端な値は None。
pub fn parse_star_value(s: &str) -> Option<i64> {
    let v: f64 = s.trim().parse().ok()?;
    let doubled = v * 2.0;
    if !(0.0..=10.0).contains(&doubled) || (doubled - doubled.round()).abs() > 1e-9 {
        return None;
    }
    Some(doubled.round() as i64 * 10)
}

/// 条件に書かれた星の値 1 つ。**整数で書いたか小数点付きで書いたか** で意味が変わる (#199):
/// - [`StarLiteral::Whole`] (`3`) — 「n 〜 n.5 星」の区間。rating `20n ..= 20n+19`。
/// - [`StarLiteral::Exact`] (`3.0` / `3.5` / `2.45`) — 星を連続値 (rating ÷ 20) とみなした
///   ちょうどその値。rating `20v` の 1 点。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StarLiteral {
    Whole(i64),
    Exact(f64),
}

impl StarLiteral {
    /// 文字列を読む。小数点を含めば `Exact`、含まなければ `Whole`。数値として読めなければ None。
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if !s.contains('.') {
            if let Ok(n) = s.parse::<i64>() {
                return Some(Self::Whole(n));
            }
        }
        let v: f64 = s.parse().ok()?;
        v.is_finite().then_some(Self::Exact(v))
    }

    /// この値が表す rating の閉区間 (下端, 上端)。`Exact` は 1 点 (10 の倍数とは限らない)。
    pub fn rating_bounds(self) -> (f64, f64) {
        match self {
            Self::Whole(n) => {
                let lo = n.saturating_mul(20) as f64;
                (lo, lo + 19.0)
            }
            Self::Exact(v) => (v * 20.0, v * 20.0),
        }
    }

    fn stars(self) -> f64 {
        match self {
            Self::Whole(n) => n as f64,
            Self::Exact(v) => v,
        }
    }
}

/// 検索構文で使える星の値 1 つ (0..=5、0.5 刻み) を読み、rating 列 (0..=100) の区間にする。
/// 整数 `n` は `20n ..= 20n+19` (5 は 100 で頭打ち)、小数点付き (`3.0` / `3.5`) はその値だけ。
fn search_bounds(s: &str) -> Option<(StarLiteral, i64, i64)> {
    let r = parse_star_value(s)?;
    let lit = StarLiteral::parse(s)?;
    Some(match lit {
        StarLiteral::Whole(_) => (lit, r, (r + 19).min(100)),
        StarLiteral::Exact(_) => (lit, r, r),
    })
}

/// 検索構文 `rating:` の値を rating 列 (0..=100) の範囲に写す。意味は [`rating_matches_stars`] と同じ:
/// - `3` — 3〜3.5 星 (60〜79)。`3.0` — 3 星だけ (60)。`3.5` — 3.5 星だけ (70)。
/// - `3.5-5` — 下限の値の下端 〜 上限の値の上端。
/// - `>=n` は下端以上、`>n` は上端より上、`<n` は下端より下、`<=n` は上端以下
///   (`>3` = 80 以上、`>3.0` = 61 以上、`<=3` = 79 以下、`<=3.0` = 60 以下)。
///
/// rating が NULL の曲は 0 星扱い (COALESCE) なので `rating:0` で未評価を拾える。
pub fn parse_star_range(s: &str) -> Option<(i64, i64)> {
    let s = s.trim();
    if let Some(v) = s.strip_prefix(">=") {
        let (_, lo, _) = search_bounds(v)?;
        return Some((lo, 100));
    }
    if let Some(v) = s.strip_prefix("<=") {
        let (_, _, hi) = search_bounds(v)?;
        return Some((0, hi));
    }
    if let Some(v) = s.strip_prefix('>') {
        let (_, _, hi) = search_bounds(v)?;
        return (hi < 100).then_some((hi + 1, 100));
    }
    if let Some(v) = s.strip_prefix('<') {
        let (_, lo, _) = search_bounds(v)?;
        return (lo > 0).then_some((0, lo - 1));
    }
    if let Some((a, b)) = s.split_once('-') {
        let (a, b) = (search_bounds(a)?, search_bounds(b)?);
        let (first, last) = if a.0.stars() <= b.0.stars() {
            (a, b)
        } else {
            (b, a)
        };
        return Some((first.1, last.2));
    }
    let (_, lo, hi) = search_bounds(s)?;
    Some((lo, hi))
}

/// 星の条件の比較の種類 (スマートプレイリストの is / > / >= / < / <=)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarCmp {
    Eq,
    Gt,
    Gte,
    Lt,
    Lte,
}

/// rating (0〜100) が「星の値 `literal` に対する比較 `cmp`」を満たすか。読めない値は None。
///
/// 値の区間 ([`StarLiteral::rating_bounds`]) を `[lo, hi]` として:
/// `Eq` は lo〜hi、`Gte` は lo 以上、`Gt` は hi より上、`Lt` は lo より下、`Lte` は hi 以下。
/// 整数 `3` は区間 60〜79、小数点付き `3.0` / `3.5` / `2.45` は 1 点 (60 / 70 / 49) なので、
/// 小数点付きの値は星を連続値 (rating ÷ 20) とみなした普通の比較になる。
/// 半星の格子上では検索構文 [`parse_star_range`] と全 rating で同じ結果になる (テストで固定)。
pub fn rating_matches_stars(rating: i64, cmp: StarCmp, literal: &str) -> Option<bool> {
    const EPS: f64 = 1e-9;
    let r = clamp_rating(rating) as f64;
    let (lo, hi) = StarLiteral::parse(literal)?.rating_bounds();
    Some(match cmp {
        StarCmp::Eq => r >= lo - EPS && r <= hi + EPS,
        StarCmp::Gt => r > hi + EPS,
        StarCmp::Gte => r >= lo - EPS,
        StarCmp::Lt => r < lo - EPS,
        StarCmp::Lte => r <= hi + EPS,
    })
}

/// rating スケール (0-100) の境界値を、スマート条件の **ちょうどその値** を表す星の文字列にする。
/// 必ず小数点を付ける (60 → `"3.0"`、65 → `"3.25"`)。整数で書くと「n〜n.5 星」の区間になって
/// しまうため。YAML ルール・iTunes の Smart Criteria の変換が使う。
pub fn rating_to_star_literal(v: f64) -> String {
    let s = format!("{}", rating_to_stars_exact(v));
    if s.contains('.') || !rating_to_stars_exact(v).is_finite() {
        s
    } else {
        format!("{s}.0")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPS: [(StarCmp, &str); 5] = [
        (StarCmp::Eq, ""),
        (StarCmp::Gt, ">"),
        (StarCmp::Gte, ">="),
        (StarCmp::Lt, "<"),
        (StarCmp::Lte, "<="),
    ];

    /// 検索構文で書ける値 (整数 0〜5 と小数点付きの 0.0〜5.0) すべて。
    fn grid_literals() -> Vec<String> {
        let mut v: Vec<String> = (0..=5).map(|n| n.to_string()).collect();
        v.extend((0..=10).map(|h| format!("{:.1}", h as f64 / 2.0)));
        v
    }

    /// スマートプレイリストの判定 (rating_matches_stars) は、検索構文で書ける値では検索構文の区間
    /// (parse_star_range) と全 rating・全演算子で一致する。
    // covers: rating.starConditionRange
    #[test]
    fn smart_rating_matches_search_syntax() {
        for lit in grid_literals() {
            for (cmp, prefix) in OPS {
                let range = parse_star_range(&format!("{prefix}{lit}"));
                for rating in 0..=100 {
                    let by_search = range.is_some_and(|(lo, hi)| (lo..=hi).contains(&rating));
                    assert_eq!(
                        rating_matches_stars(rating, cmp, &lit),
                        Some(by_search),
                        "rating {rating} {prefix}{lit}"
                    );
                }
            }
        }
    }

    /// is / is not は補集合、< / is / > は全 rating を重なりなく分ける。
    // covers: rating.starConditionRange
    #[test]
    fn comparisons_partition_ratings() {
        let mut lits = grid_literals();
        lits.extend(["2.45", "3.25", "7", "-1"].map(String::from));
        for lit in &lits {
            for rating in -5..=105 {
                let m = |cmp| rating_matches_stars(rating, cmp, lit).unwrap();
                let (lt, eq, gt) = (m(StarCmp::Lt), m(StarCmp::Eq), m(StarCmp::Gt));
                assert_eq!(
                    [lt, eq, gt].iter().filter(|b| **b).count(),
                    1,
                    "{rating} vs {lit}"
                );
                assert_eq!(m(StarCmp::Gte), eq || gt, "{rating} >= {lit}");
                assert_eq!(m(StarCmp::Lte), lt || eq, "{rating} <= {lit}");
            }
        }
    }

    /// #199 の表: 3 星 (60)・3.5 星 (70)・4 星 (80) の曲に対する各演算子。
    #[test]
    fn issue_199_table() {
        let cases: [(&str, [bool; 3]); 15] = [
            ("3", [true, true, false]),
            ("3.0", [true, false, false]),
            ("3.5", [false, true, false]),
            (">=3", [true, true, true]),
            (">3", [false, false, true]),
            ("<3", [false, false, false]),
            ("<=3", [true, true, false]),
            (">=3.0", [true, true, true]),
            (">3.0", [false, true, true]),
            ("<=3.0", [true, false, false]),
            (">=3.5", [false, true, true]),
            (">3.5", [false, false, true]),
            ("<3.5", [true, false, false]),
            ("<=3.5", [true, true, false]),
            ("3-3.5", [true, true, false]),
        ];
        for (q, expected) in cases {
            let range = parse_star_range(q).unwrap();
            for (rating, want) in [60, 70, 80].into_iter().zip(expected) {
                assert_eq!(
                    (range.0..=range.1).contains(&rating),
                    want,
                    "rating:{q} vs {rating}"
                );
            }
        }
    }

    /// 代表例: 整数は半星を含む区間、小数点付きはその値だけ、格子に無い小数は rating ÷ 20 と比べる。
    #[test]
    fn smart_rating_examples() {
        let m = |rating, cmp, lit| rating_matches_stars(rating, cmp, lit).unwrap();
        // is 0 = 0〜19 (未評価〜0.5 星)、is 0.0 = 0 だけ。
        assert!(m(0, StarCmp::Eq, "0"));
        assert!(m(19, StarCmp::Eq, "0"));
        assert!(!m(20, StarCmp::Eq, "0"));
        assert!(m(0, StarCmp::Eq, "0.0"));
        assert!(!m(10, StarCmp::Eq, "0.0"));
        // is 3 = 60〜79、is 3.0 = 60、is 3.5 = 70。
        assert!(m(60, StarCmp::Eq, "3"));
        assert!(m(70, StarCmp::Eq, "3"));
        assert!(!m(80, StarCmp::Eq, "3"));
        assert!(m(60, StarCmp::Eq, " 3.0 "));
        assert!(!m(70, StarCmp::Eq, "3.0"));
        assert!(m(70, StarCmp::Eq, "3.5"));
        assert!(!m(60, StarCmp::Eq, "3.5"));
        // 10 の倍数でない rating: 65 は 3 の区間に入るが、3.0 にも 3.5 にも一致しない。
        assert!(m(65, StarCmp::Eq, "3"));
        assert!(!m(65, StarCmp::Eq, "3.0"));
        assert!(!m(65, StarCmp::Eq, "3.5"));
        assert!(m(65, StarCmp::Gt, "3.0"));
        assert!(m(65, StarCmp::Eq, "3.25"));
        // 格子に無い小数は rating ÷ 20 と比べる (iTunes の「> 49」= 2.45 星)。
        assert!(!m(49, StarCmp::Gt, "2.45"));
        assert!(m(50, StarCmp::Gt, "2.45"));
        // 範囲外の rating は 0〜100 に収めてから判定する。
        assert!(m(250, StarCmp::Eq, "5"));
        assert!(m(250, StarCmp::Eq, "5.0"));
        assert!(m(-5, StarCmp::Eq, "0"));
        // 数値として読めない値は None。
        assert_eq!(rating_matches_stars(60, StarCmp::Eq, "three"), None);
        assert_eq!(rating_matches_stars(60, StarCmp::Eq, ""), None);
    }

    #[test]
    fn star_literal_parse() {
        assert_eq!(StarLiteral::parse("3"), Some(StarLiteral::Whole(3)));
        assert_eq!(StarLiteral::parse(" 3.0 "), Some(StarLiteral::Exact(3.0)));
        assert_eq!(StarLiteral::parse("3.5"), Some(StarLiteral::Exact(3.5)));
        assert_eq!(StarLiteral::parse("x"), None);
        assert_eq!(StarLiteral::parse("NaN"), None);
    }

    /// 変換用の文字列は必ず小数点付き (整数で書くと区間の意味になるため)。
    #[test]
    fn star_literal_from_rating() {
        assert_eq!(rating_to_star_literal(60.0), "3.0");
        assert_eq!(rating_to_star_literal(0.0), "0.0");
        assert_eq!(rating_to_star_literal(100.0), "5.0");
        assert_eq!(rating_to_star_literal(70.0), "3.5");
        assert_eq!(rating_to_star_literal(65.0), "3.25");
        assert_eq!(rating_to_star_literal(49.0), "2.45");
    }

    /// 条件の判定に使わない 2 つの変換: 割るだけ (境界値の単位換算) と、USB エクスポートの整数星。
    #[test]
    fn unit_conversions() {
        assert_eq!(rating_to_stars_exact(65.0), 3.25);
        assert_eq!(rating_to_stars_exact(49.0), 2.45);
        assert_eq!(rating_to_stars_exact(250.0), 12.5);
        for (r, whole) in [
            (0, 0),
            (10, 1),
            (19, 1),
            (20, 1),
            (65, 3),
            (70, 4),
            (100, 5),
        ] {
            assert_eq!(rating_to_whole_stars(r), whole, "whole of {r}");
        }
        assert_eq!(rating_to_whole_stars(250), 5);
        assert_eq!(rating_to_whole_stars(-5), 0);
    }

    #[test]
    fn parse_star_value_accepts_half_steps_only() {
        assert_eq!(parse_star_value("0"), Some(0));
        assert_eq!(parse_star_value(" 3.5 "), Some(70));
        assert_eq!(parse_star_value("5"), Some(100));
        assert_eq!(parse_star_value("5.5"), None);
        assert_eq!(parse_star_value("-1"), None);
        assert_eq!(parse_star_value("3.2"), None);
        assert_eq!(parse_star_value("x"), None);
    }

    /// 検索構文: 整数 n は n〜n.5 星、小数点付きはその値だけ。
    // covers: rating.starConditionRange
    #[test]
    fn search_ranges() {
        assert_eq!(parse_star_range("0"), Some((0, 19)));
        assert_eq!(parse_star_range("3"), Some((60, 79)));
        assert_eq!(parse_star_range("3.0"), Some((60, 60)));
        assert_eq!(parse_star_range("3.5"), Some((70, 70)));
        assert_eq!(parse_star_range("4"), Some((80, 99)));
        assert_eq!(parse_star_range("5"), Some((100, 100)));
        assert_eq!(parse_star_range("3.5-5"), Some((70, 100)));
        assert_eq!(parse_star_range("4-5"), Some((80, 100)));
        assert_eq!(parse_star_range("5-3"), Some((60, 100)));
        assert_eq!(parse_star_range("3-3.5"), Some((60, 70)));
        assert_eq!(parse_star_range(">=3.5"), Some((70, 100)));
        assert_eq!(parse_star_range(">3"), Some((80, 100)));
        assert_eq!(parse_star_range(">3.0"), Some((61, 100)));
        assert_eq!(parse_star_range("<=2"), Some((0, 59)));
        assert_eq!(parse_star_range("<=2.0"), Some((0, 40)));
        assert_eq!(parse_star_range("<2.5"), Some((0, 49)));
        assert_eq!(parse_star_range(">5"), None);
        assert_eq!(parse_star_range("<0"), None);
        assert_eq!(parse_star_range("3.3"), None);
        assert_eq!(parse_star_range("abc"), None);
    }
}
