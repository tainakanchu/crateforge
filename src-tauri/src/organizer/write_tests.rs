//! [`write_tags`] が、違う項目だけを書くこと (形式ごとの実ファイルで確かめる)。

use std::fs;
use std::time::{Duration, SystemTime};

use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst};
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::OggPictureStorage;
use lofty::picture::{MimeType, Picture, PictureInformation, PictureType};
use lofty::tag::TagExt;
use tempfile::TempDir;

use super::*;
use crate::metadata::tags::tests::{add_items, all_items, sample_files, set_keys, values};

const PNG: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

fn bpm_key(path: &Path) -> ItemKey {
    match path.extension().unwrap().to_str().unwrap() {
        "flac" | "ogg" => ItemKey::Bpm,
        _ => ItemKey::IntegerBpm,
    }
}

/// 1 つの項目に複数の値などを持つファイルを、形式ごとに作る。
fn rich_files(dir: &Path) -> Vec<PathBuf> {
    let files = sample_files(dir);
    for f in &files {
        add_items(
            f,
            &[
                (ItemKey::TrackArtist, "Guest"),
                (ItemKey::TrackArtist, "Second"),
                (ItemKey::AlbumArtist, "Label A"),
                (ItemKey::AlbumArtist, "Label B"),
                (ItemKey::AlbumTitle, "Comp"),
                (ItemKey::Genre, "House"),
                (ItemKey::Genre, "Deep House"),
                (ItemKey::Composer, "One"),
                (ItemKey::Composer, "Two"),
                // 読みの前後の空白は、取り込みが落とす。
                (ItemKey::TrackArtistSortOrder, " guest"),
                (ItemKey::TrackArtistSortOrder, "second"),
                (ItemKey::TrackNumber, "3"),
                (ItemKey::TrackTotal, "12"),
                (ItemKey::DiscNumber, "1"),
                (ItemKey::DiscTotal, "2"),
                (ItemKey::RecordingDate, "2024-05-17"),
                (ItemKey::FlagCompilation, "1"),
                (bpm_key(f), "128.50"),
                (ItemKey::InitialKey, "Am"),
                (ItemKey::Isrc, "JPX000000001"),
            ],
        );
    }
    files
}

/// [`rich_files`] を取り込んだ曲の DB の値 (1 項目に 1 つの値)。
fn library_values() -> TagWrite<'static> {
    TagWrite {
        artist: Some("Guest"),
        album_artist: Some("Label A"),
        album: Some("Comp"),
        genre: Some("House Deep"),
        composer: Some("One"),
        sort_artist: Some("guest"),
        track_number: Some(3),
        track_count: Some(12),
        disc_number: Some(1),
        disc_count: Some(2),
        year: Some(2024),
        compilation: Some(true),
        bpm: Some(129.0),
        key: Some(key_write(Some("Am"), false, None)),
        ..Default::default()
    }
}

fn key_write(value: Option<&str>, forced: bool, written: Option<&str>) -> KeyWrite {
    KeyWrite {
        value: value.map(str::to_string),
        forced,
        written: written.map(str::to_string),
    }
}

/// `key` 以外の項目。
fn others(path: &Path, key: ItemKey) -> Vec<TagItem> {
    let mut items = all_items(path);
    items.retain(|i| i.key() != key);
    items
}

/// 関係のない項目 (コメント) を何度書いても、ほかの項目は 1 つも変わらない。
#[test]
fn an_unrelated_write_leaves_every_other_value_alone() {
    let dir = TempDir::new().unwrap();
    for f in rich_files(dir.path()) {
        let before = all_items(&f);
        for memo in ["memo", "memo 2"] {
            let w = TagWrite {
                comments: Some(memo),
                ..library_values()
            };
            write_tags(&f, &w).unwrap();
            assert_eq!(values(&f, ItemKey::Comment), [memo], "{f:?}");
            assert_eq!(others(&f, ItemKey::Comment), before, "{f:?}");
        }
    }
}

/// どの項目も変えられる。変えた項目は新しい値だけになり、ほかの項目は変わらない。
#[test]
fn a_changed_field_holds_only_the_new_value() {
    type Change = fn(&mut TagWrite);
    let changes: [(ItemKey, Change, &str); 8] = [
        (ItemKey::TrackArtist, |w| w.artist = Some("New"), "New"),
        (
            ItemKey::AlbumArtist,
            |w| w.album_artist = Some("New"),
            "New",
        ),
        // 1 つ目と同じ値にする編集も、利用者が決めたジャンルなので残りを消す。
        (ItemKey::Genre, |w| w.genre = Some("House"), "House"),
        (
            ItemKey::Genre,
            |w| w.genre = Some("House Deep Acid"),
            "House Deep Acid",
        ),
        (ItemKey::Composer, |w| w.composer = Some("New"), "New"),
        (
            ItemKey::TrackArtistSortOrder,
            |w| w.sort_artist = Some("new"),
            "new",
        ),
        (ItemKey::TrackNumber, |w| w.track_number = Some(4), "4"),
        (
            ItemKey::InitialKey,
            |w| w.key = Some(key_write(Some("F#m"), true, None)),
            "F#m",
        ),
    ];
    for (key, change, expected) in changes {
        let dir = TempDir::new().unwrap();
        for f in rich_files(dir.path()) {
            let before = others(&f, key);
            let mut w = library_values();
            change(&mut w);
            write_tags(&f, &w).unwrap();
            assert_eq!(values(&f, key), [expected], "{key:?} {f:?}");
            assert_eq!(others(&f, key), before, "{key:?} {f:?}");
        }
    }
}

