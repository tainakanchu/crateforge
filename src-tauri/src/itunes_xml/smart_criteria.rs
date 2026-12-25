//! iTunes スマートプレイリスト条件 (`Smart Criteria` / `Smart Info` の `<data>`) のデコーダ。
//!
//! 実データ (iTunes for Windows 12.x の Library.xml) をバイト単位で確認した形式:
//!
//! - グループ: `"SLst"` + `00 01 00 01`、+8 に u32 BE のルール数、+12 に u32 BE の結合
//!   (1 = いずれか / 0 = すべて)。最初のルールは +136 から。
//! - ルール: +0 u32 BE フィールド ID、+4 符号 (0x00 数値・肯定 / 0x01 文字列・肯定 /
//!   0x02 数値・否定 / 0x03 文字列・否定)、+7 演算 (0x01 一致 / 0x02 含む / 0x04 前方 /
//!   0x08 後方 / 0x10 より大 / 0x40 より小 / 0x00 範囲 (日付なら相対指定))、+52 u32 BE で
//!   データ長、+56 からデータ。次のルールは +56+len。
//! - フィールド 0 はサブ条件で、データが入れ子の SLst グループ。
//! - 文字列データは UTF-16BE。数値データ (0x44 バイト) は data+0 に値1 (u64 BE)、data+24 に
//!   値2 (範囲の上限。それ以外は値1と同じ)、data+16 / data+40 は単位 (通常 1、相対日付では秒数)。
//! - 相対日付 (「過去 N 日以内」/ 否定で「過去 N 日以内でない」) は演算 0x00 で、値1 が
//!   [`RELATIVE_DATE_MAGIC`]、data+8 に -N (i64 BE)、data+16 に単位の秒数 (86400 日 / 604800 週 /
//!   2628000 月)。itunessmart / Banshee の資料による (実データでは未確認)。
//! - プレイリスト (0x28) は data+0 の u64 を 16 桁の大文字 16 進にしたものが参照先の
//!   "Playlist Persistent ID"。
//! - Smart Info: byte0 ライブ更新、byte2 上限あり、byte3 上限の種類 (3 = 曲数)、
//!   bytes 4..8 上限の並び、bytes 8..12 上限値、byte13 並びを逆順。
//!
//! 変換できない条件は警告付きで落とす。落とした結果「全曲に一致」になってしまう場合は
//! 変換自体を失敗扱いにする (呼び出し側はそのプレイリストに条件を保存しない)。

use crate::models::{SmartCriteria, SmartGroup, SmartOp, SmartRule};
use crate::smart::{format_relative_date, RelativeUnit, PLAYLIST_FIELD};

/// デコード結果。`result` が Err ならそのプレイリストは変換しない (理由つき)。
#[derive(Debug)]
pub struct DecodeOutcome {
    pub result: Result<SmartCriteria, String>,
    pub warnings: Vec<String>,
}

/// SLst グループの先頭から最初のルールまでのオフセット。
const FIRST_RULE_OFFSET: usize = 136;
/// ルールヘッダ長 (データの直前まで)。
const RULE_HEADER_LEN: usize = 56;
/// 相対日付 (「過去 N 日以内」など) を表す値1 のマジック。
const RELATIVE_DATE_MAGIC: u64 = 0x2dae_2dae_2dae_2dae;
/// 相対日付の単位 (秒数)。iTunes の「月」は 30.4166… 日 (= 365 日 / 12) で、暦の月に読み替える。
const SECONDS_PER_DAY: u64 = 86_400;
const SECONDS_PER_WEEK: u64 = 604_800;
const SECONDS_PER_MONTH: u64 = 2_628_000;
/// Mac (HFS+) 紀元 1904-01-01 から Unix 紀元までの秒数。
const MAC_EPOCH_OFFSET: i64 = 2_082_844_800;
/// このライブラリでは常に真とみなすメディアの種類 (ミュージック / ミュージックビデオ)。
const MUSIC_MEDIA_KINDS: [u64; 2] = [0x01, 0x20];
/// 入れ子の上限 (壊れたデータで無限再帰しないように)。
const MAX_DEPTH: usize = 16;

/// iTunes の Smart Criteria (+ 任意の Smart Info) を crateforge の条件に変換する。
pub fn decode_smart_playlist(criteria: &[u8], info: Option<&[u8]>) -> DecodeOutcome {
    let mut decoder = Decoder::default();
    let result = decoder.decode(criteria, info);
    DecodeOutcome {
        result,
        warnings: decoder.warnings,
    }
}

/// グループを畳み込んだ途中結果。
enum Folded {
    Rule(SmartRule),
    Group(SmartGroup),
    /// 常に真 / 常に偽 (メディアの種類など、このライブラリでは結果が決まっている条件)。
    Const(bool),
    /// 未対応で落とした条件 (親から取り除く)。
    Dropped,
}

#[derive(Default)]
struct Decoder {
    warnings: Vec<String>,
    dropped: usize,
}

fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn u64_at(b: &[u8], off: usize) -> Option<u64> {
    b.get(off..off + 8).map(|s| {
        let mut a = [0u8; 8];
        a.copy_from_slice(s);
        u64::from_be_bytes(a)
    })
}

fn utf16be(data: &[u8]) -> Result<String, String> {
    if !data.len().is_multiple_of(2) {
        return Err("文字列データの長さが不正です".to_string());
    }
    let units: Vec<u16> = data
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16(&units).map_err(|_| "文字列データが UTF-16 として不正です".to_string())
}

