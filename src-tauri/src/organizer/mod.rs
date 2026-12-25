//! 取り込んだ音声ファイルを `<root>/<AlbumArtist>/<Album>/<ファイル名>` へ物理整理する。
//!
//! フォルダ規則・サニタイズ規則は、実際に iTunes で整理済みの
//! `iTunes Media/Music/` ディレクトリ構造 (約 32,000 曲) を分析して確定した:
//!
//! - 階層は `<artist>/<album>/<file>` の 2 段。
//! - artist ディレクトリの出所: `Compilation` フラグ → `Compilations`、
//!   なければ Album Artist、なければ Artist、どちらも無ければ `Unknown Artist`。
//!   (実測: album_artist 31,326 / artist 284 / Compilations 192 / unknown 1)
//! - 禁止文字は **除去ではなく `_` へ置換** する (実測: 置換 1,291 / 除去 0)。
//!   例: `5/10` → `5_10`、`Eutopia / EMOTION` → `Eutopia _ EMOTION`。
//! - 末尾ドットは Windows で不可なため、末尾の `.` 1 個を `_` に置換する。
//!   例: `God knows...` → `God knows.._`、`e.p.` → `e.p_`。
//!
//! このモジュールは tauri / DB に依存しないため単体テスト可能。
//! (例外: 編集後の移動 + DB location 追従をまとめた `edit` サブモジュールのみ DB に依存する。)

use std::path::{Path, PathBuf};

mod edit;
pub use edit::{relocate_after_edit, RelocateOutcome};

use lofty::tag::{Accessor, ItemKey, ItemValue, Tag, TagItem, TagType};

use crate::metadata::tags;

/// Windows / iTunes が許さないパス文字。各々 `_` に置換する。
const FORBIDDEN: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// Windows の予約デバイス名 (拡張子の有無を問わず使えない)。
fn is_reserved(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or(&upper);
    if matches!(stem, "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    // COM1..9 / LPT1..9
    stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && matches!(stem.as_bytes()[3], b'1'..=b'9')
}

/// パスコンポーネント (artist / album) 用サニタイズ。
///
/// 実 iTunes の挙動に合わせて、禁止文字は **除去せず `_` に置換** する。
pub fn sanitize_component(name: &str) -> String {
    // 1. 禁止文字を _ に置換。
    let replaced: String = name
        .chars()
        .map(|c| if FORBIDDEN.contains(&c) { '_' } else { c })
        .collect();

    // 2. 前後の空白を除去 (Windows は末尾の空白を許さない)。
    let mut result = replaced.trim().to_string();

    // `.` / `..` を含むドットだけの名前はパス要素として解釈させない。
    if !result.is_empty() && result.chars().all(|c| c == '.') {
        return "_".to_string();
    }

    // 3. 末尾ドットを _ に置換 (Windows は末尾ドットを許さない)。
    //    iTunes は末尾の "." 1 個だけを "_" にする ("a.." → "a._")。
    if result.ends_with('.') {
        result.pop();
        result.push('_');
    }

    // 4. 予約デバイス名は末尾に _ を付与。
    if is_reserved(&result) {
        result.push('_');
    }

    // 5. 空になったらプレースホルダ。
    if result.is_empty() {
        "_".to_string()
    } else {
        result
    }
}

/// artist ディレクトリ名を決める。
/// Compilation → `Compilations`、なければ Album Artist、なければ Artist、
/// どちらも空なら `Unknown Artist`。
fn pick_artist(artist: Option<&str>, album_artist: Option<&str>, compilation: bool) -> String {
    if compilation {
        return "Compilations".to_string();
    }
    let aa = album_artist.map(str::trim).filter(|s| !s.is_empty());
    let a = artist.map(str::trim).filter(|s| !s.is_empty());
    aa.or(a).unwrap_or("Unknown Artist").to_string()
}

/// ファイル名 (拡張子前の stem) 用サニタイズ。
///
/// ディレクトリ用の [`sanitize_component`] と違い、**末尾ドットは置換しない**。
/// ファイル名では後ろに拡張子が続くため末尾ドットにならず、実 iTunes も
/// `God knows....mp3` のようにタイトルのドットを保持している。
pub fn sanitize_title(name: &str) -> String {
    let result = name
        .chars()
        .map(|c| if FORBIDDEN.contains(&c) { '_' } else { c })
        .collect::<String>()
        .trim()
        .to_string();
    // 拡張子が無い入力でもファイル名が `.` / `..` にならないよう防ぐ。
    if !result.is_empty() && result.chars().all(|c| c == '.') {
        "_".to_string()
    } else {
        result
    }
}

/// 整理対象トラックのメタデータ。`target_path` に渡す。
#[derive(Default)]
pub struct TrackMeta<'a> {
    pub title: Option<&'a str>,
    pub artist: Option<&'a str>,
    pub album_artist: Option<&'a str>,
    pub album: Option<&'a str>,
    pub compilation: bool,
    pub track_number: Option<i64>,
    pub disc_number: Option<i64>,
    pub disc_count: Option<i64>,
}