/// 空の値: 作曲者・読み・キー (アプリが書いた値) は項目ごと消え、アーティストなどは空になる。
#[test]
fn empty_values_clear_the_field() {
    let dir = TempDir::new().unwrap();
    for f in rich_files(dir.path()) {
        let w = TagWrite {
            artist: Some(""),
            genre: Some(""),
            composer: Some(""),
            sort_artist: Some(""),
            key: Some(key_write(None, false, Some("Am"))),
            ..library_values()
        };
        write_tags(&f, &w).unwrap();
        for key in [
            ItemKey::Composer,
            ItemKey::TrackArtistSortOrder,
            ItemKey::InitialKey,
        ] {
            assert!(values(&f, key).is_empty(), "{key:?} {f:?}");
        }
        for key in [ItemKey::TrackArtist, ItemKey::Genre] {
            assert_eq!(values(&f, key).concat(), "", "{key:?} {f:?}");
        }
        assert_untouched(&f, &w);
    }
}

/// `w` を書いても、ファイルに触らないこと。
fn assert_untouched(path: &Path, w: &TagWrite) {
    let old = SystemTime::now() - Duration::from_secs(86_400);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(old).unwrap();
    let state = || {
        let modified = fs::metadata(path).unwrap().modified().unwrap();
        (fs::read(path).unwrap(), modified)
    };
    let before = state();
    assert_eq!(write_tags(path, w), Ok(KeyTag::Untouched), "{path:?}");
    assert!(state() == before, "{path:?}");
}

/// 違う項目が無ければ、ファイルを書き換えない (中身も更新日時も同じ)。
#[test]
fn nothing_to_write_leaves_the_file_untouched() {
    let dir = TempDir::new().unwrap();
    for f in rich_files(dir.path()) {
        assert_untouched(&f, &library_values());
        assert_untouched(&f, &TagWrite::default());
    }
    // タグの無いファイルに、空の値やフラグ無しを書こうとしたとき。
    let dir = TempDir::new().unwrap();
    for f in sample_files(dir.path()) {
        let w = TagWrite {
            artist: Some(""),
            genre: Some(" "),
            comments: Some(""),
            composer: Some(""),
            compilation: Some(false),
            ..Default::default()
        };
        assert_untouched(&f, &w);
    }
}

/// コンピレーションのフラグは付け外しできる。もともと無いファイルに 0 は足さない。
#[test]
fn compilation_flag_can_be_set_and_cleared() {
    let write = |f: &Path, title: &str, on: bool| {
        let w = TagWrite {
            title: Some(title),
            compilation: Some(on),
            ..Default::default()
        };
        write_tags(f, &w).unwrap();
        values(f, ItemKey::FlagCompilation)
    };
    let dir = TempDir::new().unwrap();
    for f in sample_files(dir.path()) {
        assert!(write(&f, "a", false).is_empty(), "{f:?}");
        assert_eq!(write(&f, "b", true), ["1"], "{f:?}");
        assert_eq!(write(&f, "c", true), ["1"], "{f:?}");
        assert_eq!(write(&f, "d", false), ["0"], "{f:?}");
    }
}

/// ID3v2.4 のタグ。`frames` は [`id3_frame`]。
fn id3_tag(frames: &[Vec<u8>]) -> Vec<u8> {
    let body = frames.concat();
    [b"ID3\x04\0\0", &id3_len(&body)[..], &body].concat()
}

/// ID3v2.4 のフレーム。
fn id3_frame(id: &[u8; 4], flags: u16, body: &[u8]) -> Vec<u8> {
    [&id[..], &id3_len(body), &flags.to_be_bytes(), body].concat()
}

fn id3_len(body: &[u8]) -> [u8; 4] {
    [21, 14, 7, 0].map(|shift| (body.len() >> shift) as u8 & 0x7F)
}

/// WAV か AIFF の末尾にチャンクを足す。
fn append_chunk(path: &Path, id: &[u8; 4], body: &[u8]) {
    let mut bytes = fs::read(path).unwrap();
    let wav = bytes.starts_with(b"RIFF");
    let len = |n: usize| match wav {
        true => (n as u32).to_le_bytes(),
        false => (n as u32).to_be_bytes(),
    };
    bytes.extend([&id[..], &len(body.len()), body].concat());
    if body.len() % 2 == 1 {
        bytes.push(0);
    }
    let total = len(bytes.len() - 8);
    bytes[4..8].copy_from_slice(&total);
    fs::write(path, bytes).unwrap();
}

/// ファイルに `bytes` がちょうど 1 か所あるか。
fn has_once(path: &Path, bytes: &[u8]) -> bool {
    let file = fs::read(path).unwrap();
    file.windows(bytes.len()).filter(|w| *w == bytes).count() == 1
}