/// 文字列フィールド (iTunes ID → crateforge のフィールド名)。
fn string_field(id: u32) -> Option<&'static str> {
    Some(match id {
        0x02 => "name",
        0x03 => "album",
        0x04 => "artist",
        0x08 => "genre",
        0x0e => "comments",
        0x12 => "composer",
        0x27 => "grouping",
        0x47 => "albumArtist",
        _ => return None,
    })
}

/// 数値フィールド。
fn int_field(id: u32) -> Option<&'static str> {
    Some(match id {
        0x05 => "bitrate",
        0x06 => "sampleRate",
        0x07 => "year",
        0x0b => "trackNumber",
        0x16 => "playCount",
        0x19 => "rating",
        0x23 => "bpm",
        0x44 => "skipCount",
        _ => return None,
    })
}

/// 日付フィールド (絶対日付と相対日付「過去 N 日 / 週 / か月以内」)。
fn date_field(id: u32) -> Option<&'static str> {
    Some(match id {
        0x10 => "dateAdded",
        0x17 => "lastPlayed",
        _ => return None,
    })
}

/// 対応していないが名前の分かるフィールド (警告文用)。
fn unsupported_field_label(id: u32) -> String {
    let name = match id {
        0x09 => "種類",
        0x0a => "変更日",
        0x0c => "サイズ",
        0x0d => "時間",
        0x18 => "ディスク番号",
        0x1d => "チェック",
        0x1f => "コンピレーション",
        0x45 => "最後にスキップした日",
        0x9a => "ラブ",
        _ => "",
    };
    if name.is_empty() {
        format!("フィールド 0x{id:02x}")
    } else {
        format!("「{name}」(0x{id:02x})")
    }
}

fn rule(field: &str, op: SmartOp, value: String) -> SmartRule {
    SmartRule {
        field: field.to_string(),
        op,
        value,
    }
}

impl Decoder {
    fn decode(&mut self, criteria: &[u8], info: Option<&[u8]>) -> Result<SmartCriteria, String> {
        let folded = self.parse_group(criteria, 0)?;
        let mut out = match folded {
            Folded::Rule(r) => SmartCriteria {
                match_all: true,
                rules: vec![r],
                groups: Vec::new(),
                limit: None,
                sort_by: None,
                sort_desc: false,
                then_by: Vec::new(),
            },
            Folded::Group(g) => SmartCriteria {
                match_all: g.match_all,
                rules: g.rules,
                groups: g.groups,
                limit: None,
                sort_by: None,
                sort_desc: false,
                then_by: Vec::new(),
            },
            Folded::Const(true) if self.dropped == 0 => {
                // 元から実質無条件 (例: 「メディアの種類がミュージック」だけ)。全曲に一致させてよい。
                self.warnings
                    .push("条件が常に成り立つため全曲に一致します".to_string());
                SmartCriteria {
                    match_all: true,
                    rules: Vec::new(),
                    groups: Vec::new(),
                    limit: None,
                    sort_by: None,
                    sort_desc: false,
                    then_by: Vec::new(),
                }
            }
            Folded::Const(true) | Folded::Dropped => {
                return Err(
                    "変換できる条件が残らないため変換しません (全曲に一致してしまうため)"
                        .to_string(),
                )
            }
            Folded::Const(false) => {
                return Err("条件が常に成り立たない (一致する曲がない) ため変換しません".to_string())
            }
        };
        if let Some(info) = info {
            self.apply_info(info, &mut out);
        }
        Ok(out)
    }

    fn unsupported(&mut self, msg: String) -> Result<Folded, String> {
        self.dropped += 1;
        self.warnings.push(msg);
        Ok(Folded::Dropped)
    }

    fn parse_group(&mut self, b: &[u8], depth: usize) -> Result<Folded, String> {
        if depth > MAX_DEPTH {
            return Err("条件の入れ子が深すぎます".to_string());
        }
        if b.len() < 16 || &b[0..4] != b"SLst" {
            return Err("条件データの形式が不正です (SLst ヘッダがありません)".to_string());
        }
        if b[4..8] != [0x00, 0x01, 0x00, 0x01] {
            return Err(format!(
                "未知の条件データのバージョンです ({:02x}{:02x}{:02x}{:02x})",
                b[4], b[5], b[6], b[7]
            ));
        }
        let count = u32_at(b, 8).unwrap_or(0) as usize;
        let match_all = match u32_at(b, 12) {
            Some(0) => true,
            Some(1) => false,
            other => return Err(format!("未知の結合方法です ({other:?})")),
        };

        let mut children = Vec::with_capacity(count);
        let mut off = FIRST_RULE_OFFSET;
        for _ in 0..count {
            let header = b
                .get(off..off + RULE_HEADER_LEN)
                .ok_or_else(|| "条件データが途中で切れています".to_string())?;
            let field = u32_at(header, 0).unwrap_or(0);
            let sign = header[4];
            let logic = header[7];
            let len = u32_at(header, 52).unwrap_or(0) as usize;
            let data = b
                .get(off + RULE_HEADER_LEN..off + RULE_HEADER_LEN + len)
                .ok_or_else(|| "条件データが途中で切れています".to_string())?;
            children.push(self.parse_rule(field, sign, logic, data, depth)?);
            off += RULE_HEADER_LEN + len;
        }
        Ok(fold(match_all, children))
    }

