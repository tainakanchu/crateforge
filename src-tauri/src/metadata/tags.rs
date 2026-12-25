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
use lofty::mp4::{Atom, AtomData, AtomIdent, DataType, Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OggPictureStorage, OpusFile, SpeexFile, VorbisFile};
use lofty::picture::PictureInformation;
use lofty::probe::Probe;
use lofty::tag::items::popularimeter::{
    set_custom_rating_provider, DefaultRatingProvider, RatingProvider, StarRating,
};
use lofty::tag::{ItemKey, Tag, TagExt, TagItem, TagType};

use crate::db::tracks::{merge_tag, split_genre_tags};

/// 音声ファイルを開いて、`options` で選んだもの (タグ・長さなど・カバー) を読む。
pub(crate) fn read(path: &Path, options: ParseOptions) -> Result<TaggedFile, String> {
    read_with_integer_bpm(path, options).map(|(file, _)| file)
}

/// [`read`] と同じものと、M4A に整数で書いてある BPM。整数の BPM は、v0.27.0 までの取り込みが読んでいなかった。
pub(crate) fn read_with_integer_bpm(
    path: &Path,
    options: ParseOptions,
) -> Result<(TaggedFile, Option<i64>), String> {
    if FileType::from_path(path) == Some(FileType::Mp4) {
        let mut mp4 = read_as::<Mp4File>(path, options)?;
        let bpm = mp4.ilst_mut().and_then(tempo_to_text);
        return Ok((mp4.into(), bpm));
    }
    let file = open(path)?
        .options(options)
        .read()
        .map_err(|e| format!("probe failed: {}", error_chain(&e)))?;
    Ok((file, None))
}

/// 形式が分かっているファイルを、その形式の型で読む。
fn read_as<F: AudioFile>(path: &Path, options: ParseOptions) -> Result<F, String> {
    F::read_from(&mut open(path)?.into_inner(), options)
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
    let options = ParseOptions::new().read_properties(false);
    // 曲番号の "3/12" を分けたり、"03" を数に直したりさせない。
    let as_written = ParseOptions::new()
        .read_properties(false)
        .implicit_conversions(false);
    let id3v2 = |tag: Option<Id3v2Tag>| RawTag::Id3v2(tag.unwrap_or_default());
    Ok(match FileType::from_path(path) {
        Some(FileType::Mpeg) => id3v2(read_as::<MpegFile>(path, options)?.remove_id3v2()),
        Some(FileType::Wav) => id3v2(read_as::<WavFile>(path, options)?.remove_id3v2()),
        Some(FileType::Aiff) => id3v2(read_as::<AiffFile>(path, options)?.remove_id3v2()),
        Some(FileType::Aac) => id3v2(read_as::<AacFile>(path, options)?.remove_id3v2()),
        Some(FileType::Flac) => {
            let mut flac = read_as::<FlacFile>(path, as_written)?;
            let mut comments = flac.remove_vorbis_comments().unwrap_or_default();
            // FLAC のカバーはコメントとは別のブロックにあり、コメントを保存すると、コメントが持つものだけが残る。
            for (picture, info) in flac.remove_pictures() {
                comments.set_picture(comments.pictures().len(), picture, info);
            }
            RawTag::Vorbis(comments)
        }
        Some(FileType::Vorbis) => {
            RawTag::Vorbis(read_as::<VorbisFile>(path, as_written)?.remove_vorbis_comments())
        }
        Some(FileType::Opus) => {
            RawTag::Vorbis(read_as::<OpusFile>(path, as_written)?.remove_vorbis_comments())
        }
        Some(FileType::Speex) => {
            RawTag::Vorbis(read_as::<SpeexFile>(path, as_written)?.remove_vorbis_comments())
        }
        Some(FileType::Mp4) => RawTag::Mp4(
            read_as::<Mp4File>(path, options)?
                .remove_ilst()
                .unwrap_or_default(),
        ),
        _ => RawTag::Other,
    })
}