/// ID3v2 では、変えた項目のフレームだけを書き直す。評価・URL・`A1` のような曲番号・ほかのアプリの生データなどは、
/// 何度書いてもバイト単位で同じ。
#[test]
fn other_id3_frames_stay_as_they_are() {
    // "FF 00" は、非同期化を余分に解くと "FF" になる。
    let data = |name: &[u8]| [name, b"\x02\x05\xff\x00\x01\x7f\xff\xe0"].concat();
    let geob = data(b"\0application/octet-stream\0\0Serato Markers_\0");
    let private = data(b"TRAKTOR4\0");
    let kept: Vec<Vec<u8>> = [
        (b"TRCK", &b"\x03A1"[..]),
        (b"TPOS", b"\x0301/02"),
        (b"TCMP", b"\x03True"),
        (b"TBPM", b"\x03128.50"),
        (b"TPE2", b"\x01\xff\xfeV\0A\0"),
        (b"TXXX", b"\x03ALBUM ARTIST\0VA"),
        (b"TXXX", b"\x03CatalogNumber\0CAT1"),
        (b"COMM", b"\0engiTunNORM\0 0000044B"),
        (b"POPM", b"traktor@native-instruments.de\0\xcc\0\0\0\x07"),
        (b"POPM", b"MusicBee\0\xba\0\0\0\x01"),
        (b"WOAF", b"http://example.com/track"),
        (b"GEOB", &geob),
        (b"PRIV", &private),
    ]
    .map(|(id, body)| id3_frame(id, 0, body))
    .to_vec();
    // GEOB は非同期化して、PRIV は長さを付けて書かれている。どちらもフラグを外して書き直す。
    let mut original = kept.clone();
    let escaped: Vec<u8> = geob
        .iter()
        .flat_map(|b| [*b, 0].into_iter().take(1 + usize::from(*b == 0xFF)))
        .collect();
    original[11] = id3_frame(b"GEOB", 0x0002, &escaped);
    original[12] = id3_frame(
        b"PRIV",
        0x0001,
        &[&id3_len(&private), &private[..]].concat(),
    );
    original.push(id3_frame(b"COMM", 0, b"\x03eng\0old"));
    let tag = id3_tag(&original);

    let dir = TempDir::new().unwrap();
    let files = sample_files(dir.path());
    let (wav, mp3, aiff) = (&files[0], &files[1], &files[5]);
    fs::write(mp3, [&tag, &fs::read(mp3).unwrap()[..]].concat()).unwrap();
    append_chunk(wav, b"ID3 ", &tag);
    append_chunk(aiff, b"ID3 ", &tag);
    let write = |f: &Path, comments: &str| {
        let w = TagWrite {
            comments: Some(comments),
            album_artist: Some("VA"),
            bpm: Some(129.0),
            compilation: Some(true),
            ..Default::default()
        };
        write_tags(f, &w).unwrap();
        assert!(has_once(
            f,
            &id3_frame(b"COMM", 0, &[b"\x03eng\0", comments.as_bytes()].concat())
        ));
    };
    for f in [wav, mp3, aiff] {
        let name = f.to_string_lossy();
        let steps: [(&str, &dyn Fn()); 4] = [
            ("write_tags", &|| write(f, "memo")),
            ("write_tags 2", &|| write(f, "memo 2")),
            ("set_picture", &|| {
                crate::artwork::set_picture(&name, PNG.to_vec()).unwrap()
            }),
            ("remove_cover", &|| {
                crate::artwork::remove_cover(&name).unwrap()
            }),
        ];
        for (step, run) in steps {
            run();
            for frame in &kept {
                let shown = String::from_utf8_lossy(frame);
                assert!(has_once(f, frame), "{step} {name}: {shown:?}");
            }
        }

        // 変えた項目は、別名のフレームも含めて新しい値だけになる。
        let w = TagWrite {
            album_artist: Some("New"),
            track_number: Some(3),
            compilation: Some(false),
            ..Default::default()
        };
        write_tags(f, &w).unwrap();
        for changed in [&kept[0], &kept[2], &kept[4], &kept[5]] {
            assert!(!has_once(f, changed), "{name}");
        }
        assert_eq!(values(f, ItemKey::AlbumArtist), ["New"]);
        assert_eq!(values(f, ItemKey::TrackNumber), ["3"]);
        assert_eq!(values(f, ItemKey::FlagCompilation), ["0"]);
        assert!(has_once(f, &kept[8]) && has_once(f, &kept[11]));
    }
}

/// M4A の評価も、書いてあるとおりに残る。
#[test]
fn the_rating_of_an_m4a_is_not_rewritten() {
    let dir = TempDir::new().unwrap();
    let m4a = &sample_files(dir.path())[4];
    let mut ilst = Ilst::default();
    let stars = AtomData::UTF8("70".into());
    ilst.insert(Atom::new(AtomIdent::Fourcc(*b"rate"), stars));
    ilst.save_to_path(m4a, Default::default()).unwrap();
    let rating = b"rate\0\0\0\x12data\0\0\0\x01\0\0\0\x0070";
    assert!(has_once(m4a, rating), "前提");
    let w = TagWrite {
        comments: Some("memo"),
        ..Default::default()
    };
    write_tags(m4a, &w).unwrap();
    assert_eq!(values(m4a, ItemKey::Comment), ["memo"]);
    assert!(has_once(m4a, rating));
}