/// iTunes 準拠のファイル名を組み立てる (拡張子は元ファイルから維持)。
///
/// 実ライブラリ約 32,000 曲の分析で確定した規則:
/// - トラック番号あり: `NN Title.ext` (2 桁ゼロ埋め、100 以上は自然桁)
/// - マルチディスク: `D-NN Title.ext`
///   (マルチディスク = Disc Number があり、かつ Disc Count が 1 でない)
/// - トラック番号なし: `Title.ext`
/// - タイトルが空なら元ファイル名の stem にフォールバック
pub fn build_file_name(
    title: Option<&str>,
    track_number: Option<i64>,
    disc_number: Option<i64>,
    disc_count: Option<i64>,
    source: &Path,
) -> String {
    let ext = source.extension().map(|s| s.to_string_lossy().to_string());

    let title_part = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(sanitize_title)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            source
                .file_stem()
                .map(|s| sanitize_title(&s.to_string_lossy()))
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "track".to_string());

    // マルチディスク = Disc Number があり、かつ Disc Count が 1 でない。
    // (Disc Count==1 の単一ディスクはプレフィックスを付けない、が実測の挙動)
    let multi_disc = disc_number.is_some() && disc_count != Some(1);

    let stem = match track_number {
        Some(n) if n > 0 => {
            if multi_disc {
                let d = disc_number.unwrap_or(1);
                format!("{}-{:02} {}", d, n, title_part)
            } else {
                format!("{:02} {}", n, title_part)
            }
        }
        _ => title_part,
    };

    match ext {
        Some(e) => format!("{}.{}", stem, e),
        None => stem,
    }
}

/// `<root>/<artist>/<album>/<iTunes 準拠ファイル名>` を組み立てる。
pub fn target_path(root: &Path, meta: &TrackMeta, source: &Path) -> PathBuf {
    let artist_dir = sanitize_component(&pick_artist(
        meta.artist,
        meta.album_artist,
        meta.compilation,
    ));
    let album_dir = sanitize_component(
        meta.album
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown Album"),
    );
    let file_name = build_file_name(
        meta.title,
        meta.track_number,
        meta.disc_number,
        meta.disc_count,
        source,
    );
    root.join(artist_dir).join(album_dir).join(file_name)
}

/// 整理先ルートが設定されているときだけ relocate 先パスを返す。
///
/// 「タグをファイルへ書き戻す」ことと「ファイルを整理先へ移動する」ことを
/// 分離するための判定関数 (#163)。ルート未設定 (`None` / 空白のみ) は
/// 「整理しない」を意味する `None` を返し、呼び出し側はファイルを移動せず
/// タグ書き戻しだけを行う。
pub fn organize_target(root: Option<&str>, meta: &TrackMeta, source: &Path) -> Option<PathBuf> {
    let root = root.map(str::trim).filter(|s| !s.is_empty())?;
    Some(target_path(Path::new(root), meta, source))
}

/// 既存の別ファイルと衝突する場合 ` (2)` などを付けて回避する。
pub(crate) fn resolve_collision(target: &Path, source: &Path) -> PathBuf {
    if !target.exists() {
        return target.to_path_buf();
    }
    // 同一ファイル (移動元 == 移動先) なら衝突ではない。
    if let (Ok(a), Ok(b)) = (target.canonicalize(), source.canonicalize()) {
        if a == b {
            return target.to_path_buf();
        }
    }
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = target.extension().map(|s| s.to_string_lossy().to_string());
    let dir = target.parent().map(Path::to_path_buf).unwrap_or_default();
    for i in 2..10_000 {
        let name = match &ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    target.to_path_buf()
}

/// relocate のモード。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// 元ファイルを残す (インポート / D&D 時)。
    Copy,
    /// 元ファイルを移動する (メタデータ編集時)。
    Move,
}

