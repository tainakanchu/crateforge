//! パスの一括付け替え (#88、docs/headless/design.md §7)。
//!
//! ライブラリに登録された曲のファイルパスの先頭 (`from`) を別の先頭 (`to`) に書き換える。
//! Windows のデスクトップで作ったライブラリ (`D:\Music\...`) をヘッドレスの Linux サーバー
//! (`/srv/music/...`) へ持っていったときや、音楽用ドライブの文字・マウント先が変わったときに使う。
//! ファイルには触れない (参照だけを書き換える)。
//!
//! 照合の規則:
//! - 曲の場所が `from` と等しいか、`from` + 区切り文字で始まるときだけ一致する (フォルダ名の途中では
//!   一致しない)。入力の末尾の区切りは無視する。
//! - Windows 形式 (`X:` で始まる・`\\` か `//` で始まる UNC) は大文字小文字を区別せず、`\` と `/` の
//!   どちらも区切りとして扱う。POSIX 形式 (`/` で始まる) は完全一致。
//! - `from` と `to` の形式が違う (Windows → POSIX など) ときは、残りの部分の区切りを `to` の形式にする。
//! - 付け替え先のパスを別の曲が既に使っているときは、その曲は付け替えない (衝突)。
//!
//! 書き換えは [`crate::library::activity::Journal::relocate_paths`] から行い、操作履歴に 1 件として残す。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;

use serde::Serialize;

use crate::db::Database;

/// プレビューに出す付け替え例・衝突例の上限。
pub const SAMPLE_LIMIT: usize = 20;
/// 付け替え元の候補の上限。
pub const SUGGESTION_LIMIT: usize = 8;
/// 付け替え元の候補にするフォルダの深さの上限 (ドライブ・ルートの下の階層の数)。
const SUGGESTION_DEPTH: usize = 3;

/// パスの形式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PathStyle {
    Windows,
    Posix,
}

impl PathStyle {
    fn is_sep(self, c: char) -> bool {
        match self {
            PathStyle::Windows => c == '\\' || c == '/',
            PathStyle::Posix => c == '/',
        }
    }

    fn sep(self) -> char {
        match self {
            PathStyle::Windows => '\\',
            PathStyle::Posix => '/',
        }
    }
}

/// パスの形式を見分ける。絶対パスでなければ `None`。
/// `X:\` / `X:/` / `X:` (ドライブ) と `\\` / `//` (UNC) は Windows、`/` で始まれば POSIX。
pub fn detect_style(p: &str) -> Option<PathStyle> {
    let b = p.as_bytes();
    if b.len() >= 2
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/')
    {
        return Some(PathStyle::Windows);
    }
    if p.starts_with("\\\\") || p.starts_with("//") || p.starts_with("\\/") || p.starts_with("/\\")
    {
        return Some(PathStyle::Windows);
    }
    if p.starts_with('/') {
        return Some(PathStyle::Posix);
    }
    None
}

/// 正規化した付け替え元 / 先の先頭。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefix {
    pub style: PathStyle,
    /// 区切りをそろえ、重なった区切りと末尾の区切りを除いたもの。POSIX のルート `/` は空文字。
    pub text: String,
}

impl Prefix {
    /// 入力を正規化する。空・相対パスはエラー。
    pub fn parse(input: &str) -> Result<Prefix, RelocateError> {
        let s = input.trim();
        if s.is_empty() {
            return Err(RelocateError::Invalid("パスを入力してください".into()));
        }
        let style = detect_style(s)
            .ok_or_else(|| RelocateError::Invalid(format!("絶対パスを指定してください: {s}")))?;
        let sep = style.sep();
        let unc = style == PathStyle::Windows && !s.as_bytes()[0].is_ascii_alphabetic();
        let mut out = String::new();
        let body = if unc {
            out.push_str("\\\\");
            &s[2..]
        } else {
            s
        };
        let lead = out.len();
        let mut prev_sep = unc;
        for c in body.chars() {
            if style.is_sep(c) {
                if !prev_sep {
                    out.push(sep);
                }
                prev_sep = true;
            } else {
                out.push(c);
                prev_sep = false;
            }
        }
        while out.len() > lead && out.ends_with(sep) {
            out.pop();
        }
        if unc && out.len() == lead {
            return Err(RelocateError::Invalid(format!(
                "UNC パスにはサーバー名が要ります: {s}"
            )));
        }
        // ドライブ文字は大文字にそろえる (表示と書き換え後のパスを見やすくするだけ。照合は区別しない)。
        if style == PathStyle::Windows && !unc {
            out.replace_range(0..1, &out[0..1].to_ascii_uppercase());
        }
        Ok(Prefix { style, text: out })
    }