    fn parse_rule(
        &mut self,
        field: u32,
        sign: u8,
        logic: u8,
        data: &[u8],
        depth: usize,
    ) -> Result<Folded, String> {
        let negated = sign & 0x02 != 0;
        let is_string = sign & 0x01 != 0;

        if field == 0 {
            if negated {
                return self
                    .unsupported("否定されたサブ条件は未対応のため除外しました".to_string());
            }
            return self.parse_group(data, depth + 1);
        }

        if let Some(name) = string_field(field) {
            if !is_string {
                return self.unsupported(format!("{name} の条件形式が不正なため除外しました"));
            }
            let value = utf16be(data)?;
            let op = match (logic, negated) {
                (0x01, false) => SmartOp::Is,
                (0x01, true) => SmartOp::IsNot,
                (0x02, false) => SmartOp::Contains,
                (0x02, true) => SmartOp::NotContains,
                (0x04, false) => SmartOp::StartsWith,
                (0x08, false) => SmartOp::EndsWith,
                _ => {
                    return self.unsupported(format!(
                        "{name} の演算 (0x{logic:02x}{}) は未対応のため除外しました",
                        if negated { ", 否定" } else { "" }
                    ))
                }
            };
            return Ok(Folded::Rule(rule(name, op, value)));
        }

        if field == 0x28 {
            // プレイリストに含まれる / 含まれない。
            let Some(pid) = u64_at(data, 0).filter(|_| logic == 0x01) else {
                return self
                    .unsupported("プレイリスト条件の形式が不正なため除外しました".to_string());
            };
            let op = if negated { SmartOp::IsNot } else { SmartOp::Is };
            return Ok(Folded::Rule(rule(
                PLAYLIST_FIELD,
                op,
                format!("{pid:016X}"),
            )));
        }

        if field == 0x3c {
            // メディアの種類。このライブラリは全曲ミュージック扱いなので結果は定数になる。
            let (Some(v1), Some(v2)) = (u64_at(data, 0), u64_at(data, 24)) else {
                return self
                    .unsupported("メディアの種類の条件形式が不正なため除外しました".to_string());
            };
            let (lo, hi) = match logic {
                0x01 => (v1, v1),
                0x00 => (v1.min(v2), v1.max(v2)),
                _ => {
                    return self.unsupported(format!(
                        "メディアの種類の演算 (0x{logic:02x}) は未対応のため除外しました"
                    ))
                }
            };
            let music = MUSIC_MEDIA_KINDS.iter().any(|k| lo <= *k && *k <= hi);
            return Ok(Folded::Const(music != negated));
        }

        if let Some(name) = int_field(field) {
            return self.int_rule(name, logic, negated, is_string, data);
        }

        if let Some(name) = date_field(field) {
            return self.date_rule(name, logic, negated, is_string, data);
        }

        self.unsupported(format!(
            "{} の条件は未対応のため除外しました",
            unsupported_field_label(field)
        ))
    }

    fn int_rule(
        &mut self,
        name: &str,
        logic: u8,
        negated: bool,
        is_string: bool,
        data: &[u8],
    ) -> Result<Folded, String> {
        let values = (!is_string)
            .then(|| {
                Some((
                    u64_at(data, 0)?,
                    u64_at(data, 16)?,
                    u64_at(data, 24)?,
                    u64_at(data, 40)?,
                ))
            })
            .flatten();
        let Some((v1, unit1, v2, unit2)) = values else {
            return self.unsupported(format!("{name} の条件形式が不正なため除外しました"));
        };
        // 単位は通常 1。0 は 1 とみなす。
        let scaled = |v: u64, unit: u64| (v as i64).saturating_mul(unit.max(1) as i64);
        // rating は iTunes では 0-100、crateforge の条件では星 (0-5) なので 20 で割る。
        // iTunes の値はちょうどその値なので小数点付き (60 → "3.0") にする (整数は n〜n.5 星の区間)。
        let fmt = |v: i64| {
            if name == "rating" {
                crate::rating::rating_to_star_literal(v as f64)
            } else {
                v.to_string()
            }
        };
        let a = fmt(scaled(v1, unit1));
        let b = fmt(scaled(v2, unit2));
        match compare_rule(name, logic, negated, a, b) {
            Some(folded) => Ok(folded),
            None => self.unsupported(format!(
                "{name} の演算 (0x{logic:02x}{}) は未対応のため除外しました",
                if negated { ", 否定" } else { "" }
            )),
        }
    }

    fn date_rule(
        &mut self,
        name: &str,
        logic: u8,
        negated: bool,
        is_string: bool,
        data: &[u8],
    ) -> Result<Folded, String> {
        let values = (!is_string)
            .then(|| Some((u64_at(data, 0)?, u64_at(data, 24)?)))
            .flatten();
        let Some((v1, v2)) = values else {
            return self.unsupported(format!("{name} の条件形式が不正なため除外しました"));
        };
        if v1 == RELATIVE_DATE_MAGIC {
            return self.relative_date_rule(name, logic, negated, data);
        }
        // 絶対日付は Mac 紀元の秒 (iTunes のローカル時刻)。DB は UTC の ISO8601 文字列なので
        // タイムゾーン分のずれは許容し、同じ書式の文字列比較で判定する。
        let to_iso = |mac: u64| {
            chrono::DateTime::from_timestamp(mac as i64 - MAC_EPOCH_OFFSET, 0)
                .map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        };
        let (Some(a), Some(b)) = (to_iso(v1), to_iso(v2)) else {
            return self.unsupported(format!("{name} の日付が不正なため除外しました"));
        };
        if logic == 0x01 {
            return self.unsupported(format!("{name} の「日付が一致」は未対応のため除外しました"));
        }
        match compare_rule(name, logic, negated, a, b) {
            Some(folded) => Ok(folded),
            None => self.unsupported(format!(
                "{name} の演算 (0x{logic:02x}) は未対応のため除外しました"
            )),
        }
    }