/// ファイルを `target` へ relocate する。戻り値は実際の配置先パス (衝突回避後)。
pub fn relocate(source: &Path, target: &Path, mode: Mode) -> Result<PathBuf, String> {
    // 同一パスなら何もしない。
    if source == target {
        return Ok(target.to_path_buf());
    }
    let final_target = resolve_collision(target, source);
    if final_target == source {
        return Ok(final_target);
    }
    if let Some(parent) = final_target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    match mode {
        Mode::Copy => {
            std::fs::copy(source, &final_target).map_err(|e| format!("copy failed: {e}"))?;
        }
        Mode::Move => {
            // rename は同一デバイス内のみ成功。失敗したら copy + remove にフォールバック。
            if std::fs::rename(source, &final_target).is_err() {
                std::fs::copy(source, &final_target).map_err(|e| format!("copy failed: {e}"))?;
                std::fs::remove_file(source).map_err(|e| format!("remove failed: {e}"))?;
            }
        }
    }
    Ok(final_target)
}

/// 実ファイルに書き戻すタグ値。`None` のフィールドは触らない (既存タグを保持)。
#[derive(Default)]
pub struct TagWrite<'a> {
    pub title: Option<&'a str>,
    pub artist: Option<&'a str>,
    pub album_artist: Option<&'a str>,
    pub composer: Option<&'a str>,
    pub album: Option<&'a str>,
    pub genre: Option<&'a str>,
    pub comments: Option<&'a str>,
    pub year: Option<i64>,
    pub track_number: Option<i64>,
    pub track_count: Option<i64>,
    pub disc_number: Option<i64>,
    pub disc_count: Option<i64>,
    pub compilation: Option<bool>,
    /// BPM。整数へ丸めて書き込む (タグ側が整数しか持てないため)。
    pub bpm: Option<f64>,
    /// キー。ファイルにあるキーを書き換えるかの規則は [`KeyWrite`]。
    pub key: Option<KeyWrite>,
    /// 並べ替え用の読み (#156)。ID3v2 TSOT/TSOP/TSOA/TSO2・MP4 sonm/soar/soal/soaa・
    /// Vorbis TITLESORT/ARTISTSORT/ALBUMSORT/ALBUMARTISTSORT へ書く。空文字はキーごと除去 (クリア)。
    pub sort_name: Option<&'a str>,
    pub sort_artist: Option<&'a str>,
    pub sort_album: Option<&'a str>,
    pub sort_album_artist: Option<&'a str>,
}

/// ファイルの `InitialKey` に書くキー ([`TagWrite::key`])。
///
/// ファイルにあるキーは、もとからあったか、ほかのアプリ (Mixed In Key など) が書いた値かもしれないので、残すのが
/// 既定。書き換えるのは、ライブラリの値を優先するとき (`forced`) と、アプリが前に書いた値のままのとき (全部の値が
/// `written` と同じ文字) だけ。どちらでも、表記が違うだけの同じキー (`8A` と `Am`) なら書き換えない。
#[derive(Debug, Clone, Default)]
pub struct KeyWrite {
    /// 書く値 ([`effective_initial_key`])。音楽表記 ("Am" / "F#m" / "C") で渡す。Camelot ("8A") は DJ ソフトが
    /// 解釈しないので書かない。None なら、アプリが前に書いた値を消す。
    pub value: Option<String>,
    /// ファイルにほかのキーがあっても `value` に書き換える。編集では、手動の上書きがあるときだけ。
    pub forced: bool,
    /// アプリがこのファイルへ最後に書いた文字 ([`crate::db::Database::key_tag_written`])。
    pub written: Option<String>,
}

/// [`write_tags`] がキーのタグをどうしたか。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyTag {
    /// 触っていない。
    Untouched,
    /// この文字に書き換えた (None なら消した)。呼び出し側は、次の [`KeyWrite::written`] として DB に残す。
    Rewritten(Option<String>),
}

/// ファイルに書くキー ([`KeyWrite::value`])。曲が持つキー ([`crate::models::Track::own_key`]) ?? 解析値を、
/// 音楽表記にしたもの。どちらも無ければ None。
pub fn effective_initial_key(
    own_key: Option<&str>,
    analysis: Option<&crate::models::TrackAnalysis>,
) -> Option<String> {
    match own_key {
        Some(k) => tags::key_text(k),
        None => analysis
            .and_then(|a| a.key_name.as_deref())
            .and_then(tags::key_name_to_initial_key),
    }
}