/// 説明・言語付きのコメントを足す。
fn add_comment(path: &Path, lang: &[u8; 3], description: &str, value: &str) {
    let mut tag = tags::read_primary(path).unwrap();
    let mut item = TagItem::new(ItemKey::Comment, ItemValue::Text(value.into()));
    item.set_lang(*lang);
    item.set_description(description.into());
    assert!(tag.push(item));
    tags::save(&mut tag, path).unwrap();
}

/// (言語, 説明, 値) の一覧。
fn comments(path: &Path) -> Vec<(String, String, String)> {
    let mut all: Vec<_> = all_items(path)
        .iter()
        .filter(|i| i.key() == ItemKey::Comment)
        .map(|i| {
            (
                String::from_utf8_lossy(i.lang()).into_owned(),
                i.description().to_string(),
                i.value().text().unwrap().to_string(),
            )
        })
        .collect();
    all.sort();
    all
}

fn comment(lang: &str, description: &str, value: &str) -> (String, String, String) {
    (lang.into(), description.into(), value.into())
}

/// ID3 では、利用者のコメントだけを言語を保って書き換え、説明の付いたコメントには触らない。
#[test]
fn only_the_main_comment_is_written_in_id3() {
    let write = |f: &Path, value: &str| {
        let w = TagWrite {
            comments: Some(value),
            ..Default::default()
        };
        write_tags(f, &w).unwrap();
    };
    let gapless = " 00000000 00000210 00000A2C";
    let dir = TempDir::new().unwrap();
    for f in &sample_files(dir.path())[..2] {
        add_comment(f, b"eng", "iTunSMPB", gapless);
        // 利用者のコメントが無ければ足し、あれば言語はそのままで値だけを替える。
        write(f, "first");
        assert_eq!(
            comments(f),
            [
                comment("XXX", "", "first"),
                comment("eng", "iTunSMPB", gapless)
            ]
        );
        write(f, "");
        assert_eq!(comments(f), [comment("eng", "iTunSMPB", gapless)]);
        add_comment(f, b"eng", "", "old");
        write(f, "memo");
        assert_eq!(
            comments(f),
            [
                comment("eng", "", "memo"),
                comment("eng", "iTunSMPB", gapless)
            ]
        );

        // 言語違いで 2 つあるとき: どちらかと同じ値なら両方残し、新しい値なら 1 つにする。
        add_comment(f, b"jpn", "", "メモ");
        for same in ["memo", "メモ"] {
            assert_untouched(
                f,
                &TagWrite {
                    comments: Some(same),
                    ..Default::default()
                },
            );
        }
        write(f, "new");
        let left = comments(f);
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(left.contains(&comment("eng", "iTunSMPB", gapless)));
        assert!(left.iter().any(|(_, d, v)| d.is_empty() && v == "new"));
    }
}

/// BPM は丸めて同じなら小数のまま残し、違えば整数で書く。
#[test]
fn bpm_decimals_survive_until_the_bpm_changes() {
    let dir = TempDir::new().unwrap();
    for f in rich_files(dir.path()) {
        for (bpm, expected) in [(129.0, "128.50"), (128.5, "128.50"), (130.2, "130")] {
            let w = TagWrite {
                title: Some("x"),
                bpm: Some(bpm),
                ..Default::default()
            };
            write_tags(&f, &w).unwrap();
            assert_eq!(values(&f, bpm_key(&f)), [expected], "{f:?}");
        }
    }
}