    /// 相対日付 → `inLast` / `notInLast` (値は `"30d"` など)。
    fn relative_date_rule(
        &mut self,
        name: &str,
        logic: u8,
        negated: bool,
        data: &[u8],
    ) -> Result<Folded, String> {
        let (Some(count), Some(unit)) = (u64_at(data, 8), u64_at(data, 16)) else {
            return self.unsupported(format!("{name} の相対日付の形式が不正なため除外しました"));
        };
        if logic != 0x00 {
            return self.unsupported(format!(
                "{name} の相対日付の演算 (0x{logic:02x}) は未対応のため除外しました"
            ));
        }
        // 件数は負数 (-N) で入っている。念のため符号は問わない。
        let n = (count as i64).unsigned_abs();
        let converted = match unit {
            SECONDS_PER_DAY => Some((n, RelativeUnit::Day)),
            SECONDS_PER_WEEK => Some((n, RelativeUnit::Week)),
            SECONDS_PER_MONTH => Some((n, RelativeUnit::Month)),
            // ほかの秒数でも日の倍数なら日数で表す。
            u if u > 0 && u % SECONDS_PER_DAY == 0 => n
                .checked_mul(u / SECONDS_PER_DAY)
                .map(|d| (d, RelativeUnit::Day)),
            _ => None,
        };
        let Some((n, unit)) = converted.and_then(|(n, unit)| {
            u32::try_from(n)
                .ok()
                .filter(|n| *n > 0 && *n <= unit.max_count())
                .map(|n| (n, unit))
        }) else {
            return self.unsupported(format!(
                "{name} の相対日付 (件数 {}・単位 {unit} 秒) は未対応のため除外しました",
                count as i64
            ));
        };
        let op = if negated {
            SmartOp::NotInLast
        } else {
            SmartOp::InLast
        };
        Ok(Folded::Rule(rule(name, op, format_relative_date(n, unit))))
    }

    /// Smart Info の上限 (曲数) と、その上限を選ぶ並びを反映する。
    fn apply_info(&mut self, info: &[u8], out: &mut SmartCriteria) {
        if info.len() < 14 || info[2] == 0 {
            return; // 上限なし。
        }
        if info[3] != 3 {
            self.warnings
                .push("曲数以外の上限 (時間・容量) は未対応のため上限を外しました".to_string());
            return;
        }
        let limit = u32_at(info, 8).unwrap_or(0) as usize;
        let sort = u32_at(info, 4).unwrap_or(0);
        let reverse = info[13] != 0;
        // 実データで確認済み: 0x15 = 最近追加した順、0x19 = よく再生した順。
        // 0x1a / 0x1c は itunessmart の資料による (最近再生した順 / 評価の高い順)。
        let (field, desc) = match sort {
            0x15 => ("dateAdded", true),
            0x19 => ("playCount", true),
            0x1a => ("lastPlayed", true),
            0x1c => ("rating", true),
            _ => {
                self.warnings.push(format!(
                    "上限の選び方 (0x{sort:02x}、ランダムなど) は未対応のため上限を外しました"
                ));
                return;
            }
        };
        out.limit = Some(limit);
        out.sort_by = Some(field.to_string());
        out.sort_desc = desc != reverse;
    }
}

/// 比較演算 (一致・より大・より小・範囲) を条件に組み立てる。未対応の組み合わせは None。
fn compare_rule(name: &str, logic: u8, negated: bool, a: String, b: String) -> Option<Folded> {
    let single = |op| Some(Folded::Rule(rule(name, op, a.clone())));
    match (logic, negated) {
        (0x01, false) => single(SmartOp::Is),
        (0x01, true) => single(SmartOp::IsNot),
        (0x10, false) => single(SmartOp::Gt),
        (0x10, true) => single(SmartOp::Lte),
        (0x40, false) => single(SmartOp::Lt),
        (0x40, true) => single(SmartOp::Gte),
        // 範囲: a 以上 b 以下 (否定なら a 未満または b 超)。
        (0x00, false) => Some(Folded::Group(SmartGroup {
            match_all: true,
            rules: vec![rule(name, SmartOp::Gte, a), rule(name, SmartOp::Lte, b)],
            groups: Vec::new(),
        })),
        (0x00, true) => Some(Folded::Group(SmartGroup {
            match_all: false,
            rules: vec![rule(name, SmartOp::Lt, a), rule(name, SmartOp::Gt, b)],
            groups: Vec::new(),
        })),
        _ => None,
    }
}

/// 子を結合方法で畳み込む。定数は短絡・除去し、子が 1 つなら引き上げ、同じ結合方法の
/// 子グループは親に平坦化する。
fn fold(match_all: bool, children: Vec<Folded>) -> Folded {
    let mut nodes = Vec::new();
    let mut had_dropped = false;
    for child in children {
        match child {
            // ALL に偽 / ANY に真があれば全体が決まる。もう一方の定数は影響しないので除く。
            Folded::Const(v) if v != match_all => return Folded::Const(v),
            Folded::Const(_) => {}
            Folded::Dropped => had_dropped = true,
            node => nodes.push(node),
        }
    }
    if nodes.is_empty() {
        return if had_dropped {
            Folded::Dropped
        } else {
            Folded::Const(match_all)
        };
    }
    if nodes.len() == 1 {
        return nodes.pop().expect("one node");
    }
    let mut group = SmartGroup {
        match_all,
        rules: Vec::new(),
        groups: Vec::new(),
    };
    for node in nodes {
        match node {
            Folded::Rule(r) => group.rules.push(r),
            Folded::Group(child) if child.match_all == match_all => {
                group.rules.extend(child.rules);
                group.groups.extend(child.groups);
            }
            Folded::Group(child) => group.groups.push(child),
            Folded::Const(_) | Folded::Dropped => {}
        }
    }
    Folded::Group(group)
}