/// lofty で実ファイルのプライマリタグを更新して保存する。
/// 他アプリ (rekordbox 等) でも編集後のメタデータが正しく見えるようにするため。
///
/// 書くのは **ファイルの値と違う項目だけ**。呼び出し側は DB の全項目を渡してくるが、DB は 1 つの項目に 1 つの
/// 値しか持たないので、同じ項目まで書き直すと、関係のない編集のたびに、ファイルにある 2 つ目以降の
/// アーティストや BPM の小数が消える。同じかどうかは、取り込みがそのファイルから読む値と比べて決める。
/// 違う項目が 1 つも無ければ、ファイルには触らない (更新日時も変わらない)。
///
/// キーだけは、ファイルの値と違っても残すことがある ([`KeyWrite`])。書き換えたかどうかを返す。
pub fn write_tags(path: &Path, w: &TagWrite) -> Result<KeyTag, String> {
    let mut tag = tags::read_primary(path)?;
    let (changed, key) = apply_changes(&mut tag, w);
    if changed {
        tags::save(&mut tag, path).map_err(|e| format!("save tags failed: {e}"))?;
    }
    Ok(key)
}

/// `w` のうち、いまの値と違う項目だけを `tag` に書く。何か (キーを含む) を変えたかと、キーをどうしたかを返す。
fn apply_changes(tag: &mut Tag, w: &TagWrite) -> (bool, KeyTag) {
    let mut changed = false;
    for (key, value) in [
        (ItemKey::TrackTitle, w.title),
        (ItemKey::TrackArtist, w.artist),
        (ItemKey::AlbumTitle, w.album),
        (ItemKey::AlbumArtist, w.album_artist),
    ] {
        if let Some(v) = value {
            changed |= set_text(tag, key, v);
        }
    }
    if let Some(v) = w.genre {
        let same = match tags::read_genre(tag) {
            Some(current) => current == v,
            None => v.trim().is_empty(),
        };
        if !same {
            changed |= tag.insert_text(ItemKey::Genre, v.to_string());
        }
    }
    if let Some(v) = w.composer {
        changed |= set_or_remove(tag, ItemKey::Composer, v);
    }
    if let Some(v) = w.comments {
        changed |= set_comment(tag, v);
    }
    if let Some(y) = w.year.filter(|&y| y > 0) {
        if tags::read_year(tag) != Some(y) {
            changed |= set_year(tag, y);
        }
    }
    // 番号と総数は数として比べる ("03" と 3 は同じ)。
    for (key, current, value) in [
        (ItemKey::TrackNumber, tag.track(), w.track_number),
        (ItemKey::TrackTotal, tag.track_total(), w.track_count),
        (ItemKey::DiscNumber, tag.disk(), w.disc_number),
        (ItemKey::DiscTotal, tag.disk_total(), w.disc_count),
    ] {
        if let Some(n) = value.filter(|&n| n > 0) {
            if current.map(i64::from) != Some(n) {
                changed |= tag.insert_text(key, n.to_string());
            }
        }
    }
    if let Some(c) = w.compilation {
        // "1"/"0" で書く。他アプリの判定に合わせる。フラグの無いファイルは「付いていない」と同じなので 0 を足さない。
        if tags::read_compilation(tag) != c {
            let flag = if c { "1" } else { "0" };
            changed |= tag.insert_text(ItemKey::FlagCompilation, flag.to_string());
        }
    }
    if let Some(bpm) = w.bpm.map(|b| b.round() as i64).filter(|&b| b > 0) {
        // BPM の ItemKey はフォーマットで分かれる。ID3v2 (TBPM) / MP4 (tmpo) は
        // 整数の `IntegerBpm`、Vorbis Comments (FLAC/Ogg) は "BPM" に対応する `Bpm`。
        // lofty はマッピングの無い ItemKey を黙って捨てるため、タグ種別で選ぶ。
        let key = match tag.tag_type() {
            TagType::VorbisComments => ItemKey::Bpm,
            _ => ItemKey::IntegerBpm,
        };
        // 小数のある値 ("128.50") は、丸めて同じなら残す。
        if tag.get_string(key).and_then(tags::parse_bpm) != Some(bpm) {
            changed |= tag.insert_text(key, bpm.to_string());
        }
    }
    let key = match &w.key {
        Some(k) => set_key(tag, k),
        None => KeyTag::Untouched,
    };
    changed |= key != KeyTag::Untouched;
    for (key, value) in [
        (ItemKey::TrackTitleSortOrder, w.sort_name),
        (ItemKey::TrackArtistSortOrder, w.sort_artist),
        (ItemKey::AlbumTitleSortOrder, w.sort_album),
        (ItemKey::AlbumArtistSortOrder, w.sort_album_artist),
    ] {
        if let Some(v) = value {
            // 取り込みは読みの前後の空白を落とすので、空白だけの違いは同じとみなす。
            if tag.get_string(key).unwrap_or_default().trim() != v.trim() {
                changed |= set_or_remove(tag, key, v);
            }
        }
    }
    (changed, key)
}