    /// `loc` がこの先頭の下 (またはこの先頭そのもの) なら、先頭の直後の byte 位置を返す。
    pub fn match_len(&self, loc: &str) -> Option<usize> {
        if detect_style(loc) != Some(self.style) {
            return None;
        }
        let mut li = loc.char_indices();
        for pc in self.text.chars() {
            let (_, lc) = li.next()?;
            let same = match self.style {
                PathStyle::Windows => {
                    if self.style.is_sep(pc) {
                        self.style.is_sep(lc)
                    } else {
                        pc == lc || pc.to_lowercase().eq(lc.to_lowercase())
                    }
                }
                PathStyle::Posix => pc == lc,
            };
            if !same {
                return None;
            }
        }
        let pos = li.next().map_or(loc.len(), |(i, _)| i);
        match loc[pos..].chars().next() {
            None => Some(pos),
            Some(c) if self.style.is_sep(c) => Some(pos),
            Some(_) => None,
        }
    }
}

/// `loc` を `from` から `to` へ付け替えたパス。一致しなければ `None`。
pub fn remap(loc: &str, from: &Prefix, to: &Prefix) -> Option<String> {
    let pos = from.match_len(loc)?;
    let rest = &loc[pos..];
    let rest = if from.style == to.style {
        rest.to_string()
    } else {
        match to.style {
            PathStyle::Posix => rest.replace('\\', "/"),
            PathStyle::Windows => rest.replace('/', "\\"),
        }
    };
    let out = format!("{}{}", to.text, rest);
    (!out.is_empty()).then_some(out)
}

/// 同じファイルを指すかを比べるためのキー (Windows 形式は大文字小文字と区切りの違いを無視する)。
fn path_key(p: &str) -> String {
    match detect_style(p) {
        Some(PathStyle::Windows) => p.to_lowercase().replace('/', "\\"),
        _ => p.to_string(),
    }
}

/// 付け替えのエラー。
#[derive(Debug)]
pub enum RelocateError {
    /// 入力が不正 (空・相対パス・付け替え元と先が同じ)。
    Invalid(String),
    Db(rusqlite::Error),
}

impl fmt::Display for RelocateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RelocateError::Invalid(m) => f.write_str(m),
            RelocateError::Db(e) => write!(f, "db error: {e}"),
        }
    }
}

impl std::error::Error for RelocateError {}

impl From<rusqlite::Error> for RelocateError {
    fn from(e: rusqlite::Error) -> Self {
        RelocateError::Db(e)
    }
}

/// 付け替える 1 曲。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelocatePair {
    pub track_id: i64,
    pub from: String,
    pub to: String,
    /// 付け替え先にファイルがあるか (衝突の例では未確認なので false)。
    pub exists: bool,
}

/// 整理先フォルダ (`library_root`) も付け替え元の下にあったときの変更。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RootChange {
    pub from: String,
    pub to: String,
}

/// 付け替えの計画 (プレビューと適用で共通)。
#[derive(Debug, Clone)]
pub struct Plan {
    pub from: Prefix,
    pub to: Prefix,
    /// 付け替える曲 (衝突を除く)。
    pub moves: Vec<RelocatePair>,
    /// 付け替え先を別の曲が使っているので付け替えない曲 (`to` は使われているパス)。
    pub conflicts: Vec<RelocatePair>,
    pub library_root: Option<RootChange>,
}

