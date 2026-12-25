//! 音声ファイルのタグ (lofty の [`Tag`]) を読み書きする規則のうち、複数の場所で使うもの。
//!
//! 書き戻し ([`crate::organizer::write_tags`]) は、DB の値を「取り込みならこのファイルから読む値」と比べて、
//! 違う項目だけを書く。読み方が 2 か所に分かれていると、比べた結果がずれて、触っていない項目を書き換えたり、
//! 編集した項目を書き漏らしたりするので、規則はここに 1 つだけ置く。
//!
//! ファイルを開くのは [`read`] / [`read_primary`] / [`read_raw`]、書くのは [`save`] を通す。

use std::collections::HashSet;
use std::error::Error;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Once;

use lofty::aac::AacFile;
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::id3::v2::{Frame, Id3v2Tag, Id3v2TagFlags};
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::WavFile;
use lofty::mp4::{Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OggPictureStorage, OpusFile, SpeexFile, VorbisFile};
use lofty::picture::PictureInformation;
use lofty::probe::Probe;
use lofty::tag::items::popularimeter::{
    set_custom_rating_provider, DefaultRatingProvider, RatingProvider, StarRating,
};
use lofty::tag::{ItemKey, Tag, TagExt, TagItem, TagType};

use crate::analyzer::similarity::{camelot_to_key_name, normalize_key_to_camelot};
use crate::db::tracks::{merge_tag, split_genre_tags};

/// 音声ファイルを開いて、`options` で選んだもの (タグ・長さなど・カバー) を読む。
pub(crate) fn read(path: &Path, options: ParseOptions) -> Result<TaggedFile, String> {
    open(path)?
        .options(options)
        .read()
        .map_err(|e| format!("probe failed: {}", error_chain(&e)))
}

fn open(path: &Path) -> Result<Probe<BufReader<File>>, String> {
    static KEEP_RATINGS: Once = Once::new();
    KEEP_RATINGS.call_once(|| set_custom_rating_provider(KeepRatings));
    Probe::open(path).map_err(|e| format!("open failed: {}", error_chain(&e)))
}

/// 星評価を lofty に解釈させない。
///
/// lofty は評価を星 5 段階に直して読み、その値で書き直すので、MP4 では関係ない編集で値が変わる (90 は 100 に
/// なる)。どの評価も扱えないと答えておけば、元の形のまま残る。
struct KeepRatings;

impl RatingProvider for KeepRatings {
    fn supports_email(&self, _: &str) -> bool {
        false
    }

    fn rate(&self, tag_type: TagType, rating: StarRating) -> u8 {
        DefaultRatingProvider.rate(tag_type, rating)
    }

    fn convert_raw(&self, tag_type: TagType, rating: u8) -> StarRating {
        DefaultRatingProvider.convert_raw(tag_type, rating)
    }
}

/// 書き換えて [`save`] するために、ファイルのプライマリタグを読む。無ければ、その形式の空のタグ。
pub(crate) fn read_primary(path: &Path) -> Result<Tag, String> {
    let mut tagged = read(path, ParseOptions::new())?;
    let tag_type = tagged.primary_tag_type();
    Ok(tagged
        .remove(tag_type)
        .unwrap_or_else(|| Tag::new(tag_type)))
}

/// 主タグを、lofty の汎用の [`Tag`] に直す前の、ファイルに書いてある形で持つ。
pub(crate) enum RawTag {
    Id3v2(Id3v2Tag),
    Vorbis(VorbisComments),
    Mp4(Ilst),
    Other,
}