/// ファイルにあるキーを書き換えるのは、手動の上書きがあるときと、アプリが前に書いた文字のままのときだけ。同じキーなら
/// 表記が違っても触らず、キーが無ければ書く。書き換えなかったファイルは、中身も更新日時も変わらない。
#[test]
fn a_key_in_the_file_is_replaced_only_by_the_user_or_after_our_own_write() {
    let dir = TempDir::new().unwrap();
    let files = rich_files(dir.path());
    // `rewritten`: Some なら書き換わった後の値 (Some(None) は消える)、None なら触らない。
    let check = |keys: &[&str], w: KeyWrite, rewritten: Option<Option<&str>>| {
        for f in &files {
            set_keys(f, keys);
            let before = others(f, ItemKey::InitialKey);
            let case = format!("{keys:?} {w:?} {f:?}");
            let w = TagWrite {
                key: Some(w.clone()),
                ..library_values()
            };
            let Some(text) = rewritten else {
                assert_untouched(f, &w);
                continue;
            };
            let outcome = KeyTag::Rewritten(text.map(str::to_string));
            assert_eq!(write_tags(f, &w), Ok(outcome), "{case}");
            let now = values(f, ItemKey::InitialKey);
            assert_eq!(now, Vec::from_iter(text), "{case}");
            assert_eq!(others(f, ItemKey::InitialKey), before, "{case}");
        }
    };

    // キーが無ければ、手動の上書きでも解析値でも書く。書く値が無ければ何もしない。
    for keys in [&[][..], &[" "]] {
        for forced in [true, false] {
            check(keys, key_write(Some("C"), forced, None), Some(Some("C")));
        }
        check(keys, key_write(None, false, None), None);
        check(keys, key_write(None, false, Some("C")), None);
    }
    // 同じキーなら、手動の上書きでも、アプリが書いた文字でも、表記をそろえない。
    for (keys, value) in [
        (&["8A"][..], "Am"),
        (&["Abm"], "G#m"),
        (&["1m"], "Am"),
        (&["Am"], "Am"),
        (&["Am", "8A"], "Am"),
    ] {
        for forced in [true, false] {
            for written in [None, Some(keys[0])] {
                check(keys, key_write(Some(value), forced, written), None);
            }
        }
    }
    // 手動の上書きは、ほかのキーも、解釈できない値も書き換える。
    for keys in [&["5A"][..], &["8A/9A"], &["Em", "5A"]] {
        check(keys, key_write(Some("Em"), true, None), Some(Some("Em")));
    }
    // 上書きが無ければ、アプリが前に書いた文字のときだけ書き換える。書く値が無ければ消す。
    for value in [Some("G"), None] {
        check(&["C"], key_write(value, false, Some("C")), Some(value));
    }
    // それ以外は、もとからあった値かほかのアプリが書いた値なので残す。アプリの書いたキーと同じキーでも、文字が
    // 違えばアプリの値ではない。
    for keys in [&["5A"][..], &["8A/9A"], &["o"], &["8B"], &["C", "5A"]] {
        for value in [Some("G"), None] {
            for written in [None, Some("C")] {
                check(keys, key_write(value, false, written), None);
            }
        }
    }
}

/// 年は月日を保って差し替える。DATE と YEAR の両方があるファイルは両方を揃える。
#[test]
fn year_keeps_month_and_day_and_updates_both_fields() {
    const DATE: ItemKey = ItemKey::RecordingDate;
    const YEAR: ItemKey = ItemKey::Year;
    let write_year = |f: &Path, year: i64| {
        let w = TagWrite {
            title: Some("x"),
            year: Some(year),
            ..Default::default()
        };
        write_tags(f, &w).unwrap();
        (values(f, DATE).concat(), values(f, YEAR).concat())
    };
    let dir = TempDir::new().unwrap();
    for f in rich_files(dir.path()) {
        let pair = |date: &str| (date.to_string(), String::new());
        assert_eq!(write_year(&f, 2024), pair("2024-05-17"), "{f:?}");
        assert_eq!(write_year(&f, 1999), pair("1999-05-17"), "{f:?}");
    }
    for (items, year, date_after, year_after) in [
        // 取り込みは YEAR を先に見るので、YEAR が同じなら何も変えない。
        (
            &[(DATE, "2024-05-17"), (YEAR, "2023")][..],
            2023,
            "2024-05-17",
            "2023",
        ),
        (
            &[(DATE, "2024-05-17"), (YEAR, "2023")],
            2020,
            "2020-05-17",
            "2020",
        ),
        (&[(YEAR, "2023")], 2020, "", "2020"),
        (&[], 2020, "", "2020"),
        // 年で始まらない日付は、混ぜて壊さない。
        (&[(DATE, "17.05.2024")], 2020, "17.05.2024", "2020"),
    ] {
        let flac = &sample_files(dir.path())[2];
        add_items(flac, items);
        assert_eq!(
            write_year(flac, year),
            (date_after.to_string(), year_after.to_string()),
            "{items:?}"
        );
    }
}

/// FLAC か Ogg のコメントを、`written` (名前=値) だけにする。
fn write_comments(path: &Path, written: &[&str], cover: Option<(Picture, PictureInformation)>) {
    let mut comments = VorbisComments::default();
    for comment in written {
        let (name, value) = comment.split_once('=').unwrap();
        comments.push(name.into(), value.into());
    }
    if let Some((picture, info)) = cover {
        comments.insert_picture(picture, Some(info)).unwrap();
    }
    comments.save_to_path(path, Default::default()).unwrap();
}

/// FLAC か Ogg に書いてある、エンコーダ名とコメント (Ogg ではカバーもコメント)。lofty は名前や値をそろえて読むので、
/// バイト列から読む。
fn written_comments(path: &Path) -> (String, Vec<String>) {
    fn number(rest: &mut &[u8]) -> usize {
        let (number, tail) = rest.split_at(4);
        *rest = tail;
        u32::from_le_bytes(number.try_into().unwrap()) as usize
    }
    fn text(rest: &mut &[u8]) -> String {
        let len = number(rest);
        let (text, tail) = rest.split_at(len);
        *rest = tail;
        String::from_utf8(text.to_vec()).unwrap()
    }
    let file = fs::read(path).unwrap();
    let start = if file.starts_with(b"fLaC") {
        // ブロックは、種類 (コメントは 4) と 3 バイトの長さで始まる。
        let mut at = 4;
        while file[at] & 0x7F != 4 {
            let len = [0, file[at + 1], file[at + 2], file[at + 3]];
            at += 4 + u32::from_be_bytes(len) as usize;
        }
        at + 4
    } else {
        let mark = b"\x03vorbis";
        let at = file.windows(mark.len()).position(|w| w == mark);
        at.unwrap() + mark.len()
    };
    let mut rest = &file[start..];
    let encoder = text(&mut rest);
    let count = number(&mut rest);
    (encoder, (0..count).map(|_| text(&mut rest)).collect())
}