/// プレビュー / 適用の結果 (Tauri / HTTP API の応答)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelocateReport {
    /// 正規化した付け替え元 / 先。
    pub from: String,
    pub to: String,
    pub dry_run: bool,
    /// 付け替え元に一致した曲の数 (衝突を含む)。
    pub matched: usize,
    /// 付け替え先にファイルがある曲の数 (衝突を除く)。
    pub exists: usize,
    /// 付け替え先にファイルが無い曲の数 (衝突を除く)。
    pub missing: usize,
    /// 付け替え先を別の曲が使っているので飛ばす曲の数。
    pub conflicts: usize,
    /// 実際に書き換えた曲の数 (プレビューでは 0)。
    pub updated: usize,
    /// 付け替え例 (先頭 [`SAMPLE_LIMIT`] 件)。
    pub samples: Vec<RelocatePair>,
    /// 衝突の例 (先頭 [`SAMPLE_LIMIT`] 件)。
    pub conflict_samples: Vec<RelocatePair>,
    /// 整理先フォルダも書き換える (書き換えた) とき。
    pub library_root: Option<RootChange>,
}

impl Plan {
    pub fn report(&self, dry_run: bool, updated: usize) -> RelocateReport {
        let exists = self.moves.iter().filter(|m| m.exists).count();
        RelocateReport {
            from: self.from.text_or_root(),
            to: self.to.text_or_root(),
            dry_run,
            matched: self.moves.len() + self.conflicts.len(),
            exists,
            missing: self.moves.len() - exists,
            conflicts: self.conflicts.len(),
            updated,
            samples: self.moves.iter().take(SAMPLE_LIMIT).cloned().collect(),
            conflict_samples: self.conflicts.iter().take(SAMPLE_LIMIT).cloned().collect(),
            library_root: self.library_root.clone(),
        }
    }
}

impl Prefix {
    /// 表示用 (POSIX のルートは `/`)。
    pub fn text_or_root(&self) -> String {
        if self.text.is_empty() {
            "/".to_string()
        } else {
            self.text.clone()
        }
    }
}

/// 付け替えの計画を立てる (DB は書き換えない)。`only` があればその曲 (track_id) だけを対象にする
/// (取り消しで、記録した曲だけを戻すとき)。`only` が無いときは整理先フォルダも対象にする。
pub fn plan(
    db: &Database,
    from: &str,
    to: &str,
    only: Option<&HashSet<i64>>,
) -> Result<Plan, RelocateError> {
    let from = Prefix::parse(from)?;
    let to = Prefix::parse(to)?;
    if from == to {
        return Err(RelocateError::Invalid(
            "付け替え元と付け替え先が同じです".into(),
        ));
    }
    let rows = db.track_locations_for_file_check()?;
    let mut candidates: Vec<(i64, String, String)> = Vec::new();
    let mut matched_ids: HashSet<i64> = HashSet::new();
    for (track_id, loc, _) in &rows {
        let Some(loc) = loc.as_deref().filter(|l| !l.is_empty()) else {
            continue;
        };
        if only.is_some_and(|s| !s.contains(track_id)) {
            continue;
        }
        if let Some(new) = remap(loc, &from, &to) {
            if new != loc {
                candidates.push((*track_id, loc.to_string(), new));
                matched_ids.insert(*track_id);
            }
        }
    }
    // 付け替えない曲が使っているパス。付け替える曲どうしでも同じパスになったら後の曲を飛ばす。
    let mut occupied: HashSet<String> = rows
        .iter()
        .filter(|(id, _, _)| !matched_ids.contains(id))
        .filter_map(|(_, loc, _)| loc.as_deref().filter(|l| !l.is_empty()).map(path_key))
        .collect();
    let mut moves = Vec::new();
    let mut conflicts = Vec::new();
    for (track_id, old, new) in candidates {
        if occupied.insert(path_key(&new)) {
            let exists = Path::new(&new).is_file();
            moves.push(RelocatePair {
                track_id,
                from: old,
                to: new,
                exists,
            });
        } else {
            conflicts.push(RelocatePair {
                track_id,
                from: old,
                to: new,
                exists: false,
            });
        }
    }
    let library_root = if only.is_none() {
        db.get_state("library_root")?
            .filter(|r| !r.trim().is_empty())
            .and_then(|root| {
                remap(&root, &from, &to)
                    .filter(|new| *new != root)
                    .map(|new| RootChange {
                        from: root,
                        to: new,
                    })
            })
    } else {
        None
    };
    Ok(Plan {
        from,
        to,
        moves,
        conflicts,
        library_root,
    })
}