/// ファイルの主タグを、書いてある形のまま読む。無ければ空。
pub(crate) fn read_raw(path: &Path) -> Result<RawTag, String> {
    fn file<F: AudioFile>(path: &Path, options: ParseOptions) -> Result<F, String> {
        F::read_from(&mut open(path)?.into_inner(), options)
            .map_err(|e| format!("probe failed: {}", error_chain(&e)))
    }
    let options = ParseOptions::new().read_properties(false);
    // 曲番号の "3/12" を分けたり、"03" を数に直したりさせない。
    let as_written = ParseOptions::new()
        .read_properties(false)
        .implicit_conversions(false);
    let id3v2 = |tag: Option<Id3v2Tag>| RawTag::Id3v2(tag.unwrap_or_default());
    Ok(match FileType::from_path(path) {
        Some(FileType::Mpeg) => id3v2(file::<MpegFile>(path, options)?.remove_id3v2()),
        Some(FileType::Wav) => id3v2(file::<WavFile>(path, options)?.remove_id3v2()),
        Some(FileType::Aiff) => id3v2(file::<AiffFile>(path, options)?.remove_id3v2()),
        Some(FileType::Aac) => id3v2(file::<AacFile>(path, options)?.remove_id3v2()),
        Some(FileType::Flac) => {
            let mut flac = file::<FlacFile>(path, as_written)?;
            let mut comments = flac.remove_vorbis_comments().unwrap_or_default();
            // FLAC のカバーはコメントとは別のブロックにあり、コメントを保存すると、コメントが持つものだけが残る。
            for (picture, info) in flac.remove_pictures() {
                comments.set_picture(comments.pictures().len(), picture, info);
            }
            RawTag::Vorbis(comments)
        }
        Some(FileType::Vorbis) => {
            RawTag::Vorbis(file::<VorbisFile>(path, as_written)?.remove_vorbis_comments())
        }
        Some(FileType::Opus) => {
            RawTag::Vorbis(file::<OpusFile>(path, as_written)?.remove_vorbis_comments())
        }
        Some(FileType::Speex) => {
            RawTag::Vorbis(file::<SpeexFile>(path, as_written)?.remove_vorbis_comments())
        }
        Some(FileType::Mp4) => RawTag::Mp4(
            file::<Mp4File>(path, options)?
                .remove_ilst()
                .unwrap_or_default(),
        ),
        _ => RawTag::Other,
    })
}

/// `tag` をファイルに書く。その種類のタグだけを置き換え、ファイルにあるほかの種類 (MP3 の ID3v1・APE、WAV の
/// INFO など) には触らない。ID3v2 と Vorbis コメント (FLAC・Ogg) では、さらに変わった項目だけを書き換え、残りは
/// ファイルに書いてある形のまま残す。
///
/// `TaggedFile` ごと保存しないこと。読めた種類を全部書き直すので、触っていない種類のタグまで変わる (APE の
/// 複数の値が 1 つになる・文字コードが違って読めなかった INFO の項目が消える)。
pub(crate) fn save(tag: &mut Tag, path: &Path) -> Result<(), String> {
    let options = WriteOptions::default();
    let saved = match read_raw(path)? {
        RawTag::Id3v2(raw) => {
            id3v2_with_changes(raw, &read_primary(path)?, tag).save_to_path(path, options)
        }
        RawTag::Vorbis(raw) => {
            comments_with_changes(raw, &read_primary(path)?, tag).save_to_path(path, options)
        }
        RawTag::Mp4(_) | RawTag::Other => {
            prepare_for_save(tag);
            tag.save_to_path(path, options)
        }
    };
    saved.map_err(|e| error_chain(&e))
}

/// `key` の項目が、ファイルの値 `before` と `tag` で違うか。コメントと歌詞は、説明ごとに別の項目とみなす。
fn is_changed(before: &Tag, tag: &Tag, key: ItemKey, description: &str) -> bool {
    // 1 か所に書かれる項目はまとめて比べる。ID3v2 では同じフレームに入るもの、Vorbis では番号と総数 ("3/12")。
    let place = |key: ItemKey| match key.map_key(tag.tag_type()) {
        Some("TRACKTOTAL") => Some("TRACKNUMBER"),
        Some("DISCTOTAL") => Some("DISCNUMBER"),
        place => place,
    };
    let here =
        |item: &&TagItem| place(item.key()) == place(key) && item.description() == description;
    !before.items().filter(here).eq(tag.items().filter(here))
}

/// `tag` のうち、ファイルの値 `before` と違う項目。
fn changed_items(before: &Tag, tag: &Tag) -> Tag {
    let mut changes = Tag::new(tag.tag_type());
    for item in tag.items() {
        if is_changed(before, tag, item.key(), item.description()) {
            changes.push(item.clone());
        }
    }
    prepare_for_save(&mut changes);
    changes
}

