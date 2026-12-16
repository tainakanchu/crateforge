//! DJ ソフトから来た artist / title を Crateforge のライブラリの曲に特定する。
//!
//! 照合は取り込み済み検出と同じ [`MatchIndex`] の索引と正規化を使う (長さは取れないので
//! `MatchIndex::find` ではなく曲名索引を直接引く)。
//! 1. 曲名 + アーティストが一致 → 1 件なら確定、複数 (別フォーマット等) なら要確認。
//! 2. 括弧書きを外した曲名 + アーティストが一致 → 要確認。
//! 3. 曲名だけ (artist が送られない / 表記が違う場合) → 要確認。

use crate::library_match::{normalize, MatchIndex};

/// title だけで引いたときに返す最大件数。
const MAX_TITLE_ONLY: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// 候補の track_id (確からしい順)。
    pub candidates: Vec<i64>,
    /// 候補が 1 件で、artist + title で一致した (ユーザーの確認が要らない)。
    pub confident: bool,
}

/// セッション中の「この artist/title はこの曲」の記憶に使うキー。
pub fn choice_key(artist: &str, title: &str) -> String {
    format!("{}\u{1}{}", normalize(artist), normalize(title))
}

/// アーティストが同じとみなすか (正規化済み同士)。"A feat. B" と "A" のような
/// 片方がもう片方を含む場合も同じとみなす (短い側が 3 文字以上のとき)。
fn artist_matches(q: &str, row: &str) -> bool {
    if q.is_empty() || row.is_empty() {
        return false;
    }
    if q == row {
        return true;
    }
    let (short, long) = if q.len() <= row.len() {
        (q, row)
    } else {
        (row, q)
    };
    short.chars().count() >= 3 && long.contains(short)
}

fn push_unique(ids: &mut Vec<i64>, id: i64) {
    if !ids.contains(&id) {
        ids.push(id);
    }
}

pub fn resolve(index: &MatchIndex, artist: &str, title: &str) -> Resolution {
    let (exact, loose) = index.find_by_title(title);
    let qa = normalize(artist);
    let by_artist = |rows: &[usize]| -> Vec<i64> {
        let mut ids = Vec::new();
        for &i in rows {
            let r = index.row(i);
            let ok = artist_matches(&qa, &normalize(r.artist.as_deref().unwrap_or("")))
                || artist_matches(&qa, &normalize(r.album_artist.as_deref().unwrap_or("")));
            if ok {
                push_unique(&mut ids, r.track_id);
            }
        }
        ids
    };
    // 1. 曲名 (正規化後) + アーティストが一致。
    let ids = by_artist(&exact);
    if !ids.is_empty() {
        return Resolution {
            confident: ids.len() == 1,
            candidates: ids,
        };
    }
    // 2. 括弧書き ("(Original Mix)" 等) を外せば一致 + アーティストが一致。
    let ids = by_artist(&loose);
    if !ids.is_empty() {
        return Resolution {
            candidates: ids,
            confident: false,
        };
    }
    // 3. 曲名だけ。
    let mut ids = Vec::new();
    for &i in exact.iter().chain(loose.iter()) {
        push_unique(&mut ids, index.row(i).track_id);
        if ids.len() >= MAX_TITLE_ONLY {
            break;
        }
    }
    Resolution {
        candidates: ids,
        confident: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_match::LibraryRow;

    fn row(id: i64, name: &str, artist: &str) -> LibraryRow {
        LibraryRow {
            track_id: id,
            name: Some(name.into()),
            artist: Some(artist.into()),
            album_artist: None,
            album: Some("Album".into()),
            total_time_ms: Some(300_000),
            location_path: Some(format!("/m/{id}.mp3")),
            file_exists: true,
        }
    }

    fn index() -> MatchIndex {
        MatchIndex::new(vec![
            row(1, "Strings of Life", "Rhythim Is Rhythim"),
            row(2, "Strings of Life (Original Mix)", "Rhythim Is Rhythim"),
            row(3, "Plastic Dreams", "Jaydee"),
            row(4, "Plastic Dreams", "Jaydee"),
            row(5, "Can You Feel It", "Mr. Fingers"),
            row(6, "Can You Feel It", "Larry Heard"),
            row(7, "ﾃｸﾉ Song!", "ＡＲＴＩＳＴ"),
        ])
    }

    #[test]
    fn exact_single_is_confident() {
        let r = resolve(
            &index(),
            "Rhythim Is Rhythim",
            "Strings of Life (Original Mix)",
        );
        assert_eq!(r.candidates, vec![2]);
        assert!(r.confident);
    }

    #[test]
    fn bracket_variants_and_duplicates_are_ambiguous() {
        // 括弧なしの曲名 → 完全一致 (1) だけ。括弧付きの別バージョン (2) は出さない。
        let r = resolve(&index(), "Rhythim Is Rhythim", "Strings of Life");
        assert_eq!(r.candidates, vec![1]);
        assert!(r.confident);
        // ライブラリ側に括弧付きしか無い → 括弧外しで一致、要確認。
        let idx = MatchIndex::new(vec![row(9, "Song (Extended Mix)", "Artist")]);
        let r = resolve(&idx, "Artist", "Song");
        assert_eq!(r.candidates, vec![9]);
        assert!(!r.confident);
        // 同じ曲が 2 行 (別フォーマット) → 候補 2 件で要確認。
        let r = resolve(&index(), "Jaydee", "Plastic Dreams");
        assert_eq!(r.candidates, vec![3, 4]);
        assert!(!r.confident);
    }

    #[test]
    fn folding_matches_width_and_case() {
        let r = resolve(&index(), "artist", "テクノ song");
        assert_eq!(r.candidates, vec![7]);
        assert!(r.confident);
    }

    #[test]
    fn title_only_fallback_is_never_confident() {
        // artist が送られない (Traktor でときどき起きる)。
        let r = resolve(&index(), "", "Can You Feel It");
        assert_eq!(r.candidates, vec![5, 6]);
        assert!(!r.confident);
        // artist の表記が違う → title だけで引く。
        let r = resolve(&index(), "Jaydee feat. Someone", "Plastic Dreams");
        assert_eq!(r.candidates, vec![3, 4]);
        assert!(!r.confident);
        let r = resolve(&index(), "Unknown", "Strings of Life");
        assert_eq!(r.candidates, vec![1, 2]);
        assert!(!r.confident);
    }

    #[test]
    fn not_found_and_empty() {
        assert!(resolve(&index(), "X", "Nope").candidates.is_empty());
        assert!(resolve(&index(), "X", "  ").candidates.is_empty());
    }

    #[test]
    fn choice_key_folds() {
        assert_eq!(
            choice_key("Jaydee", "Plastic Dreams"),
            choice_key("JAYDEE", "plastic  dreams!")
        );
        assert_ne!(choice_key("A", "B"), choice_key("AB", ""));
    }
}