/// 項目の (1 つ目の) 値が `value` と違えば、`value` 1 つに置き換える。置き換えたら true。
/// 項目が無いのは空の値と同じ (空の値を保存しない形式があり、書いても残らないため)。
fn set_text(tag: &mut Tag, key: ItemKey, value: &str) -> bool {
    tag.get_string(key).unwrap_or_default() != value && tag.insert_text(key, value.to_string())
}

/// [`set_text`] と同じだが、空文字ならキーごと除去する (クリア)。
fn set_or_remove(tag: &mut Tag, key: ItemKey, value: &str) -> bool {
    if !value.is_empty() {
        return set_text(tag, key, value);
    }
    let removed = tag.get(key).is_some();
    tag.remove_key(key);
    removed
}

/// キーを書く。書き換えてよいかの規則は [`KeyWrite`]。
///
/// 書くのは rekordbox / Serato / Traktor が読む InitialKey (ID3v2 TKEY / MP4 ----:com.apple.iTunes:initialkey /
/// Vorbis INITIALKEY と、ファイルにあれば KEY)。
fn set_key(tag: &mut Tag, w: &KeyWrite) -> KeyTag {
    let current: Vec<&str> = tags::key_values(tag).collect();
    let no_key = current.is_empty();
    let by_app = current.iter().all(|k| Some(*k) == w.written.as_deref());
    let Some(value) = &w.value else {
        if no_key || !by_app {
            return KeyTag::Untouched;
        }
        tag.remove_key(ItemKey::InitialKey);
        return KeyTag::Rewritten(None);
    };
    let writable = no_key || by_app || w.forced;
    let same = !no_key && current.iter().all(|k| tags::same_key(k, value));
    if same || !writable || !tag.insert_text(ItemKey::InitialKey, value.clone()) {
        return KeyTag::Untouched;
    }
    KeyTag::Rewritten(Some(value.clone()))
}

/// 利用者のコメントを `value` にする (空文字なら除去)。変えたら true。
///
/// ID3 のコメント (COMM) は言語と説明で区別されて何個でも入り、利用者のコメントは説明が空のもの。説明の付いた
/// ものには触らない (iTunes はギャップレス再生の情報を `iTunSMPB`、音量を `iTunNORM` という説明で入れる)。
fn set_comment(tag: &mut Tag, value: &str) -> bool {
    let is_main = |item: &TagItem| item.key() == ItemKey::Comment && item.description().is_empty();
    if value.is_empty() {
        let removed = tag.items().any(is_main);
        tag.retain(|item| !is_main(item));
        return removed;
    }
    let mut lang = None;
    for item in tag.items().filter(|item| is_main(item)) {
        // 言語違いで複数あるときは、どれかが同じなら変えない。どれを利用者のコメントとして見せるかはアプリによって
        // 違うので、iTunes から引き継いだ DB の値が 1 つ目とは限らない。
        if item.value().text() == Some(value) {
            return false;
        }
        lang.get_or_insert(*item.lang());
    }
    tag.retain(|item| !is_main(item));
    let mut item = TagItem::new(ItemKey::Comment, ItemValue::Text(value.to_string()));
    if let Some(lang) = lang {
        item.set_lang(lang);
    }
    tag.push(item)
}

/// 年を書く。録音日 (ID3 TDRC・MP4 ©day・Vorbis DATE) に月日まであれば、年だけを差し替えて残りは保つ。
/// 変えたら true。
fn set_year(tag: &mut Tag, year: i64) -> bool {
    let date = tag
        .get_string(ItemKey::RecordingDate)
        // 年で始まらない日付 ("17.05.2024" など) は、どこが年か分からないので差し替えない。
        .filter(|d| d.bytes().take(4).all(|b| b.is_ascii_digit()))
        .and_then(|d| d.get(4..))
        .map(|rest| format!("{year}{rest}"));
    // 年だけの項目がある形式はそこへ、無い形式は録音日へ書く。
    let has_year_key = ItemKey::Year.map_key(tag.tag_type()).is_some();
    let mut changed = false;
    // 録音日と年の両方があるファイル (Vorbis の DATE と YEAR) は両方を揃える (取り込みは YEAR を先に見る)。
    if tag.get(ItemKey::Year).is_some() || (date.is_none() && has_year_key) {
        changed |= set_text(tag, ItemKey::Year, &year.to_string());
    }
    if date.is_some() || !has_year_key {
        let date = date.unwrap_or_else(|| year.to_string());
        changed |= set_text(tag, ItemKey::RecordingDate, &date);
    }
    changed
}