/// ファイルにある `raw` に、`before` から `tag` で変わった項目だけを反映する。ほかの項目は元のフレームのまま残す。
///
/// lofty の [`Tag`] を ID3v2 に直したものをそのまま書くと、触っていない項目も変わる。URL や `A1` のような
/// 曲番号は消え、MusicBee の評価は 5 段階に丸められる (lofty が決め打ちで扱うので [`KeepRatings`] が効かない)。
fn id3v2_with_changes(mut raw: Id3v2Tag, before: &Tag, tag: &Tag) -> Id3v2Tag {
    let new_pictures = before.pictures() != tag.pictures();
    raw.set_flags(Id3v2TagFlags::default());
    raw.retain_mut(|frame| {
        // lofty は非同期化や圧縮を解いて読むが、フラグは読んだときのまま書く。残すと、次に読むアプリが生データ
        // (Serato の GEOB など) をもう一度解いて壊す。
        let mut flags = frame.flags();
        flags.unsynchronisation = false;
        if flags.encryption.is_none() {
            flags.compression = false;
            flags.data_length_indicator = None;
        }
        frame.set_flags(flags);
        let (name, description) = match frame {
            Frame::Picture(_) => return !new_pictures,
            // 自由な名前の項目は、フレームの種類ではなく説明が項目の名前。
            Frame::UserText(f) => (&*f.description, ""),
            Frame::UserUrl(f) => (&*f.description, ""),
            Frame::Comment(f) => ("COMM", &*f.description),
            Frame::UnsynchronizedText(f) => ("USLT", &*f.description),
            f => (f.id_str(), ""),
        };
        !ItemKey::from_key(TagType::Id3v2, name)
            .is_some_and(|key| is_changed(before, tag, key, description))
    });
    for frame in Id3v2Tag::from(changed_items(before, tag)) {
        raw.insert(frame);
    }
    if new_pictures {
        for picture in tag.pictures() {
            raw.insert_picture(picture.clone());
        }
    }
    raw
}

/// [`id3v2_with_changes`] の Vorbis コメント版。変わっていない項目は、名前も値も書いてあるとおりに残す。
///
/// lofty の [`Tag`] をそのまま書くと、別名は 1 つの名前にそろえられる。VirtualDJ や Engine DJ が読む `KEY` は
/// `INITIALKEY` になり、`3/12` は 2 つに分かれる。
///
/// 変わった項目は標準の名前だけで書く。ただしキーは、ファイルに `KEY` があればそちらにも同じ値を書く。読む名前が
/// アプリによって違い、`INITIALKEY` だけにすると、`KEY` を読むアプリからキーが消える。
fn comments_with_changes(mut raw: VorbisComments, before: &Tag, tag: &Tag) -> VorbisComments {
    // 変わった項目は、別名で書いてあるものも消す (`remove` は大文字と小文字を区別するので、書いてある名前で)。
    let old: Vec<String> = raw
        .items()
        .filter(|(name, _)| {
            ItemKey::from_key(TagType::VorbisComments, name)
                .is_some_and(|key| is_changed(before, tag, key, ""))
        })
        .map(|(name, _)| name.to_string())
        .collect();
    for name in &old {
        let _ = raw.remove(name);
    }
    let key_alias = old.iter().find(|name| name.eq_ignore_ascii_case("KEY"));
    for item in changed_items(before, tag).items() {
        let name = item.key().map_key(TagType::VorbisComments);
        if let (Some(name), Some(value)) = (name, item.value().text()) {
            raw.push(name.to_string(), value.to_string());
            if let Some(alias) = key_alias.filter(|_| item.key() == ItemKey::InitialKey) {
                raw.push(alias.clone(), value.to_string());
            }
        }
    }
    if before.pictures() != tag.pictures() {
        raw.remove_pictures();
        for picture in tag.pictures() {
            let info = PictureInformation::from_picture(picture).unwrap_or_default();
            raw.set_picture(raw.pictures().len(), picture.clone(), info);
        }
    }
    raw
}

/// これから書く項目 (変わった項目・別のファイルから写す項目・MP4 では全部) のうち、そのまま書くと lofty の都合で
/// 変わってしまうものを直す。
fn prepare_for_save(tag: &mut Tag) {
    // 同じ意味の別名 (Picard は TRACKTOTAL と TOTALTRACKS の両方を書く。ALBUMARTIST と ALBUM ARTIST も同じ) は
    // 1 つの名前で読まれ、そのまま書くと同じ値が 2 つ並ぶ。値も言語も説明も同じ項目は 1 つにする。
    let mut seen = HashSet::new();
    tag.retain(|item| seen.insert(item.clone()));
    // ID3v2 と MP4 では、"1" と "true" 以外で立っているフラグ ("True" など) は書かれずに消える。
    if read_compilation(tag) {
        tag.insert_text(ItemKey::FlagCompilation, "1".to_string());
    }
}