/// 計画どおりに書き換える (曲の場所・`file_exists`・整理先フォルダ) 。1 トランザクション。
/// 書き換えた track_id を返す。
pub fn apply(db: &Database, plan: &Plan) -> Result<Vec<i64>, RelocateError> {
    let windows = plan.to.style == PathStyle::Windows;
    let updates: Vec<(i64, String, String, String, bool)> = plan
        .moves
        .iter()
        .map(|m| {
            (
                m.track_id,
                m.from.clone(),
                m.to.clone(),
                crate::itunes_xml::writer::path_to_file_url_styled(&m.to, windows),
                m.exists,
            )
        })
        .collect();
    let tx = db.nested_txn(true)?;
    let done = db.remap_track_locations(&updates)?;
    if let Some(root) = &plan.library_root {
        db.set_state("library_root", &root.to)?;
    }
    tx.commit()?;
    Ok(done)
}

/// 付け替え元の候補 1 件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub prefix: String,
    /// この下にあるリンク切れの曲の数。
    pub count: usize,
}

/// リンク切れの曲 (`file_exists = 0`) の場所から、付け替え元の候補 (よく出るフォルダの先頭) を返す。
/// ドライブ・ルートの下 1〜3 階層のフォルダを数え、子と同じ曲数の親は子に任せて出さない
/// (全曲が `D:\Music\iTunes\Media` の下なら、その 1 つだけを出す)。曲数の多い順に最大 `limit` 件。
pub fn suggestions(db: &Database, limit: usize) -> Result<Vec<Suggestion>, RelocateError> {
    let rows = db.track_locations_for_file_check()?;
    // キー (照合用) → (表示, 深さ, 曲数)。
    let mut counts: HashMap<String, (String, usize, usize)> = HashMap::new();
    for (_, loc, exists) in rows {
        if exists != Some(false) {
            continue;
        }
        let Some(loc) = loc else { continue };
        for (depth, prefix) in folder_prefixes(&loc) {
            let e = counts
                .entry(path_key(&prefix))
                .or_insert_with(|| (prefix, depth, 0));
            e.2 += 1;
        }
    }
    // 親 → 子のうち曲数が親と同じものがあれば、親は出さない。
    let by_key: BTreeMap<&String, &(String, usize, usize)> = counts.iter().collect();
    let mut covered: HashSet<&String> = HashSet::new();
    for (prefix, depth, count) in by_key.values() {
        if *depth <= 1 {
            continue;
        }
        let Some(parent) = parent_prefix(prefix) else {
            continue;
        };
        let pk = path_key(&parent);
        if let Some((pkey, (_, _, pcount))) = by_key.get_key_value(&pk) {
            if pcount == count {
                covered.insert(pkey);
            }
        }
    }
    let mut out: Vec<Suggestion> = by_key
        .iter()
        .filter(|(k, _)| !covered.contains(*k))
        .map(|(_, (prefix, _, count))| Suggestion {
            prefix: prefix.clone(),
            count: *count,
        })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.prefix.cmp(&b.prefix)));
    out.truncate(limit);
    Ok(out)
}