/// `tag` をファイルに書く。その種類のタグだけを置き換え、ファイルにあるほかの種類 (MP3 の ID3v1・APE、WAV の
/// INFO など) には触らない。ID3v2 と Vorbis コメント (FLAC・Ogg) では、さらに変わった項目だけを書き換え、残りは
/// ファイルに書いてある形のまま残す。MP4 では、BPM を整数で書く ([`ilst_with_integer_tempo`])。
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
        RawTag::Mp4(_) => {
            prepare_for_save(tag);
            ilst_with_integer_tempo(tag).save_to_path(path, options)
        }
        RawTag::Other => {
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
    for item in changed_items(before, tag).items() {
        let name = item.key().map_key(TagType::VorbisComments);
        if let (Some(name), Some(value)) = (name, item.value().text()) {
            raw.push(name.to_string(), value.to_string());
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

/// MP4 の BPM の atom。
const TEMPO: AtomIdent = AtomIdent::Fourcc(*b"tmpo");

/// 整数で書いてある BPM。0 は未設定。
fn integer_tempo(ilst: &Ilst) -> Option<i64> {
    ilst.into_iter()
        .filter(|atom| *atom.ident() == TEMPO)
        .flat_map(Atom::data)
        .filter_map(|data| match data {
            AtomData::SignedInteger(n) => Some(i64::from(*n)),
            AtomData::UnsignedInteger(n) => Some(i64::from(*n)),
            // データ型の書かれていない 2 バイトも、ほかのアプリは整数として読む。
            AtomData::Unknown {
                code: DataType::Reserved,
                data,
            } => {
                let bytes = <[u8; 2]>::try_from(&data[..]).ok()?;
                Some(i64::from(u16::from_be_bytes(bytes)))
            }
            _ => None,
        })
        .find(|&bpm| bpm > 0)
}

/// 整数の BPM を文字列に直し、その値を返す。lofty が汎用の [`Tag`] の項目 ([`ItemKey::IntegerBpm`]) にするのは、
/// 文字列の BPM だけ。
///
/// 両方あれば整数を使う。ほかのアプリが読むのも整数で、文字列は v0.27.0 までの版がタグの書き戻しで後ろに足したもの
/// (BPM を編集していない曲なら、解析値が入っている)。
fn tempo_to_text(ilst: &mut Ilst) -> Option<i64> {
    let bpm = integer_tempo(ilst)?;
    ilst.replace_atom(Atom::new(TEMPO, AtomData::UTF8(bpm.to_string())));
    Some(bpm)
}

/// `tag` を MP4 の形に直す。lofty は BPM を文字列で書く (ほかのアプリは読めないか、違う数に読む) ので、整数の
/// `tmpo` 1 つにする。以前の版が文字列で書いた BPM は、値が同じでもここで整数になる。
fn ilst_with_integer_tempo(tag: &Tag) -> Ilst {
    let mut ilst = Ilst::from(tag.clone());
    let Some(text) = tag.get_string(ItemKey::IntegerBpm) else {
        return ilst;
    };
    let _ = ilst.remove(&TEMPO);
    if let Some(bpm) = parse_bpm(text) {
        // iTunes と同じ 2 バイトで書く。lofty の `SignedInteger` は 4 バイトになり、先頭の 2 バイトを見る TagLib では
        // 0 と読まれる。
        let bpm = i16::try_from(bpm).unwrap_or(i16::MAX);
        let data = AtomData::Unknown {
            code: DataType::BeSignedInteger,
            data: bpm.to_be_bytes().to_vec(),
        };
        ilst.insert(Atom::new(TEMPO, data));
    }
    ilst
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

/// BPM を読む (ID3 TBPM・MP4 tmpo・Vorbis BPM)。MP4 に tmpo が無ければ、小数も入る
/// `----:com.apple.iTunes:BPM` を見る。
pub(crate) fn read_bpm(tag: &Tag) -> Option<i64> {
    [ItemKey::IntegerBpm, ItemKey::Bpm]
        .into_iter()
        .find_map(|key| tag.get_string(key).and_then(parse_bpm))
}

/// BPM を書く項目の名前。lofty は、その形式に無い名前の項目を黙って捨てる。
pub(crate) fn bpm_key(tag_type: TagType) -> ItemKey {
    match tag_type {
        TagType::VorbisComments => ItemKey::Bpm,
        // ID3v2 の TBPM と MP4 の tmpo は整数。
        _ => ItemKey::IntegerBpm,
    }
}

/// BPM タグの値。"128" / "128.00" の両方を許容し、四捨五入して正の整数のみ採用する。
pub(crate) fn parse_bpm(value: &str) -> Option<i64> {
    let bpm = value.trim().parse::<f64>().ok()?.round() as i64;
    (bpm > 0).then_some(bpm)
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

    /// M4A の `tmpo` を、データ型 `code` の `data` 1 つにする (ほかの項目は残す)。
    pub(crate) fn write_tempo(path: &Path, code: DataType, data: &[u8]) {
        let Ok(RawTag::Mp4(mut ilst)) = read_raw(path) else {
            panic!("M4A ではない: {path:?}");
        };
        let data = data.to_vec();
        ilst.replace_atom(Atom::new(TEMPO, AtomData::Unknown { code, data }));
        ilst.save_to_path(path, WriteOptions::default()).unwrap();
    }

    /// v0.27.0 までの版と同じ書き方で M4A の BPM を書く: 整数の `tmpo` はそのままで、文字列の `tmpo` が後ろに増える。
    pub(crate) fn write_bpm_like_older_versions(path: &Path, bpm: &str) {
        let mut tagged = lofty::read_from_path(path).unwrap();
        let tag = tagged.primary_tag_mut().unwrap();
        assert!(tag.insert_text(ItemKey::IntegerBpm, bpm.to_string()));
        tag.save_to_path(path, WriteOptions::default()).unwrap();
    }

    /// M4A に書いてある `tmpo` の (データ型, 中身) の一覧。lofty は整数の長さを区別しないので、バイト列から読む。
    pub(crate) fn tempo_data(path: &Path) -> Vec<(u32, Vec<u8>)> {
        let file = std::fs::read(path).unwrap();
        let number = |at: usize| u32::from_be_bytes(file[at..at + 4].try_into().unwrap());
        let mut found = Vec::new();
        for start in 0..file.len() - 8 {
            if &file[start + 4..start + 8] != b"tmpo" {
                continue;
            }
            let end = start + number(start) as usize;
            let mut at = start + 8;
            while at < end {
                // 長さ・"data"・データ型・言語・中身。
                let size = number(at) as usize;
                found.push((number(at + 8), file[at + 16..at + size].to_vec()));
                at += size;
            }
        }
        found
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

    /// M4A の BPM は、整数 (0 は未設定)・文字列・小数の項目の順に見る。
    #[test]
    fn the_bpm_of_an_m4a_can_be_an_integer_or_text() {
        use DataType::{BeSignedInteger, BeUnsignedInteger, Reserved, Utf8};
        let dir = tempfile::tempdir().unwrap();
        let m4a = &sample_files(dir.path())[4];
        let bpm = || read_bpm(&read_primary(m4a).unwrap());
        assert_eq!(bpm(), None);
        for (code, data, expected) in [
            // iTunes などが書く標準の形。
            (BeSignedInteger, &[0, 128][..], Some(128)),
            (BeSignedInteger, &[0, 0, 0, 128], Some(128)),
            (BeSignedInteger, &[100], Some(100)),
            (BeUnsignedInteger, &[0, 128], Some(128)),
            (Reserved, &[0, 128], Some(128)),
            (BeSignedInteger, &[0, 0], None),
            (Reserved, &[0, 0], None),
            (Reserved, b"140", None),
            (Utf8, b"140", Some(140)),
            (Utf8, b"128.50", Some(129)),
            (Utf8, b"0", None),
        ] {
            write_tempo(m4a, code, data);
            assert_eq!(tempo_data(m4a), [(code.into(), data.to_vec())], "前提");
            assert_eq!(bpm(), expected, "{code:?} {data:?}");
        }

        // 整数と文字列の両方があれば、整数。
        for (integer, expected) in [(128, 128), (0, 140)] {
            write_tempo(m4a, BeSignedInteger, &[0, integer]);
            write_bpm_like_older_versions(m4a, "140");
            assert_eq!(tempo_data(m4a).len(), 2, "前提");
            assert_eq!(bpm(), Some(expected));
        }
        // 小数の項目は、ほかに無いときだけ。
        for (integer, expected) in [(0, 129), (100, 100)] {
            write_tempo(m4a, BeSignedInteger, &[0, integer]);
            let mut tag = read_primary(m4a).unwrap();
            tag.insert_text(ItemKey::Bpm, "128.50".to_string());
            save(&mut tag, m4a).unwrap();
            assert_eq!(bpm(), Some(expected));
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
}