/// エラーを原因までつなげた 1 行にする。lofty のエラーは入れ子で、外側だけでは「Mpeg のファイルを読めない」と
/// しか分からない。
pub(crate) fn error_chain(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

/// ジャンルを読む。空でない値が 1 つだけなら、その値のまま。2 つ以上あれば [`joined_genres`]。
pub(crate) fn read_genre(tag: &Tag) -> Option<String> {
    joined_genres(tag).or_else(|| genre_values(tag).next().map(str::to_string))
}

/// 空でない値が 2 つ以上あるときだけ、全部を 1 つのジャンル (空白区切りのタグ集合。docs/genre/design.md §1) に
/// まとめて返す。重複は値ごとではなくタグごとに除く (`House` と `Deep House` → `House Deep`)。
pub(crate) fn joined_genres(tag: &Tag) -> Option<String> {
    genre_values(tag).nth(1)?;
    let joined = genre_values(tag)
        .flat_map(split_genre_tags)
        .fold(String::new(), |all, t| merge_tag(&all, t));
    Some(joined).filter(|g| !g.is_empty())
}

fn genre_values(tag: &Tag) -> impl Iterator<Item = &str> {
    tag.get_strings(ItemKey::Genre)
        .filter(|v| !v.trim().is_empty())
}

/// コンピレーションのフラグを読む (ID3 TCMP・MP4 cpil・Vorbis COMPILATION)。無ければ false。
pub(crate) fn read_compilation(tag: &Tag) -> bool {
    tag.get_string(ItemKey::FlagCompilation).is_some_and(|v| {
        let v = v.trim();
        ["1", "true", "yes"]
            .iter()
            .any(|on| v.eq_ignore_ascii_case(on))
    })
}

/// 年を読む。年だけの項目 (Vorbis の YEAR など) を先に見て、無ければ録音日 (ID3 TDRC・MP4 ©day・Vorbis DATE) の
/// 先頭 4 桁を使う。4 桁の数字で始まらない値は無視する。
pub(crate) fn read_year(tag: &Tag) -> Option<i64> {
    let value = tag
        .get_string(ItemKey::Year)
        .or_else(|| tag.get_string(ItemKey::RecordingDate))?;
    let digits = value.trim_start().get(..4)?;
    digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| digits.parse().ok())?
}

/// BPM タグの値。"128" / "128.00" の両方を許容し、四捨五入して正の整数のみ採用する。
pub(crate) fn parse_bpm(value: &str) -> Option<i64> {
    let bpm = value.trim().parse::<f64>().ok()?.round() as i64;
    (bpm > 0).then_some(bpm)
}