/// `loc` のフォルダの先頭を、浅いほうから [`SUGGESTION_DEPTH`] 階層まで `(深さ, パス)` で返す。
/// ファイル名 (最後の要素) は含めない。UNC は `\\server\share` を深さ 1 とする。
fn folder_prefixes(loc: &str) -> Vec<(usize, String)> {
    let Some(style) = detect_style(loc) else {
        return Vec::new();
    };
    let sep = style.sep();
    let parts: Vec<&str> = loc
        .split(|c| style.is_sep(c))
        .filter(|s| !s.is_empty())
        .collect();
    // parts の最後はファイル名。
    let (root, dirs): (String, &[&str]) = match style {
        PathStyle::Posix => (String::new(), &parts[..parts.len().saturating_sub(1)]),
        PathStyle::Windows if loc.as_bytes()[0].is_ascii_alphabetic() => {
            if parts.is_empty() {
                return Vec::new();
            }
            (
                parts[0].to_ascii_uppercase(),
                &parts[1..parts.len().saturating_sub(1).max(1)],
            )
        }
        PathStyle::Windows => {
            if parts.len() < 3 {
                return Vec::new();
            }
            (
                format!("\\\\{}\\{}", parts[0], parts[1]),
                &parts[2..parts.len() - 1],
            )
        }
    };
    let unc = style == PathStyle::Windows && !loc.as_bytes()[0].is_ascii_alphabetic();
    let mut out = Vec::new();
    let mut cur = root;
    if unc {
        out.push((1, cur.clone()));
    }
    let base = usize::from(unc);
    for (i, d) in dirs.iter().enumerate() {
        if i + base >= SUGGESTION_DEPTH {
            break;
        }
        cur.push(sep);
        cur.push_str(d);
        out.push((i + 1 + base, cur.clone()));
    }
    out
}