/// FLAC と Ogg では、変えた項目のコメントだけを書き直す。別名・大文字と小文字・"03" や "3/12"・評価などは、何度
/// 書いても書いてあるとおりで、並びもエンコーダ名もカバーの情報も変わらない。
#[test]
fn other_comments_stay_as_they_are_written() {
    type Library = fn() -> TagWrite<'static>;
    let cases: [(&[&str], Library); 4] = [
        // 別名だけ。
        (
            &[
                "KEY=8A",
                "ORIGINALYEAR=1999",
                "TOTALTRACKS=12",
                "TOTALDISCS=02",
                "ORGANIZATION=Label",
                "MIXARTIST=R",
                "ALBUM ARTIST=VA",
            ],
            || TagWrite {
                album_artist: Some("VA"),
                track_count: Some(12),
                disc_count: Some(2),
                ..Default::default()
            },
        ),
        // 別名と標準の名前の両方。
        (
            &[
                "KEY=8A",
                "INITIALKEY=Am",
                "ALBUMARTIST=VA",
                "ALBUM ARTIST=VA",
                "TRACKTOTAL=12",
                "TOTALTRACKS=12",
            ],
            || TagWrite {
                album_artist: Some("VA"),
                track_count: Some(12),
                ..Default::default()
            },
        ),
        // 番号の書き方。
        (
            &["TRACKNUMBER=03/012", "DISCNUMBER=1/2", "TOTALTRACKS=13"],
            || TagWrite {
                track_number: Some(3),
                track_count: Some(12),
                disc_number: Some(1),
                disc_count: Some(2),
                ..Default::default()
            },
        ),
        // 名前の大文字と小文字、同じ値が 2 つある項目、評価。
        (
            &[
                "title=T",
                "Album Artist=VA",
                "Key=8A",
                "genre=House",
                "Genre=Techno",
                "bpm=128.50",
                "compilation=yes",
                "PERFORMER=a",
                "PERFORMER=a",
                "RATING=70",
                "RATING:me@example.com=70",
            ],
            || TagWrite {
                title: Some("T"),
                album_artist: Some("VA"),
                genre: Some("House Techno"),
                bpm: Some(129.0),
                compilation: Some(true),
                ..Default::default()
            },
        ),
    ];
    for (written, library) in cases {
        let dir = TempDir::new().unwrap();
        for f in &sample_files(dir.path())[2..4] {
            // 実際の大きさと違う情報が付いたカバー。計算し直せば変わる。
            let cover = Picture::unchecked([&PNG[..], b"back"].concat())
                .pic_type(PictureType::CoverBack)
                .mime_type(MimeType::Png)
                .build();
            let info = PictureInformation {
                width: 7,
                height: 8,
                color_depth: 9,
                num_colors: 0,
            };
            let encoded = f.extension().unwrap() == "ogg";
            let cover_bytes = cover.as_flac_bytes(info, encoded);
            write_comments(f, written, Some((cover, info)));
            let others = || {
                let (encoder, mut comments) = written_comments(f);
                comments.retain(|c| {
                    !c.starts_with("COMMENT=") && !c.starts_with("METADATA_BLOCK_PICTURE=")
                });
                (encoder, comments)
            };
            let before = others();
            assert_eq!(before.1, written, "前提");

            for memo in ["memo", "memo 2"] {
                let w = TagWrite {
                    comments: Some(memo),
                    ..library()
                };
                write_tags(f, &w).unwrap();
                assert_eq!(values(f, ItemKey::Comment), [memo], "{f:?}");
                assert_eq!(others(), before, "{f:?}");
                assert!(has_once(f, &cover_bytes), "{f:?}");
            }
            let name = f.to_string_lossy();
            crate::artwork::set_picture(&name, PNG.to_vec()).unwrap();
            assert!(!has_once(f, &cover_bytes), "{f:?}");
            assert_eq!(others(), before, "{f:?}");
            crate::artwork::remove_cover(&name).unwrap();
            assert!(crate::artwork::extract_picture(&name).is_none());
            assert_eq!(others(), before, "{f:?}");
        }
    }
}