/// XML の `<data>` (改行・タブ入りの base64) をバイト列に戻す。
pub fn decode_plist_data(text: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let compact: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .ok()
}

#[cfg(test)]
pub(crate) mod fixtures {
    //! 実ライブラリ (iTunes for Windows 12.x) から抜き出した Smart Criteria / Smart Info。
    //! 参照先 PID: C8EA7D9C323131DF = Favorite SONGS (現行)、3C0E5A28D090134F = Favorite SONGS
    //! (2022 年の旧ライブラリ)、B873A90DB6BAA17B = 台湾音楽 (旧ライブラリ)。
    /// 「Favorite J-POP」 (D6DDCCBCC745E045) の Smart Criteria。
    pub(crate) const JPOP_CRITERIA: &str = concat!(
        "U0xzdAABAAEAAAACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAABAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGAU0xzdAAB",
        "AAEAAAACAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "ADwAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABEAAAAAAAAAAEAAAAA",
        "AAAAAAAAAAAAAAABAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA8AAAAAQAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAARAAAAAAAAAAgAAAAAAAAAAAAAAAA",
        "AAAAAQAAAAAAAAAgAAAAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEBAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAkxTTHN0AAEAAQAAAAIAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEBAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAARBTTHN0AAEAAQAAAAIAAAABAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACAEAAAIAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAoASgAtAFAATwBQAAAACAEAAAIAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA4ASgAtAEkAbgBkAGkAZQAAACgAAAABAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABEyOp9nDIxMd8AAAAAAAAAAAAAAAAAAAAByOp9nDIxMd8AAAAA",
        "AAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    pub(crate) const JPOP_INFO: &str = concat!(
        "AQEAAwAAAAIAAAAZAAAAAAAAAAcAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
    );
    /// 「Favorite SONGS」 (C8EA7D9C323131DF) の Smart Criteria。
    pub(crate) const SONGS_CRITERIA: &str = concat!(
        "U0xzdAABAAEAAAACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAABAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGAU0xzdAAB",
        "AAEAAAACAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "ADwAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABEAAAAAAAAAAEAAAAA",
        "AAAAAAAAAAAAAAABAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA8AAAAAQAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAARAAAAAAAAAAgAAAAAAAAAAAAAAAA",
        "AAAAAQAAAAAAAAAgAAAAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEBAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAVBTTHN0AAEAAQAAAAIAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGQAAABAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEQAAAAAAAAAMQAAAAAAAAAAAAAAAAAAAAEAAAAAAAAAMQAA",
        "AAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAgDAAACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAUAFMAbwB1AG4AZAB0AHIAYQBjAGs=",
    );
    pub(crate) const SONGS_INFO: &str = concat!(
        "AQEAAwAAAAIAAAAZAAAAAAAAAAcAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
    );
    /// 「Favorite アイドル」 (DD832CD875A4F4D8) の Smart Criteria。
    pub(crate) const IDOL_CRITERIA: &str = concat!(
        "U0xzdAABAAEAAAACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAABAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGAU0xzdAAB",
        "AAEAAAACAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "ADwAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABEAAAAAAAAAAEAAAAA",
        "AAAAAAAAAAAAAAABAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA8AAAAAQAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAARAAAAAAAAAAgAAAAAAAAAAAAAAAA",
        "AAAAAQAAAAAAAAAgAAAAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEBAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAchTTHN0AAEAAQAAAAQAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAJwEAAAIAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAgASQBkAG8AbAAAABkAAAAQAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABEAAAAAAAAADEAAAAAAAAAAAAAAAAAAAABAAAAAAAAADEAAAAA",
        "AAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAIAwAAAgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAACgBBAG4AaQBtAGUAAAAIAwAAAgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAACgBSAGUAbQBpAHg=",
    );
    pub(crate) const IDOL_INFO: &str = concat!(
        "AQEAAwAAAAIAAAAZAAAAAAAAAAcAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
    );
    /// 「Favorite 台湾音楽」 (C7D0A19E9FD296B2) の Smart Criteria。
    pub(crate) const TAIWAN_CRITERIA: &str = concat!(
        "U0xzdAABAAEAAAACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAABAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGAU0xzdAAB",
        "AAEAAAACAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "ADwAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABEAAAAAAAAAAEAAAAA",
        "AAAAAAAAAAAAAAABAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA8AAAAAQAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAARAAAAAAAAAAgAAAAAAAAAAAAAAAA",
        "AAAAAQAAAAAAAAAgAAAAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEBAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAYBTTHN0AAEAAQAAAAIAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAKAAAAAEAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEQ8Dloo0JATTwAAAAAAAAAAAAAAAAAAAAE8Dloo0JATTwAA",
        "AAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACgAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAABEuHOpDba6oXsAAAAAAAAAAAAAAAAAAAABuHOpDba6oXsAAAAAAAAAAAAA",
        "AAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    pub(crate) const TAIWAN_INFO: &str = concat!(
        "AQEAAwAAAAIAAAAZAAAAAAAAAAcAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
    );
    /// 「トップ 150」 (217E6755D42F9EC9) の Smart Criteria。
    pub(crate) const TOP150_CRITERIA: &str = concat!(
        "U0xzdAABAAEAAAADAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAADwCAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABEAAAAAAAA",
        "AAQAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAW",
        "AAAAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAARAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACAMAAAIAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABQAUwBvAHUAbgBkAHQAcgBhAGMAaw==",
    );
    pub(crate) const TOP150_INFO: &str = concat!(
        "AQEBAwAAABkAAACWAQAAAAAAAAcAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
    );
    pub(crate) fn bytes(b64: &str) -> Vec<u8> {
        super::decode_plist_data(b64).expect("valid base64 fixture")
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    fn decode_fixture(criteria: &str, info: &str) -> (SmartCriteria, Vec<String>) {
        let out = decode_smart_playlist(&bytes(criteria), Some(&bytes(info)));
        (out.result.expect("decodes"), out.warnings)
    }

    fn r(field: &str, op: SmartOp, value: &str) -> SmartRule {
        rule(field, op, value.to_string())
    }

    /// Favorite J-POP: ALL[ ANY[genre contains J-POP, genre contains J-Indie],
    /// playlist is Favorite SONGS ]。メディアの種類のグループは消える。
    // covers: smartPlaylist.itunesConditionsConverted
    #[test]
    fn favorite_jpop() {
        let (c, warnings) = decode_fixture(JPOP_CRITERIA, JPOP_INFO);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(c.match_all);
        assert_eq!(
            c.rules,
            vec![r("playlist", SmartOp::Is, "C8EA7D9C323131DF")]
        );
        assert_eq!(
            c.groups,
            vec![SmartGroup {
                match_all: false,
                rules: vec![
                    r("genre", SmartOp::Contains, "J-POP"),
                    r("genre", SmartOp::Contains, "J-Indie"),
                ],
                groups: vec![],
            }]
        );
        assert_eq!(c.limit, None);
        assert_eq!(c.sort_by, None);
    }

    /// Favorite SONGS: ALL[rating > 49 (= 2.45 星), genre notContains Soundtrack]。
    #[test]
    fn favorite_songs() {
        let (c, warnings) = decode_fixture(SONGS_CRITERIA, SONGS_INFO);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(c.match_all);
        assert_eq!(
            c.rules,
            vec![
                r("rating", SmartOp::Gt, "2.45"),
                r("genre", SmartOp::NotContains, "Soundtrack"),
            ]
        );
        assert!(c.groups.is_empty());
    }

    /// Favorite アイドル: grouping contains Idol + rating + genre の除外 2 つ。
    #[test]
    fn favorite_idol() {
        let (c, warnings) = decode_fixture(IDOL_CRITERIA, IDOL_INFO);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(c.match_all);
        assert_eq!(
            c.rules,
            vec![
                r("grouping", SmartOp::Contains, "Idol"),
                r("rating", SmartOp::Gt, "2.45"),
                r("genre", SmartOp::NotContains, "Anime"),
                r("genre", SmartOp::NotContains, "Remix"),
            ]
        );
        assert!(c.groups.is_empty());
    }

    /// Favorite 台湾音楽: 旧ライブラリの PID を指すプレイリスト参照が 2 つ。
    #[test]
    fn favorite_taiwan() {
        let (c, warnings) = decode_fixture(TAIWAN_CRITERIA, TAIWAN_INFO);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(c.match_all);
        assert_eq!(
            c.rules,
            vec![
                r("playlist", SmartOp::Is, "3C0E5A28D090134F"),
                r("playlist", SmartOp::Is, "B873A90DB6BAA17B"),
            ]
        );
        assert!(c.groups.is_empty());
    }

    /// トップ 150: 「メディアの種類が Podcast でない」は常に真で消え、上限 150 曲 (よく再生した順)。
    // covers: smartPlaylist.itunesConditionsConverted
    #[test]
    fn top150_limit_and_sort() {
        let (c, warnings) = decode_fixture(TOP150_CRITERIA, TOP150_INFO);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(c.match_all);
        assert_eq!(
            c.rules,
            vec![
                r("playCount", SmartOp::Gt, "0"),
                r("genre", SmartOp::NotContains, "Soundtrack"),
            ]
        );
        assert_eq!(c.limit, Some(150));
        assert_eq!(c.sort_by.as_deref(), Some("playCount"));
        assert!(c.sort_desc);
    }

    // ---- 合成データ ----

    /// SLst グループを組み立てる。
    fn slst(any: bool, rules: &[Vec<u8>]) -> Vec<u8> {
        let mut b = b"SLst".to_vec();
        b.extend_from_slice(&[0, 1, 0, 1]);
        b.extend_from_slice(&(rules.len() as u32).to_be_bytes());
        b.extend_from_slice(&(any as u32).to_be_bytes());
        b.resize(FIRST_RULE_OFFSET, 0);
        for r in rules {
            b.extend_from_slice(r);
        }
        b
    }

    fn raw_rule(field: u32, sign: u8, logic: u8, data: &[u8]) -> Vec<u8> {
        let mut h = vec![0u8; RULE_HEADER_LEN];
        h[0..4].copy_from_slice(&field.to_be_bytes());
        h[4] = sign;
        h[7] = logic;
        h[52..56].copy_from_slice(&(data.len() as u32).to_be_bytes());
        h.extend_from_slice(data);
        h
    }

    fn int_data(v1: u64, v2: u64) -> Vec<u8> {
        let mut d = vec![0u8; 0x44];
        d[0..8].copy_from_slice(&v1.to_be_bytes());
        d[16..24].copy_from_slice(&1u64.to_be_bytes());
        d[24..32].copy_from_slice(&v2.to_be_bytes());
        d[40..48].copy_from_slice(&1u64.to_be_bytes());
        d
    }

    fn str_data(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_be_bytes()).collect()
    }