/// キーの項目 (ID3 TKEY・MP4 initialkey・Vorbis INITIALKEY / KEY) の値を全部返す。前後の空白は落とし、空の値は除く。
pub(crate) fn key_values(tag: &Tag) -> impl Iterator<Item = &str> {
    tag.get_strings(ItemKey::InitialKey)
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// キーを読む (Camelot)。値が複数あれば、解釈できる 1 つ目。
pub(crate) fn read_key(tag: &Tag) -> Option<String> {
    key_values(tag).find_map(parse_key)
}

/// タグに書いてあるキーを Camelot の正規形にする (`Cm` → `5A`)。Camelot (`8A` / `08a`)・Open Key (`1m` / `1d`)・
/// 音楽表記 (`Am` / `A minor` / `Amin`) を読む。それ以外 (`8A/9A`・無調の `o` など) は None。
pub(crate) fn parse_key(value: &str) -> Option<String> {
    // 音楽表記は先にそろえる。検索用の変換は大文字と小文字を区別しないので、長調の `CM` を短調と読む。
    let text = key_name_to_initial_key(value);
    normalize_key_to_camelot(text.as_deref().unwrap_or(value))
}

/// 同じキーか。表記の違い (`8A` と `Am`、`Abm` と `G#m`) は問わない。どちらかが解釈できなければ、文字で比べる。
pub(crate) fn same_key(a: &str, b: &str) -> bool {
    match (parse_key(a), parse_key(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a.trim() == b.trim(),
    }
}

/// Camelot のキーを、ファイルに書く音楽表記にする (`8A` → `Am`、`1A` → `G#m`)。解釈できなければ None。
pub(crate) fn key_text(camelot: &str) -> Option<String> {
    camelot_to_key_name(camelot)
        .as_deref()
        .and_then(key_name_to_initial_key)
}

/// 解析結果の `key_name` ("A minor" / "F# major") を、DJ ソフトが読む
/// `InitialKey` の表記 ("Am" / "F#") へ変換する。解釈できなければ `None`。
/// 空白の無い "Amin" / "Cmaj" も受ける (ほかのアプリがタグに書く表記)。
///
/// rekordbox / Serato / Traktor は TKEY 等に入る **音楽表記** を読む。
/// Camelot ("8A") はそのまま書いても解釈されないため、この関数は
/// 音名で始まらない入力 (Camelot を含む) を `None` として弾く。
pub(crate) fn key_name_to_initial_key(key_name: &str) -> Option<String> {
    let mut chars = key_name.trim().chars();
    // 1 文字目は音名 A..G のみ。数字始まり (Camelot "8A") はここで弾かれる。
    let letter = chars.next()?.to_ascii_uppercase();
    if !('A'..='G').contains(&letter) {
        return None;
    }
    // 変化記号 (# / b、ユニコードの ♯ / ♭ も受ける)。
    let rest = chars.as_str();
    let (accidental, quality) = if let Some(rest) = rest.strip_prefix(['#', '\u{266f}']) {
        ("#", rest)
    } else if let Some(rest) = rest.strip_prefix(['b', '\u{266d}']) {
        ("b", rest)
    } else {
        ("", rest)
    };
    let minor = match quality.trim_start() {
        "" | "M" => false,
        "m" => true,
        quality => match quality.to_ascii_lowercase().as_str() {
            "minor" | "min" => true,
            "major" | "maj" => false,
            _ => return None,
        },
    };
    Some(format!(
        "{letter}{accidental}{}",
        if minor { "m" } else { "" }
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use lofty::tag::ItemValue;
    use std::path::PathBuf;

    /// 形式ごとの短い音声ファイルを `dir` に作る。WAV・MP3・FLAC・Ogg・M4A・AIFF の順 (WAV・MP3・AIFF は ID3v2、
    /// FLAC と Ogg は Vorbis コメント、M4A は MP4)。
    pub(crate) fn sample_files(dir: &Path) -> Vec<PathBuf> {
        let wav = dir.join("tone.wav");
        crate::library_match::replace::tests::write_wav(&wav, 1);
        let mut files = vec![wav];
        for (name, bytes) in [
            (
                "tone.mp3",
                &include_bytes!("../analyzer/testdata/tone.mp3")[..],
            ),
            (
                "tone.flac",
                include_bytes!("../analyzer/testdata/tone.flac"),
            ),
            ("tone.ogg", include_bytes!("../analyzer/testdata/tone.ogg")),
            ("tone.m4a", include_bytes!("../analyzer/testdata/tone.m4a")),
        ] {
            std::fs::write(dir.join(name), bytes).unwrap();
            files.push(dir.join(name));
        }
        files.push(dir.join("tone.aiff"));
        std::fs::write(&files[5], silent_aiff()).unwrap();
        files
    }

    /// 0.1 秒の無音の AIFF (8 kHz・モノラル・16 ビット)。
    fn silent_aiff() -> Vec<u8> {
        let chunk = |id: &[u8; 4], body: &[u8]| {
            [&id[..], &(body.len() as u32).to_be_bytes(), body].concat()
        };
        // チャンネル数・フレーム数・ビット数・サンプリング周波数 (80 ビットの浮動小数点数)。
        let format = b"\0\x01\0\0\x03\x20\0\x10\x40\x0b\xfa\0\0\0\0\0\0\0";
        let sound = chunk(b"SSND", &[0; 8 + 1600]);
        chunk(
            b"FORM",
            &[&b"AIFF"[..], &chunk(b"COMM", format), &sound].concat(),
        )
    }

    /// ファイルのタグに項目を足す (同じ名前を並べれば複数の値になる)。
    pub(crate) fn add_items(path: &Path, items: &[(ItemKey, &str)]) {
        let mut tag = read_primary(path).unwrap();
        for (key, value) in items {
            assert!(tag.push(TagItem::new(*key, ItemValue::Text(value.to_string()))));
        }
        save(&mut tag, path).unwrap();
    }

    /// ファイルのキーのタグを `keys` だけにする (無ければ消す)。
    pub(crate) fn set_keys(path: &Path, keys: &[&str]) {
        let mut tag = read_primary(path).unwrap();
        tag.remove_key(ItemKey::InitialKey);
        save(&mut tag, path).unwrap();
        let items: Vec<_> = keys.iter().map(|k| (ItemKey::InitialKey, *k)).collect();
        add_items(path, &items);
        assert_eq!(values(path, ItemKey::InitialKey), keys, "前提: {path:?}");
    }

    /// ファイルのタグにある `key` の値を全部返す。
    pub(crate) fn values(path: &Path, key: ItemKey) -> Vec<String> {
        let tag = read_primary(path).unwrap();
        tag.get_strings(key).map(str::to_string).collect()
    }

    /// ファイルのタグの全項目。lofty が ID3v2 に足す項目の並びは毎回違うので、名前順にそろえる (同じ名前の値の
    /// 並びは保つ)。
    pub(crate) fn all_items(path: &Path) -> Vec<TagItem> {
        let mut items: Vec<TagItem> = read_primary(path).unwrap().items().cloned().collect();
        items.sort_by_key(|i| (format!("{:?}", i.key()), i.description().to_string()));
        items
    }

    fn tag_with(tag_type: TagType, items: &[(ItemKey, &str)]) -> Tag {
        let mut tag = Tag::new(tag_type);
        for (key, value) in items {
            assert!(tag.push(TagItem::new(*key, ItemValue::Text(value.to_string()))));
        }
        tag
    }

    fn genres(tag_type: TagType, values: &[&str]) -> Tag {
        let items: Vec<_> = values.iter().map(|v| (ItemKey::Genre, *v)).collect();
        tag_with(tag_type, &items)
    }

    /// 空でない値が 1 つだけなら変えない。2 つ以上なら、タグごとに重複を除いてつなぐ。
    #[test]
    fn genres_are_joined_per_tag_and_a_single_value_is_kept_as_is() {
        for (values, expected) in [
            (&[][..], None),
            (&["  "], None),
            (&["House"], Some("House")),
            (&["Deep  House; Techno"], Some("Deep  House; Techno")),
            (&["", " House "], Some(" House ")),
            (&["House", "Techno"], Some("House Techno")),
            (&["House", "house"], Some("House")),
            (
                &["House", "house", "Deep House", "", "Techno"],
                Some("House Deep Techno"),
            ),
            (&["R&B/Soul", " Hip-Hop;Rap "], Some("R&B/Soul Hip-Hop Rap")),
        ] {
            for tag_type in [TagType::Id3v2, TagType::VorbisComments, TagType::Mp4Ilst] {
                let tag = genres(tag_type, values);
                assert_eq!(read_genre(&tag).as_deref(), expected, "{values:?}");
            }
        }
        // 取り込み済みの曲の読み直しは、値が 2 つ以上あるかも見る。
        for (values, expected) in [
            (&["House"][..], None),
            (&["House", " "], None),
            (&["House", "house"], Some("House")),
            (&["House", "Techno"], Some("House Techno")),
        ] {
            let tag = genres(TagType::VorbisComments, values);
            assert_eq!(joined_genres(&tag).as_deref(), expected, "{values:?}");
        }
    }

    #[test]
    fn compilation_flag_values() {
        for (value, expected) in [
            ("1", true),
            (" 1 ", true),
            ("true", true),
            ("True", true),
            ("YES", true),
            ("0", false),
            ("", false),
            ("no", false),
            ("2", false),
        ] {
            let tag = tag_with(
                TagType::VorbisComments,
                &[(ItemKey::FlagCompilation, value)],
            );
            assert_eq!(read_compilation(&tag), expected, "{value:?}");
        }
        assert!(!read_compilation(&Tag::new(TagType::Id3v2)));
    }

    #[test]
    fn bpm_is_rounded_to_a_positive_integer() {
        for (value, expected) in [
            ("128", Some(128)),
            (" 128.00 ", Some(128)),
            ("128.50", Some(129)),
            ("127.49", Some(127)),
            ("0", None),
            ("-3", None),
            ("fast", None),
            ("", None),
        ] {
            assert_eq!(parse_bpm(value), expected, "{value:?}");
        }
    }

    /// 保存の前に 1 つにするのは、値・言語・説明まで同じ項目だけ。
    #[test]
    fn only_exact_duplicates_are_merged_before_saving() {
        let mut tag = tag_with(
            TagType::Id3v2,
            &[
                (ItemKey::AlbumArtist, "VA"),
                (ItemKey::AlbumArtist, "Label"),
                (ItemKey::AlbumArtist, "VA"),
                (ItemKey::TrackArtist, "VA"),
            ],
        );
        for (lang, description) in [
            (*b"eng", ""),
            (*b"eng", ""),
            (*b"jpn", ""),
            (*b"eng", "Note"),
        ] {
            let mut item = TagItem::new(ItemKey::Comment, ItemValue::Text("memo".into()));
            item.set_lang(lang);
            item.set_description(description.to_string());
            assert!(tag.push(item));
        }
        prepare_for_save(&mut tag);
        let left = |key| tag.get_strings(key).collect::<Vec<_>>();
        assert_eq!(left(ItemKey::AlbumArtist), ["VA", "Label"]);
        assert_eq!(left(ItemKey::TrackArtist), ["VA"]);
        assert_eq!(left(ItemKey::Comment).len(), 3);
    }

    /// 読めない理由をエラーに残す (取り込みの失敗として利用者に見せる)。
    #[test]
    fn a_broken_id3_frame_is_named_in_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("broken.mp3");
        // UTF-8 と宣言した曲名のフレームに、UTF-8 ではないバイト列が入った ID3v2.4 タグ。
        let mut bytes = b"ID3\x04\0\0\0\0\0\x0eTIT2\0\0\0\x04\0\0\x03\xff\xfe\xfa".to_vec();
        bytes.extend_from_slice(include_bytes!("../analyzer/testdata/tone.mp3"));
        std::fs::write(&file, bytes).unwrap();

        let error = read(&file, ParseOptions::new()).err().unwrap();
        assert!(error.starts_with("probe failed: failed to parse Mpeg file: "));
        assert!(error.contains("TIT2") && error.contains("UTF-8"), "{error}");
        let missing = read(&dir.path().join("missing.mp3"), ParseOptions::new());
        assert!(missing.err().unwrap().contains("os error 2"));
    }

    /// 内側のエラーの文が外側にもう入っていれば、繰り返さない。
    #[test]
    fn error_chain_does_not_repeat_a_cause() {
        #[derive(Debug, thiserror::Error)]
        #[error("inner")]
        struct Inner;
        #[derive(Debug, thiserror::Error)]
        #[error("middle: inner")]
        struct Middle(#[source] Inner);
        #[derive(Debug, thiserror::Error)]
        #[error("outer")]
        struct Outer(#[source] Middle);
        assert_eq!(error_chain(&Outer(Middle(Inner))), "outer: middle: inner");
    }

    #[test]
    fn key_name_to_initial_key_converts_analyzer_output() {
        // analyzer/features.rs の key_name は "<音名> <minor|major>" 形式。
        assert_eq!(key_name_to_initial_key("A minor").as_deref(), Some("Am"));
        assert_eq!(key_name_to_initial_key("C major").as_deref(), Some("C"));
        assert_eq!(key_name_to_initial_key("F# minor").as_deref(), Some("F#m"));
        assert_eq!(key_name_to_initial_key("D# major").as_deref(), Some("D#"));
        assert_eq!(key_name_to_initial_key(" G  minor ").as_deref(), Some("Gm"));
        // フラット表記も受ける。
        assert_eq!(key_name_to_initial_key("Bb minor").as_deref(), Some("Bbm"));
    }

    #[test]
    fn key_name_to_initial_key_accepts_compact_forms() {
        assert_eq!(key_name_to_initial_key("Am").as_deref(), Some("Am"));
        assert_eq!(key_name_to_initial_key("am").as_deref(), Some("Am"));
        assert_eq!(key_name_to_initial_key("C").as_deref(), Some("C"));
        assert_eq!(key_name_to_initial_key("f#m").as_deref(), Some("F#m"));
        assert_eq!(key_name_to_initial_key("Bb").as_deref(), Some("Bb"));
        assert_eq!(key_name_to_initial_key("Amin").as_deref(), Some("Am"));
        assert_eq!(key_name_to_initial_key("Cmaj").as_deref(), Some("C"));
        assert_eq!(key_name_to_initial_key("F#minor").as_deref(), Some("F#m"));
        assert_eq!(key_name_to_initial_key("CM").as_deref(), Some("C"));
    }

    #[test]
    fn key_name_to_initial_key_rejects_camelot_and_garbage() {
        // Camelot は DJ ソフトが InitialKey として解釈しないので弾く。
        assert_eq!(key_name_to_initial_key("8A"), None);
        assert_eq!(key_name_to_initial_key("12B"), None);
        assert_eq!(key_name_to_initial_key(""), None);
        assert_eq!(key_name_to_initial_key("   "), None);
        assert_eq!(key_name_to_initial_key("Unknown"), None);
        assert_eq!(key_name_to_initial_key("H minor"), None);
        assert_eq!(key_name_to_initial_key("A dorian"), None);
        assert_eq!(key_name_to_initial_key("A minor ish"), None);
    }

    /// 24 のキー全部に書く表記があり、読み直すと同じキーになる。
    #[test]
    fn every_camelot_key_has_a_text_to_write() {
        for (camelot, text) in [
            ("8A", "Am"),
            ("8B", "C"),
            ("1A", "G#m"),
            ("6B", "A#"),
            ("11A", "F#m"),
        ] {
            assert_eq!(key_text(camelot).as_deref(), Some(text));
        }
        for n in 1..=12 {
            for side in ["A", "B"] {
                let camelot = format!("{n}{side}");
                let text = key_text(&camelot).unwrap();
                assert_eq!(parse_key(&text), Some(camelot), "{text}");
            }
        }
        assert_eq!(key_text("13A"), None);
    }

    /// タグに使われる表記は、どれも同じ Camelot のキーになる。
    #[test]
    fn keys_are_read_in_every_common_notation() {
        for (values, camelot) in [
            (&["8A", "8a", "08A", " 08a ", "1m"][..], "8A"),
            (&["8B", "08b", "1d", "1D"], "8B"),
            (&["12A", "5m"], "12A"),
            (
                &[
                    "Am", "am", "A m", "Amin", "AMin", "A min", "A minor", "A Minor", "AMINOR",
                ],
                "8A",
            ),
            // `M` は長調。
            (
                &["C", "CM", "C M", "Cmaj", "CMaj", "C major", "C Major"],
                "8B",
            ),
            (&["AM"], "11B"),
            (&["F#m", "F♯m", "Gbm", "F#minor", "F♯ minor"], "11A"),
            (&["Abm", "A♭m", "A♭ minor", "G#m", "Abmin"], "1A"),
            (&["Db", "D♭", "C#", "DbM", "Dbmaj"], "3B"),
            (&["Bb", "A#", "Bb major"], "6B"),
        ] {
            for value in values {
                assert_eq!(parse_key(value).as_deref(), Some(camelot), "{value:?}");
            }
        }
    }

    /// キーではない値と、2 つのキーが書いてある値は解釈しない。
    #[test]
    fn values_that_are_not_one_key_are_not_read() {
        for value in [
            "",
            "  ",
            "o",
            "All",
            "H",
            "Hm",
            "Unknown",
            "0A",
            "13A",
            "0m",
            "13d",
            "8",
            "8C",
            "8A/9A",
            "8A 9A",
            "Am/C",
            "A dorian",
            "A minor ish",
            "8A♭",
            "ハ長調",
        ] {
            assert_eq!(parse_key(value), None, "{value:?}");
        }
    }

    /// 表記の違いは同じキーとみなす。解釈できない値は、前後の空白を除いた文字で比べる。
    #[test]
    fn same_key_ignores_the_notation() {
        for (a, b, same) in [
            ("8A", "Am", true),
            ("Abm", "G#m", true),
            ("1m", "Am", true),
            ("Am", "A", false),
            ("8A", "8B", false),
            ("8A/9A", " 8A/9A ", true),
            ("8A/9A", "8A", false),
        ] {
            assert_eq!(same_key(a, b), same, "{a:?} {b:?}");
            assert_eq!(same_key(b, a), same, "{b:?} {a:?}");
        }
    }

    /// 値が複数あれば、解釈できる 1 つ目を読む。Vorbis コメントでは、別名の `KEY` も読む。
    #[test]
    fn the_first_readable_key_is_used() {
        for tag_type in [TagType::Id3v2, TagType::VorbisComments, TagType::Mp4Ilst] {
            for (written, values, key) in [
                (&[][..], &[][..], None),
                (&["5A"], &["5A"], Some("5A")),
                (&["Cm", "8B"], &["Cm", "8B"], Some("5A")),
                (
                    &["", " 8A/9A ", " Cm", "8B"],
                    &["8A/9A", "Cm", "8B"],
                    Some("5A"),
                ),
                (&["o", " "], &["o"], None),
            ] {
                let items: Vec<_> = written.iter().map(|v| (ItemKey::InitialKey, *v)).collect();
                let tag = tag_with(tag_type, &items);
                assert_eq!(key_values(&tag).collect::<Vec<_>>(), values, "{written:?}");
                assert_eq!(read_key(&tag).as_deref(), key, "{written:?}");
            }
        }
        for name in ["INITIALKEY", "initialkey", "KEY", "Key"] {
            let mut comments = VorbisComments::default();
            comments.push(name.to_string(), "5A".to_string());
            assert_eq!(read_key(&comments.into()).as_deref(), Some("5A"), "{name}");
        }
    }
}