/// 変えた項目は、別名で書いてあったものも含めて、新しい値だけになる (別名は消える。`KEY` だけは残して同じ値に
/// する)。番号を変えても、"3/12" にあった総数は残る。
#[test]
fn a_changed_comment_replaces_its_aliases() {
    type Library = fn() -> TagWrite<'static>;
    let cases: [(&[&str], Library, &[&str]); 2] = [
        (
            &[
                "Key=8A",
                "KEY=8A",
                "INITIALKEY=Am",
                "ALBUM ARTIST=VA",
                "ALBUMARTIST=Label",
                "TRACKNUMBER=3",
                "TRACKTOTAL=12",
                "TOTALTRACKS=12",
                "DISCNUMBER=01",
                "TOTALDISCS=2",
                "MIXARTIST=R",
            ],
            || TagWrite {
                key: Some(key_write(Some("Cm"), true, None)),
                album_artist: Some("New"),
                track_number: Some(5),
                disc_number: Some(1),
                ..Default::default()
            },
            &[
                "ALBUMARTIST=New",
                "DISCNUMBER=01",
                "INITIALKEY=Cm",
                "Key=Cm",
                "MIXARTIST=R",
                "TOTALDISCS=2",
                "TRACKNUMBER=5",
                "TRACKTOTAL=12",
            ],
        ),
        (
            &["TRACKNUMBER=3/12", "DISCNUMBER=1/2"],
            || TagWrite {
                track_number: Some(5),
                disc_number: Some(2),
                ..Default::default()
            },
            &[
                "DISCNUMBER=2",
                "DISCTOTAL=2",
                "TRACKNUMBER=5",
                "TRACKTOTAL=12",
            ],
        ),
    ];
    let dir = TempDir::new().unwrap();
    for f in &sample_files(dir.path())[2..4] {
        for (written, library, expected) in cases {
            write_comments(f, written, None);
            write_tags(f, &library()).unwrap();
            let mut now = written_comments(f).1;
            now.sort();
            assert_eq!(now, expected, "{f:?}");
        }
    }
}

/// `KEY` (VirtualDJ や Engine DJ が読む名前) のあるファイルでは、キーを書き換えても消しても `INITIALKEY` とそろう。
/// 無いファイルには足さず、同じキーを書くときや、キーに関係のない編集では、書いてあるまま残る。
#[test]
fn the_key_comment_other_apps_read_follows_initialkey() {
    let analyzed = |value| key_write(value, false, Some("C"));
    let forced = |value| key_write(Some(value), true, None);
    let cases: [(&[&str], KeyWrite, &[&str]); 9] = [
        (&["KEY=8A"], forced("Em"), &["INITIALKEY=Em", "KEY=Em"]),
        (
            &["initialkey=8A", "Key=8A"],
            forced("Em"),
            &["INITIALKEY=Em", "Key=Em"],
        ),
        (
            &["INITIALKEY=C", "KEY=C"],
            analyzed(Some("G")),
            &["INITIALKEY=G", "KEY=G"],
        ),
        (&["INITIALKEY=C"], analyzed(Some("G")), &["INITIALKEY=G"]),
        (&[], analyzed(Some("G")), &["INITIALKEY=G"]),
        // 同じキーと、書き換えてはいけないキー。
        (&["KEY=8A"], forced("Am"), &["KEY=8A"]),
        (&["KEY=8A"], analyzed(Some("G")), &["KEY=8A"]),
        // 消す。
        (&["INITIALKEY=C", "KEY=C"], analyzed(None), &[]),
        (&["key=C"], analyzed(None), &[]),
    ];
    // lofty が名前をそろえる前の、書いてあるままのコメント (名前順)。
    let comments = |f: &Path| -> Vec<String> {
        let tags::RawTag::Vorbis(raw) = tags::read_raw(f).unwrap() else {
            panic!("{f:?}")
        };
        let mut all: Vec<_> = raw.items().map(|(k, v)| format!("{k}={v}")).collect();
        all.sort();
        all
    };
    let dir = TempDir::new().unwrap();
    for f in &sample_files(dir.path())[2..4] {
        for (written, key, expected) in &cases {
            write_comments(f, written, None);
            let w = TagWrite {
                key: Some(key.clone()),
                ..Default::default()
            };
            write_tags(f, &w).unwrap();
            assert_eq!(comments(f), *expected, "{written:?} {key:?} {f:?}");
        }
        write_comments(f, &["KEY=8A"], None);
        let w = TagWrite {
            comments: Some("memo"),
            ..Default::default()
        };
        write_tags(f, &w).unwrap();
        assert_eq!(comments(f), ["COMMENT=memo", "KEY=8A"], "{f:?}");
    }
}