    fn media_music_group() -> Vec<u8> {
        slst(
            true,
            &[
                raw_rule(0x3c, 0, 0x01, &int_data(1, 1)),
                raw_rule(0x3c, 0, 0x01, &int_data(0x20, 0x20)),
            ],
        )
    }

    /// 数値の範囲は ALL[gte, lte]、否定は ANY[lt, gt] になる。
    #[test]
    fn int_range_becomes_group() {
        let blob = slst(
            true,
            &[
                raw_rule(0x23, 0, 0x00, &int_data(120, 130)),
                raw_rule(0x07, 2, 0x00, &int_data(1990, 1999)),
            ],
        );
        let c = decode_smart_playlist(&blob, None).result.unwrap();
        assert!(!c.match_all);
        // 否定の範囲 (ANY) は親の ANY に平坦化される。
        assert_eq!(
            c.rules,
            vec![
                r("year", SmartOp::Lt, "1990"),
                r("year", SmartOp::Gt, "1999")
            ]
        );
        assert_eq!(
            c.groups,
            vec![SmartGroup {
                match_all: true,
                rules: vec![r("bpm", SmartOp::Gte, "120"), r("bpm", SmartOp::Lte, "130")],
                groups: vec![],
            }]
        );
    }

    /// #199: iTunes の rating (0-100) は小数点付きの星 (60 → "3.0") になり、iTunes と同じ
    /// 「ちょうどその値」の境界で一致する (整数 "3" だと 3〜3.5 星の区間になってしまう)。
    // covers: rating.rulesAndItunesUseExactValue
    #[test]
    fn rating_values_become_exact_star_literals() {
        use crate::rating::{rating_matches_stars, StarCmp};
        let decode = |logic: u8, v1: u64, v2: u64| {
            let blob = slst(false, &[raw_rule(0x19, 0, logic, &int_data(v1, v2))]);
            decode_smart_playlist(&blob, None).result.unwrap()
        };
        let eval = |c: &SmartCriteria, rating: i64| {
            assert!(c.match_all && c.groups.is_empty());
            c.rules.iter().all(|r| {
                let cmp = match r.op {
                    SmartOp::Is => StarCmp::Eq,
                    SmartOp::Gt => StarCmp::Gt,
                    SmartOp::Gte => StarCmp::Gte,
                    SmartOp::Lt => StarCmp::Lt,
                    SmartOp::Lte => StarCmp::Lte,
                    op => panic!("unexpected {op:?}"),
                };
                rating_matches_stars(rating, cmp, &r.value).unwrap()
            })
        };
        let gt = decode(0x10, 60, 60);
        assert_eq!(gt.rules, vec![r("rating", SmartOp::Gt, "3.0")]);
        let is = decode(0x01, 60, 60);
        assert_eq!(is.rules, vec![r("rating", SmartOp::Is, "3.0")]);
        let range = decode(0x00, 60, 100);
        assert_eq!(
            range.rules,
            vec![
                r("rating", SmartOp::Gte, "3.0"),
                r("rating", SmartOp::Lte, "5.0")
            ]
        );
        for rating in 0..=100 {
            assert_eq!(eval(&gt, rating), rating > 60, "> 60 vs {rating}");
            assert_eq!(eval(&is, rating), rating == 60, "is 60 vs {rating}");
            assert_eq!(
                eval(&range, rating),
                (60..=100).contains(&rating),
                "60..100 vs {rating}"
            );
        }
    }