/// DB の `location_path` が指す実ファイルへタグを書き戻す。
///
/// パスが無い / 空 / ファイルが存在しない場合は何もしない (= 失敗ではない)。
/// 書き込みを試みて失敗したときだけ `Err` を返す (ログには残してある。呼び出し側は
/// `fileWriteFailed` として利用者へ伝える)。`Ok` は [`write_tags`] と同じ。
///
/// この関数は整理 (フォルダ移動) を一切行わない。移動は整理先ルートが
/// 設定されている場合にのみ [`organize_target`] + [`relocate`] で別途行う。
/// GUI コマンドと HTTP API の双方がこの 1 か所を呼ぶことで、
/// 「整理先未設定だとタグが書き戻されない」差異をなくす (#163)。
pub fn write_tags_to_location(loc: Option<&str>, w: &TagWrite) -> Result<KeyTag, String> {
    let Some(loc) = loc.filter(|l| !l.trim().is_empty() && Path::new(l).exists()) else {
        return Ok(KeyTag::Untouched);
    };
    write_tags(Path::new(loc), w).inspect_err(|e| crate::elog!("write_tags failed for {loc}: {e}"))
}

#[cfg(test)]
mod write_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// 依存を増やさず一意な一時ディレクトリを作る (tempfile クレート不使用)。
    fn unique_tmp_dir() -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("organizer_test_{}_{}", std::process::id(), n));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sanitize_replaces_forbidden_with_underscore() {
        // 実 iTunes は除去ではなく置換。
        assert_eq!(sanitize_component("5/10"), "5_10");
        assert_eq!(sanitize_component("Eutopia / EMOTION"), "Eutopia _ EMOTION");
        assert_eq!(
            sanitize_component(r#"a:b*c?d"e<f>g|h\i"#),
            "a_b_c_d_e_f_g_h_i"
        );
    }

    #[test]
    fn sanitize_handles_trailing_dot() {
        // 末尾の "." 1 個だけを "_" に。
        assert_eq!(sanitize_component("e.p."), "e.p_");
        assert_eq!(sanitize_component("God knows..."), "God knows.._");
        assert_eq!(sanitize_component("normal"), "normal");
    }

    #[test]
    fn sanitize_replaces_dot_only_components() {
        assert_eq!(sanitize_component("."), "_");
        assert_eq!(sanitize_component(".."), "_");
        assert_eq!(sanitize_component("..."), "_");
        assert_eq!(sanitize_component("  ..  "), "_");
        assert_eq!(sanitize_title("."), "_");
        assert_eq!(sanitize_title(".."), "_");
        assert_eq!(sanitize_title("..."), "_");
    }

    #[test]
    fn sanitize_trims_and_falls_back() {
        assert_eq!(sanitize_component("  spaced  "), "spaced");
        assert_eq!(sanitize_component("///"), "___");
        assert_eq!(sanitize_component(""), "_");
        assert_eq!(sanitize_component("   "), "_");
    }

    #[test]
    fn sanitize_reserved_names() {
        assert_eq!(sanitize_component("CON"), "CON_");
        assert_eq!(sanitize_component("nul"), "nul_");
        assert_eq!(sanitize_component("COM1"), "COM1_");
        assert_eq!(sanitize_component("LPT9"), "LPT9_");
        // 予約名でないものはそのまま。
        assert_eq!(sanitize_component("COM0"), "COM0");
        assert_eq!(sanitize_component("CONSOLE"), "CONSOLE");
    }

    #[test]
    fn sanitize_title_keeps_trailing_dot() {
        // ファイル名のタイトルは末尾ドットを保持 (拡張子が続くため)。
        assert_eq!(sanitize_title("God knows..."), "God knows...");
        assert_eq!(sanitize_title("5/10"), "5_10");
        assert_eq!(sanitize_title("  trim me  "), "trim me");
    }

    #[test]
    fn build_file_name_with_track_number() {
        let src = Path::new("/in/whatever.mp3");
        assert_eq!(
            build_file_name(Some("Psychopolis"), Some(1), None, None, src),
            "01 Psychopolis.mp3"
        );
        // 100 以上は自然桁。
        assert_eq!(
            build_file_name(Some("Tart"), Some(103), None, None, src),
            "103 Tart.mp3"
        );
    }

    #[test]
    fn build_file_name_multi_disc() {
        let src = Path::new("/in/x.flac");
        // Disc Number あり & Disc Count != 1 → D-NN プレフィックス。
        assert_eq!(
            build_file_name(Some("雨の日の噴水"), Some(1), Some(1), None, src),
            "1-01 雨の日の噴水.flac"
        );
        assert_eq!(
            build_file_name(Some("Track"), Some(2), Some(2), Some(2), src),
            "2-02 Track.flac"
        );
        // Disc Count==1 はプレフィックスを付けない。
        assert_eq!(
            build_file_name(Some("Track"), Some(5), Some(1), Some(1), src),
            "05 Track.flac"
        );
    }

    #[test]
    fn build_file_name_no_track_number() {
        let src = Path::new("/in/orig.m4a");
        assert_eq!(
            build_file_name(Some("Just A Title"), None, None, None, src),
            "Just A Title.m4a"
        );
        // タイトルが空なら元ファイル名 stem にフォールバック。
        assert_eq!(build_file_name(None, None, None, None, src), "orig.m4a");
        assert_eq!(
            build_file_name(Some("   "), Some(0), None, None, src),
            "orig.m4a"
        );
    }

    fn meta<'a>(
        title: Option<&'a str>,
        artist: Option<&'a str>,
        album_artist: Option<&'a str>,
        album: Option<&'a str>,
        compilation: bool,
        track_number: Option<i64>,
    ) -> TrackMeta<'a> {
        TrackMeta {
            title,
            artist,
            album_artist,
            album,
            compilation,
            track_number,
            disc_number: None,
            disc_count: None,
        }
    }

    #[test]
    fn target_path_prefers_album_artist() {
        let root = Path::new("/lib");
        let src = Path::new("/in/raw.mp3");
        let m = meta(
            Some("Song"),
            Some("Track Artist"),
            Some("Album Artist"),
            Some("My Album"),
            false,
            Some(1),
        );
        let p = target_path(root, &m, src);
        assert_eq!(p, Path::new("/lib/Album Artist/My Album/01 Song.mp3"));
    }

    #[test]
    fn target_path_falls_back_to_artist() {
        let root = Path::new("/lib");
        let src = Path::new("/in/raw.flac");
        let m = meta(
            Some("Tune"),
            Some("Just Artist"),
            None,
            Some("Alb"),
            false,
            None,
        );
        let p = target_path(root, &m, src);
        assert_eq!(p, Path::new("/lib/Just Artist/Alb/Tune.flac"));
    }

    #[test]
    fn target_path_keeps_dot_only_metadata_beneath_root() {
        let root = Path::new("/lib");
        let src = Path::new("/in/raw.flac");
        for artist in [".", ".."] {
            let m = meta(Some(".."), Some(artist), None, Some(".."), false, None);
            let path = target_path(root, &m, src);
            assert_eq!(path, Path::new("/lib/_/_/_.flac"));
            assert!(path.starts_with(root));
        }
    }

    #[test]
    fn target_path_unknown_fallbacks() {
        let root = Path::new("/lib");
        let src = Path::new("/in/x.mp3");
        let m = meta(None, None, None, None, false, None);
        let p = target_path(root, &m, src);
        // タイトル無し → 元 stem "x"。
        assert_eq!(p, Path::new("/lib/Unknown Artist/Unknown Album/x.mp3"));
        // 空文字も Unknown 扱い。
        let m2 = meta(Some("T"), Some(""), Some("  "), Some(""), false, None);
        let p2 = target_path(root, &m2, src);
        assert_eq!(p2, Path::new("/lib/Unknown Artist/Unknown Album/T.mp3"));
    }

    #[test]
    fn target_path_compilation_goes_to_compilations() {
        let root = Path::new("/lib");
        let src = Path::new("/in/x.mp3");
        // Compilation フラグは album_artist より優先される。
        let m = meta(
            Some("Hit"),
            Some("A"),
            Some("Various Artists"),
            Some("Hits"),
            true,
            Some(3),
        );
        let p = target_path(root, &m, src);
        assert_eq!(p, Path::new("/lib/Compilations/Hits/03 Hit.mp3"));
    }

    #[test]
    fn organize_target_is_none_without_root() {
        // #163: 整理先ルート未設定なら「移動しない」。
        // (タグ書き戻しはこの判定とは独立に常に行われる)
        let src = Path::new("/in/x.mp3");
        let m = meta(Some("Song"), Some("A"), None, Some("Alb"), false, Some(1));
        assert_eq!(organize_target(None, &m, src), None);
        assert_eq!(organize_target(Some(""), &m, src), None);
        assert_eq!(organize_target(Some("   "), &m, src), None);
    }

    #[test]
    fn organize_target_matches_target_path_with_root() {
        // ルートが設定されている場合の挙動は target_path と完全に同じ。
        let src = Path::new("/in/x.mp3");
        let m = meta(Some("Song"), Some("A"), None, Some("Alb"), false, Some(1));
        assert_eq!(
            organize_target(Some("/lib"), &m, src),
            Some(PathBuf::from("/lib/A/Alb/01 Song.mp3"))
        );
        // 前後の空白は落として扱う。
        assert_eq!(
            organize_target(Some(" /lib "), &m, src),
            Some(target_path(Path::new("/lib"), &m, src))
        );
    }

    #[test]
    fn effective_initial_key_prefers_user_override() {
        let analysis = crate::models::TrackAnalysis {
            track_id: 1,
            version: 1,
            analyzed_at: String::new(),
            bpm: None,
            key_camelot: Some("8A".into()),
            key_name: Some("A minor".into()),
            key_camelot_user: None,
            key_camelot_file: None,
            energy: None,
            loudness_lufs: None,
            replaygain_db: None,
            vector: Vec::new(),
            peaks: Vec::new(),
        };
        assert_eq!(
            effective_initial_key(None, Some(&analysis)).as_deref(),
            Some("Am")
        );
        assert_eq!(
            effective_initial_key(Some("11A"), Some(&analysis)).as_deref(),
            Some("F#m")
        );
        assert_eq!(
            effective_initial_key(Some("8B"), None).as_deref(),
            Some("C")
        );
        assert_eq!(effective_initial_key(None, None), None);
    }

    #[test]
    fn write_tags_to_location_skips_missing_paths() {
        // パス無し / 空 / 実体無し は「書き込み失敗」ではない。
        let w = TagWrite::default();
        let missing = unique_tmp_dir().join("nope.mp3");
        let missing = missing.to_string_lossy();
        for loc in [None, Some(""), Some("   "), Some(&*missing)] {
            assert_eq!(write_tags_to_location(loc, &w), Ok(KeyTag::Untouched));
        }
    }

    #[test]
    fn relocate_copy_keeps_source() {
        let dir = unique_tmp_dir();
        let src = dir.join("src.txt");
        std::fs::write(&src, b"hello").unwrap();
        let target = dir.join("a/b/dst.txt");
        let dest = relocate(&src, &target, Mode::Copy).unwrap();
        assert_eq!(dest, target);
        assert!(src.exists(), "copy は元を残す");
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
    }

    #[test]
    fn relocate_move_removes_source() {
        let dir = unique_tmp_dir();
        let src = dir.join("src.txt");
        std::fs::write(&src, b"data").unwrap();
        let target = dir.join("artist/album/src.txt");
        let dest = relocate(&src, &target, Mode::Move).unwrap();
        assert_eq!(dest, target);
        assert!(!src.exists(), "move は元を消す");
        assert_eq!(std::fs::read(&dest).unwrap(), b"data");
    }

    #[test]
    fn relocate_resolves_collision() {
        let dir = unique_tmp_dir();
        let src = dir.join("src.mp3");
        std::fs::write(&src, b"new").unwrap();
        // 既に別ファイルがある所へコピー。
        let occupied = dir.join("out/song.mp3");
        std::fs::create_dir_all(occupied.parent().unwrap()).unwrap();
        std::fs::write(&occupied, b"existing").unwrap();
        let dest = relocate(&src, &occupied, Mode::Copy).unwrap();
        assert_eq!(dest, dir.join("out/song (2).mp3"));
        assert_eq!(
            std::fs::read(&occupied).unwrap(),
            b"existing",
            "既存は壊さない"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    }

    #[test]
    fn relocate_same_path_is_noop() {
        let dir = unique_tmp_dir();
        let src = dir.join("same.txt");
        std::fs::write(&src, b"x").unwrap();
        let dest = relocate(&src, &src, Mode::Move).unwrap();
        assert_eq!(dest, src);
        assert!(src.exists());
    }
}