/// 1 つ上のフォルダ (区切りより前)。
fn parent_prefix(p: &str) -> Option<String> {
    let style = detect_style(p)?;
    let i = p.rfind(|c| style.is_sep(c))?;
    (i > 0).then(|| p[..i].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Prefix {
        Prefix::parse(s).unwrap()
    }

    // covers: relocate.matchesWholeFoldersOnly, relocate.rejectsInvalidPrefixes
    #[test]
    fn parse_normalizes_prefixes() {
        assert_eq!(p("D:\\Music\\").text, "D:\\Music");
        assert_eq!(p("d:/Music//x/").text, "D:\\Music\\x");
        assert_eq!(p("D:\\").text, "D:");
        assert_eq!(p("\\\\nas\\share\\").text, "\\\\nas\\share");
        assert_eq!(p("//nas/share").text, "\\\\nas\\share");
        assert_eq!(p("/srv/music/").text, "/srv/music");
        assert_eq!(p("/srv//music").text, "/srv/music");
        assert_eq!(p("/").text, "");
        assert_eq!(p("D:\\Music").style, PathStyle::Windows);
        assert_eq!(p("/srv").style, PathStyle::Posix);
        assert!(Prefix::parse("").is_err());
        assert!(Prefix::parse("  ").is_err());
        assert!(Prefix::parse("music/a").is_err());
        assert!(Prefix::parse("D:music").is_err());
        assert!(Prefix::parse("\\\\").is_err());
    }

    // covers: relocate.matchesWholeFoldersOnly, relocate.ignoresCaseOnlyForWindowsPaths
    #[test]
    fn matches_only_on_folder_boundaries() {
        let from = p("/srv/music");
        assert_eq!(from.match_len("/srv/music/a.mp3"), Some(10));
        assert_eq!(from.match_len("/srv/music"), Some(10));
        assert_eq!(from.match_len("/srv/musicals/a.mp3"), None);
        assert_eq!(from.match_len("/srv/Music/a.mp3"), None); // POSIX は大文字小文字を区別する
        assert_eq!(from.match_len("D:\\srv\\music\\a.mp3"), None);
        let win = p("D:\\Music");
        assert_eq!(win.match_len("d:/music/a.mp3"), Some(8));
        assert_eq!(win.match_len("D:\\MUSIC\\a.mp3"), Some(8));
        assert_eq!(win.match_len("D:\\Musicals\\a.mp3"), None);
        assert_eq!(win.match_len("/D:/Music/a.mp3"), None);
        // ルート (`/`) はすべての POSIX パスに一致する。
        assert_eq!(p("/").match_len("/a/b.mp3"), Some(0));
    }

    // covers: relocate.ignoresCaseOnlyForWindowsPaths, relocate.convertsSeparatorsAcrossPlatforms
    #[test]
    fn remap_converts_separators_between_styles() {
        let (wf, pt) = (p("D:\\Music"), p("/srv/music"));
        assert_eq!(
            remap("D:\\Music\\Artist\\Album\\01 a.mp3", &wf, &pt).as_deref(),
            Some("/srv/music/Artist/Album/01 a.mp3")
        );
        // 区切りが混ざっていても、大文字小文字が違っても一致し、残りの大文字小文字は保つ。
        assert_eq!(
            remap("d:/music\\Artist/B.flac", &wf, &pt).as_deref(),
            Some("/srv/music/Artist/B.flac")
        );
        assert_eq!(
            remap("/srv/music/Artist/B.flac", &pt, &p("E:/Audio/")).as_deref(),
            Some("E:\\Audio\\Artist\\B.flac")
        );
        // 同じ形式なら残りはそのまま。
        assert_eq!(
            remap("D:\\Music\\a/b.mp3", &wf, &p("E:\\")).as_deref(),
            Some("E:\\a/b.mp3")
        );
        assert_eq!(
            remap(
                "\\\\nas\\share\\x\\y.mp3",
                &p("//nas/share"),
                &p("/mnt/nas")
            )
            .as_deref(),
            Some("/mnt/nas/x/y.mp3")
        );
        assert_eq!(
            remap("/a/b.mp3", &p("/"), &p("/mnt/old")).as_deref(),
            Some("/mnt/old/a/b.mp3")
        );
        assert_eq!(remap("/srv/musicals/a.mp3", &pt, &wf), None);
    }

    fn insert(db: &Database, id: i64, loc: &str, exists: bool) {
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, location_path, location_raw, file_exists)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    id,
                    format!("{id:016X}"),
                    format!("song {id}"),
                    loc,
                    format!("file://{loc}"),
                    exists as i32
                ],
            )
            .unwrap();
    }

    fn loc(db: &Database, id: i64) -> (String, String, bool) {
        db.conn
            .query_row(
                "SELECT location_path, location_raw, file_exists FROM tracks WHERE track_id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)),
            )
            .unwrap()
    }

    // covers: relocate.matchesWholeFoldersOnly, relocate.skipsPathsUsedByOthers
    // covers: relocate.previewReportsWithoutWriting, relocate.updatesLocationAndMissingState
    #[test]
    fn plan_reports_existing_files_and_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().to_string();
        std::fs::write(dir.path().join("a.mp3"), b"x").unwrap();
        let db = Database::open_memory().unwrap();
        insert(&db, 1, "D:\\Music\\a.mp3", false);
        insert(&db, 2, "d:/music/b.mp3", false);
        insert(&db, 3, "D:\\Musicals\\c.mp3", false);
        // 付け替え先 (c.mp3) を別の曲が使っている。
        let at = |name: &str| dir.path().join(name).to_string_lossy().to_string();
        insert(&db, 4, &at("c.mp3"), true);
        insert(&db, 5, "D:\\Music\\c.mp3", false);
        // 付け替える曲どうしが同じパスになる (区切りだけ違う)。
        insert(&db, 6, "D:/Music/a.mp3", false);

        let plan = plan(&db, "D:\\Music\\", &root, None).unwrap();
        let r = plan.report(true, 0);
        assert_eq!(r.matched, 4);
        assert_eq!(r.conflicts, 2);
        assert_eq!(r.exists, 1);
        assert_eq!(r.missing, 1);
        let moved: Vec<i64> = plan.moves.iter().map(|m| m.track_id).collect();
        assert_eq!(moved, vec![1, 2]);
        assert_eq!(plan.moves[0].to, at("a.mp3"));
        let skipped: Vec<i64> = plan.conflicts.iter().map(|m| m.track_id).collect();
        assert_eq!(skipped, vec![5, 6]);
        // プレビューでは書き換えない。
        assert_eq!(loc(&db, 1).0, "D:\\Music\\a.mp3");

        let done = apply(&db, &plan).unwrap();
        assert_eq!(done, vec![1, 2]);
        let (path1, raw1, exists1) = loc(&db, 1);
        assert_eq!(path1, at("a.mp3"));
        assert!(raw1.starts_with("file://") && raw1.ends_with("/a.mp3"));
        assert!(exists1);
        assert!(!loc(&db, 2).2);
        assert_eq!(loc(&db, 3).0, "D:\\Musicals\\c.mp3");
        assert_eq!(loc(&db, 5).0, "D:\\Music\\c.mp3");
    }

    // covers: relocate.rejectsInvalidPrefixes
    #[test]
    fn plan_rejects_same_prefix_and_relative_paths() {
        let db = Database::open_memory().unwrap();
        assert!(matches!(
            plan(&db, "/srv/music/", "/srv/music", None),
            Err(RelocateError::Invalid(_))
        ));
        assert!(plan(&db, "music", "/srv", None).is_err());
        // Windows のドライブ文字の違いだけなら別物 (D: → E:)。大文字小文字だけの違いは書き換えられる。
        assert!(plan(&db, "D:\\Music", "d:\\music", None).is_ok());
    }

    // covers: relocate.rewritesOrganizeRootToo
    #[test]
    fn plan_moves_library_root_under_the_prefix() {
        let db = Database::open_memory().unwrap();
        db.set_state("library_root", "D:\\Music\\Library").unwrap();
        let plan1 = plan(&db, "D:\\Music", "/srv/music", None).unwrap();
        assert_eq!(
            plan1.library_root,
            Some(RootChange {
                from: "D:\\Music\\Library".into(),
                to: "/srv/music/Library".into()
            })
        );
        apply(&db, &plan1).unwrap();
        assert_eq!(
            db.get_state("library_root").unwrap().as_deref(),
            Some("/srv/music/Library")
        );
        // 外にあるときは触らない。
        let plan2 = plan(&db, "/other", "/x", None).unwrap();
        assert_eq!(plan2.library_root, None);
    }

    #[test]
    fn suggestions_pick_common_missing_folders() {
        let db = Database::open_memory().unwrap();
        for i in 0..5 {
            insert(
                &db,
                i,
                &format!("D:\\Music\\iTunes\\Media\\A{i}\\x.mp3"),
                false,
            );
        }
        insert(&db, 10, "d:/music/itunes/media/B/y.mp3", false);
        for i in 20..22 {
            insert(&db, i, &format!("/home/me/Music/s{i}.mp3"), false);
        }
        // ファイルがある曲は数えない。
        insert(&db, 30, "/srv/ok/a.mp3", true);
        let s = suggestions(&db, SUGGESTION_LIMIT).unwrap();
        assert_eq!(
            s,
            vec![
                Suggestion {
                    prefix: "D:\\Music\\iTunes\\Media".into(),
                    count: 6
                },
                Suggestion {
                    prefix: "/home/me/Music".into(),
                    count: 2
                },
            ]
        );
    }

    #[test]
    fn folder_prefixes_skip_file_names() {
        assert_eq!(folder_prefixes("/a/b.mp3"), vec![(1, "/a".to_string())]);
        assert_eq!(folder_prefixes("D:\\b.mp3"), Vec::<(usize, String)>::new());
        assert_eq!(
            folder_prefixes("\\\\nas\\share\\x\\y\\z\\f.mp3"),
            vec![
                (1, "\\\\nas\\share".to_string()),
                (2, "\\\\nas\\share\\x".to_string()),
                (3, "\\\\nas\\share\\x\\y".to_string()),
            ]
        );
    }
}