/// APEv2 タグ (ヘッダとフッタ付き)。
fn ape_tag(items: &[(&str, &str)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (key, value) in items {
        body.extend_from_slice(&(value.len() as u32).to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(key.as_bytes());
        body.push(0);
        body.extend_from_slice(value.as_bytes());
    }
    let block = |flags: u32| {
        let mut b = b"APETAGEX".to_vec();
        for n in [2000, body.len() as u32 + 32, items.len() as u32, flags] {
            b.extend_from_slice(&n.to_le_bytes());
        }
        b.extend_from_slice(&[0; 8]);
        b
    };
    [block(0xA000_0000), body.clone(), block(0x8000_0000)].concat()
}

/// ID3v1 タグ (128 バイト)。
fn id3v1_tag(title: &[u8], artist: &[u8]) -> Vec<u8> {
    let field = |v: &[u8], len: usize| {
        let mut v = v.to_vec();
        v.resize(len, 0);
        v
    };
    [
        b"TAG".to_vec(),
        field(title, 30),
        field(artist, 30),
        field(b"Album", 30),
        b"1999".to_vec(),
        field(b"old", 30),
        vec![17],
    ]
    .concat()
}

fn sjis(s: &str) -> Vec<u8> {
    encoding_rs::SHIFT_JIS.encode(s).0.into_owned()
}

/// WAV の LIST チャンクの中身 (INFO)。
fn info_list(items: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut body = b"INFO".to_vec();
    for (id, value) in items {
        let mut value = value.clone();
        value.push(0);
        body.extend_from_slice(*id);
        body.extend_from_slice(&(value.len() as u32).to_le_bytes());
        if value.len() % 2 == 1 {
            value.push(0);
        }
        body.extend(value);
    }
    body
}

/// ファイルにある、プライマリタグ以外の種類のタグには触らない: MP3 の APE (複数の値) と ID3v1、WAV の Shift_JIS の
/// INFO は、タグの書き込みでもカバーの差し替え・削除でもバイト単位で同じ。
#[test]
fn tags_of_other_kinds_are_left_alone() {
    let dir = TempDir::new().unwrap();
    let files = sample_files(dir.path());

    let ape = ape_tag(&[("Artist", "Guest\0Second"), ("MP3GAIN_MINMAX", "100,200")]);
    let v1 = id3v1_tag(&sjis("海の歌"), &sjis("米津"));
    let mp3_tail = [ape, v1].concat();
    let mut mp3 = fs::read(&files[1]).unwrap();
    mp3.extend_from_slice(&mp3_tail);
    fs::write(&files[1], &mp3).unwrap();

    let info = info_list(&[(b"INAM", sjis("海の歌")), (b"IART", sjis("米津"))]);
    append_chunk(&files[0], b"LIST", &info);

    for (path, bytes) in [(&files[0], &info), (&files[1], &mp3_tail)] {
        let intact = |step: &str| assert!(has_once(path, bytes), "{step} {path:?}");
        let w = TagWrite {
            title: Some("New"),
            artist: Some("Guest"),
            comments: Some("memo"),
            ..Default::default()
        };
        write_tags(path, &w).unwrap();
        intact("write_tags");
        assert_eq!(values(path, ItemKey::TrackTitle), ["New"]);
        let name = path.to_string_lossy();
        crate::artwork::set_picture(&name, PNG.to_vec()).unwrap();
        intact("set_picture");
        assert!(crate::artwork::extract_picture(&name).is_some());
        crate::artwork::remove_cover(&name).unwrap();
        intact("remove_cover");
        assert!(crate::artwork::extract_picture(&name).is_none());
        assert_eq!(values(path, ItemKey::Comment), ["memo"]);
    }
}

/// ID3v1 や APE しか無い MP3 には、新しく ID3v2 を付ける (元のタグは残す)。
#[test]
fn a_file_with_only_other_tags_gets_a_new_primary_tag() {
    let dir = TempDir::new().unwrap();
    for tail in [
        id3v1_tag(b"Old", b"Guest"),
        ape_tag(&[("Title", "Old"), ("Artist", "Guest\0Second")]),
    ] {
        let mp3 = sample_files(dir.path()).remove(1);
        let mut tag = tags::read_primary(&mp3).unwrap();
        tag.clear();
        tag.save_to_path(&mp3, Default::default()).unwrap();
        let mut bytes = fs::read(&mp3).unwrap();
        assert!(!bytes.starts_with(b"ID3"), "前提: ID3v2 が無い");
        bytes.extend_from_slice(&tail);
        fs::write(&mp3, &bytes).unwrap();

        let w = TagWrite {
            title: Some("New"),
            artist: Some("Guest"),
            ..Default::default()
        };
        write_tags(&mp3, &w).unwrap();
        let after = fs::read(&mp3).unwrap();
        assert!(after.starts_with(b"ID3"));
        assert!(after.ends_with(&bytes), "音声と元のタグは同じ");
        assert_eq!(values(&mp3, ItemKey::TrackTitle), ["New"]);
        assert_eq!(values(&mp3, ItemKey::TrackArtist), ["Guest"]);
    }
}

/// カバーは、タグを書いても残る (FLAC では、タグとは別のブロックに入っている)。
#[test]
fn pictures_survive_a_tag_write() {
    let dir = TempDir::new().unwrap();
    for f in sample_files(dir.path()) {
        let mut tag = tags::read_primary(&f).unwrap();
        for (kind, data) in [
            (PictureType::CoverFront, [&PNG[..], b"front"].concat()),
            (PictureType::CoverBack, [&PNG[..], b"back"].concat()),
        ] {
            tag.push_picture(
                Picture::unchecked(data)
                    .pic_type(kind)
                    .mime_type(MimeType::Png)
                    .build(),
            );
        }
        tags::save(&mut tag, &f).unwrap();
        let w = TagWrite {
            comments: Some("memo"),
            ..Default::default()
        };
        write_tags(&f, &w).unwrap();
        let tag = tags::read_primary(&f).unwrap();
        let mut pictures: Vec<&[u8]> = tag.pictures().iter().map(|p| p.data()).collect();
        pictures.sort();
        assert_eq!(
            pictures,
            [[&PNG[..], b"back"].concat(), [&PNG[..], b"front"].concat()],
            "{f:?}"
        );
    }
}