    /// 未対応の条件は警告付きで落とす。残りがあれば変換する。
    // covers: smartPlaylist.itunesConditionsConverted
    #[test]
    fn unsupported_rule_is_dropped_with_warning() {
        let blob = slst(
            true,
            &[
                raw_rule(0, 0, 0x01, &media_music_group()),
                raw_rule(0x9a, 0, 0x01, &int_data(2, 2)),
                raw_rule(0x02, 1, 0x04, &str_data("Intro")),
                raw_rule(0x04, 1, 0x08, &str_data("Punk")),
            ],
        );
        // ANY の中にメディアの種類 (常に真) があるので、全体が常に真 → 変換しない。
        let out = decode_smart_playlist(&blob, None);
        assert!(out.result.is_err());

        let blob = slst(
            true,
            &[
                raw_rule(0x9a, 0, 0x01, &int_data(2, 2)),
                raw_rule(0x02, 1, 0x04, &str_data("Intro")),
                raw_rule(0x04, 1, 0x08, &str_data("Punk")),
            ],
        );
        let out = decode_smart_playlist(&blob, None);
        let c = out.result.unwrap();
        assert!(!c.match_all);
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
        assert!(out.warnings[0].contains("ラブ"));
        assert_eq!(
            c.rules,
            vec![
                r("name", SmartOp::StartsWith, "Intro"),
                r("artist", SmartOp::EndsWith, "Punk"),
            ]
        );
    }

    /// 落とした結果ルールが残らないなら失敗 (全曲に一致させない)。
    // covers: relativeDate.itunesUnsupportedRelativeDateDropped
    #[test]
    fn fails_when_nothing_effective_remains() {
        // ALL[ ANY[メディアの種類 = ミュージック], ALL[チェック (未対応)] ]。
        let blob = slst(
            false,
            &[
                raw_rule(0, 0, 0x01, &media_music_group()),
                raw_rule(
                    0,
                    0,
                    0x01,
                    &slst(false, &[raw_rule(0x1d, 0, 0x01, &int_data(1, 1))]),
                ),
            ],
        );
        let out = decode_smart_playlist(&blob, None);
        assert!(out.result.is_err(), "{:?}", out.result);
        assert!(!out.warnings.is_empty());

        // 単位の分からない相対日付だけの条件も同様。
        let blob = slst(false, &[raw_rule(0x10, 0, 0x00, &rel_data(-7, 3_600))]);
        let out = decode_smart_playlist(&blob, None);
        assert!(out.result.is_err(), "{:?}", out.result);
        assert!(out.warnings[0].contains("相対日付"), "{:?}", out.warnings);
    }

