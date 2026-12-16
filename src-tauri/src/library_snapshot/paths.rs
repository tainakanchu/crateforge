//! スナップショットのファイル名サニタイズとバケット決定 (#274)。
//!
//! - ファイル名は Windows / macOS / Linux のどれでも作れる形にする。
//! - 衝突判定は「サニタイズ後の小文字キー」で行う (大文字小文字を区別しない FS 対策)。
//! - アーティストは 256 バケット (`artists/<bb>/`) に散らし、1 ディレクトリの件数を
//!   GitHub の一覧上限 (1000) より十分小さく保つ。

use unicode_normalization::UnicodeNormalization;

/// ファイル名 (拡張子を除く) の UTF-8 での上限バイト数。
pub const MAX_NAME_BYTES: usize = 120;

/// グループの同一判定キー: NFC 正規化 + 小文字化。
pub fn group_key(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

/// 表示名をファイル / ディレクトリ名に使える形へサニタイズする。
pub fn sanitize_name(name: &str) -> String {
    let nfc: String = name.nfc().collect();
    let replaced: String = nfc
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = replaced.trim_matches(|c: char| c.is_whitespace() || c == '.');
    let mut out = truncate_utf8(trimmed, MAX_NAME_BYTES);
    // 切り詰めで末尾に空白・ドットが来ることがあるので再度落とす。
    let t = out
        .trim_end_matches(|c: char| c.is_whitespace() || c == '.')
        .len();
    out.truncate(t);
    if out.is_empty() {
        return "_".to_string();
    }
    if is_windows_reserved(&out) {
        // 予約名はステム (最初のドットより前) で判定されるので、ステムの直後に `_` を入れる
        // (`CON` → `CON_`、`Aux.Mix` → `Aux_.Mix`)。
        let stem_end = out.find('.').unwrap_or(out.len());
        let stem_end = out[..stem_end].trim_end().len();
        out.insert(stem_end, '_');
        if out.len() > MAX_NAME_BYTES {
            // 1 バイト増えて上限を超えたら末尾を詰める (ステムは 4 文字以下なので壊れない)。
            out = truncate_utf8(&out, MAX_NAME_BYTES);
        }
    }
    out
}

/// 文字境界を守って `max` バイト以下に切り詰める。
fn truncate_utf8(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Windows の予約デバイス名か (拡張子つき `CON.txt` 等も予約扱いなので `.` の前で判定)。
fn is_windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" => true,
        _ => {
            let b = upper.as_bytes();
            b.len() == 4
                && (upper.starts_with("COM") || upper.starts_with("LPT"))
                && (b'1'..=b'9').contains(&b[3])
        }
    }
}

/// FNV-1a 64bit。
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// サニタイズ済みファイル名の小文字キーからバケット (`00`〜`ff`) を決める。
/// 同じファイル名は必ず同じバケットに入る。
pub fn bucket_for(sanitized_lower: &str) -> String {
    format!("{:02x}", fnv1a64(sanitized_lower.as_bytes()) & 0xff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_replaces_forbidden_chars() {
        assert_eq!(sanitize_name("AC/DC"), "AC_DC");
        assert_eq!(sanitize_name(r#"a<b>c:d"e\f|g?h*i"#), "a_b_c_d_e_f_g_h_i");
        assert_eq!(sanitize_name("tab\there"), "tab_here");
    }

    #[test]
    fn sanitize_trims_spaces_and_dots() {
        assert_eq!(sanitize_name("  ...Name... "), "Name");
        assert_eq!(sanitize_name("..."), "_");
        assert_eq!(sanitize_name(""), "_");
        assert_eq!(sanitize_name("   "), "_");
    }

    #[test]
    fn sanitize_windows_reserved_names() {
        assert_eq!(sanitize_name("CON"), "CON_");
        assert_eq!(sanitize_name("nul"), "nul_");
        assert_eq!(sanitize_name("COM1"), "COM1_");
        assert_eq!(sanitize_name("lpt9"), "lpt9_");
        assert_eq!(sanitize_name("COM0"), "COM0");
        assert_eq!(sanitize_name("CONSOLE"), "CONSOLE");
        assert_eq!(sanitize_name("Aux.Mix"), "Aux_.Mix");
        assert_eq!(sanitize_name("con.txt.json"), "con_.txt.json");
        assert_eq!(sanitize_name("NUL .x"), "NUL_ .x");
    }

    #[test]
    fn sanitize_truncates_on_char_boundary() {
        let long = "あ".repeat(100); // 300 bytes
        let s = sanitize_name(&long);
        assert!(s.len() <= MAX_NAME_BYTES);
        assert_eq!(s, "あ".repeat(40));
        let ascii = "a".repeat(200);
        assert_eq!(sanitize_name(&ascii).len(), MAX_NAME_BYTES);
    }

    #[test]
    fn sanitize_applies_nfc() {
        // "が" を濁点分離 (NFD) で渡しても NFC の 1 文字になる。
        let nfd = "か\u{3099}";
        assert_eq!(sanitize_name(nfd), "が");
        assert_eq!(group_key("Ｂｅａｔｌｅｓ"), "ｂｅａｔｌｅｓ");
        assert_eq!(group_key("The Beatles"), group_key("the beatles"));
    }

    #[test]
    fn fnv1a_known_values_and_bucket() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(bucket_for("a"), "8c");
        assert_eq!(bucket_for("x").len(), 2);
    }
}