    /// 相対日付のデータ: 値1・値2 がマジック、data+8 / data+32 に -N、data+16 / data+40 に単位の秒数。
    fn rel_data(count: i64, unit: u64) -> Vec<u8> {
        let mut d = int_data(RELATIVE_DATE_MAGIC, RELATIVE_DATE_MAGIC);
        d[8..16].copy_from_slice(&count.to_be_bytes());
        d[16..24].copy_from_slice(&unit.to_be_bytes());
        d[32..40].copy_from_slice(&count.to_be_bytes());
        d[40..48].copy_from_slice(&unit.to_be_bytes());
        d
    }

    /// 相対日付「過去 N 日 / 週 / か月以内」は inLast、否定は notInLast に変換する。
    // covers: relativeDate.itunesRelativeDateConverted
    #[test]
    fn relative_date_becomes_in_last() {
        let blob = slst(
            false,
            &[
                raw_rule(0x10, 0, 0x00, &rel_data(-30, 86_400)),
                raw_rule(0x17, 2, 0x00, &rel_data(-2, 604_800)),
                raw_rule(0x10, 0, 0x00, &rel_data(-3, 2_628_000)),
                // 日の倍数の秒数は日数に直す (2 日 × 3)。
                raw_rule(0x17, 0, 0x00, &rel_data(-3, 172_800)),
            ],
        );
        let out = decode_smart_playlist(&blob, None);
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        let c = out.result.unwrap();
        assert!(c.match_all);
        assert_eq!(
            c.rules,
            vec![
                r("dateAdded", SmartOp::InLast, "30d"),
                r("lastPlayed", SmartOp::NotInLast, "2w"),
                r("dateAdded", SmartOp::InLast, "3m"),
                r("lastPlayed", SmartOp::InLast, "6d"),
            ]
        );
    }

    /// 単位が不明・件数 0・上限超えの相対日付は警告付きで落とし、残りの条件は変換する。
    // covers: relativeDate.itunesUnsupportedRelativeDateDropped
    #[test]
    fn unsupported_relative_date_is_dropped() {
        let blob = slst(
            false,
            &[
                raw_rule(0x10, 0, 0x00, &rel_data(-12, 3_600)),
                raw_rule(0x10, 0, 0x00, &rel_data(0, 86_400)),
                // 上限 (1200 か月) を超える期間。
                raw_rule(0x10, 0, 0x00, &rel_data(-1201, 2_628_000)),
                raw_rule(0x02, 1, 0x02, &str_data("Live")),
            ],
        );
        let out = decode_smart_playlist(&blob, None);
        assert_eq!(out.warnings.len(), 3, "{:?}", out.warnings);
        assert_eq!(
            out.result.unwrap().rules,
            vec![r("name", SmartOp::Contains, "Live")]
        );
    }

    /// 絶対日付は ISO8601 文字列に変換して比較する。
    #[test]
    fn absolute_date() {
        // 3566159999 (Mac 紀元) = 2017-01-01T23:59:59 (実データの「追加日が 2017/01/01 より後」)。
        let blob = slst(
            false,
            &[raw_rule(
                0x10,
                0,
                0x10,
                &int_data(3_566_159_999, 3_566_159_999),
            )],
        );
        let c = decode_smart_playlist(&blob, None).result.unwrap();
        assert_eq!(
            c.rules,
            vec![r("dateAdded", SmartOp::Gt, "2017-01-01T23:59:59Z")]
        );
    }

    /// 曲数以外の上限やランダム選択は警告付きで外す。
    #[test]
    fn unsupported_limits_are_dropped() {
        let blob = slst(false, &[raw_rule(0x08, 1, 0x02, &str_data("House"))]);
        let mut info = vec![0u8; 112];
        info[0] = 1;
        info[2] = 1;
        info[3] = 1; // 分
        info[8..12].copy_from_slice(&65u32.to_be_bytes());
        let out = decode_smart_playlist(&blob, Some(&info));
        assert_eq!(out.result.unwrap().limit, None);
        assert_eq!(out.warnings.len(), 1);

        info[3] = 3;
        info[4..8].copy_from_slice(&2u32.to_be_bytes()); // ランダム
        let out = decode_smart_playlist(&blob, Some(&info));
        assert_eq!(out.result.unwrap().limit, None);
        assert_eq!(out.warnings.len(), 1);

        info[4..8].copy_from_slice(&0x15u32.to_be_bytes());
        info[13] = 1; // 逆順 = 古く追加した順
        let out = decode_smart_playlist(&blob, Some(&info));
        let c = out.result.unwrap();
        assert_eq!(c.limit, Some(65));
        assert_eq!(c.sort_by.as_deref(), Some("dateAdded"));
        assert!(!c.sort_desc);
    }

    /// 壊れたデータはエラー (パニックしない)。
    #[test]
    fn malformed_data_is_an_error() {
        assert!(decode_smart_playlist(b"nope", None).result.is_err());
        let mut blob = slst(false, &[raw_rule(0x08, 1, 0x02, &str_data("House"))]);
        blob.truncate(blob.len() - 3);
        assert!(decode_smart_playlist(&blob, None).result.is_err());
    }
}
