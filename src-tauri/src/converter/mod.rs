//! 既存ライブラリ曲の音声フォーマット変換 (ffmpeg)。
//!
//! CD リッパーの encoder は WAV 入力前提 (lame/flac バイナリ) なので、
//! 任意フォーマット (flac/m4a/opus…) を入力にできる ffmpeg をここで使う。
//! 進捗は `convert-progress` イベントで配信する。

use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(feature = "desktop")]
use tauri::{AppHandle, Emitter};

use crate::db::Database;
use crate::importer;
use crate::library::edit::album_artist_is_substitute;
use crate::library::tag_recheck;
use crate::models::{ConvertFormat, ConvertProgress, ConvertRequest, Track};

pub mod in_place;
pub mod jobs;

/// 指定トラックを順に変換する。`add_to_library` ならその場参照で DB へ追加する。
/// `ffmpeg` は呼び出し側で解決済みの ffmpeg 実行ファイルパス。
/// デスクトップの「変換」(Tauri コマンド) 専用。API の変換して置き換えは [`jobs`] を使う。
#[cfg(feature = "desktop")]
pub fn convert_tracks(
    app: &AppHandle,
    db: &Database,
    req: ConvertRequest,
    ffmpeg: PathBuf,
) -> Result<(), String> {
    let out_dir = PathBuf::from(&req.output_dir);
    if out_dir.as_os_str().is_empty() {
        return Err("Output folder is required".to_string());
    }
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| format!("Creating output folder failed: {}", e))?;

    let jobs = load_tracks(db, &req.track_ids);
    let total = jobs.len();
    let _ = app.emit("convert-progress", ConvertProgress::Start { total });

    let mut converted = 0usize;
    let mut failed = 0usize;
    let mut added = 0usize;

    for (i, t) in jobs.iter().enumerate() {
        let name = t
            .name
            .clone()
            .unwrap_or_else(|| format!("track {}", t.track_id));

        let result = convert_one(&out_dir, t, req.format, req.bitrate_kbps, &ffmpeg);
        let ok = result.is_ok();
        match result {
            Ok(out_path) => {
                converted += 1;
                if req.add_to_library && importer::import_in_place(db, &out_path).is_ok() {
                    added += 1;
                }
            }
            Err(e) => {
                failed += 1;
                crate::elog!("convert: track {} failed: {}", t.track_id, e);
            }
        }

        let _ = app.emit(
            "convert-progress",
            ConvertProgress::Item {
                index: i + 1,
                total,
                name,
                ok,
            },
        );
    }

    let _ = app.emit(
        "convert-progress",
        ConvertProgress::Done {
            converted,
            failed,
            added,
        },
    );
    Ok(())
}

/// 変換する曲を読む (見つからない曲は飛ばす)。DB の値を新しいファイルのタグに書くので、以前の版が読み落とした
/// かもしれない値は先に確かめる (確かめられなければ空にして、元のファイルのタグを引き継ぐ)。取り込みがアーティストで
/// 代用したアルバムアーティストも空にする (元のファイルにタグが無いので、新しいファイルにも付かない)。
fn load_tracks(db: &Database, track_ids: &[i64]) -> Vec<Track> {
    track_ids
        .iter()
        .filter_map(|&id| {
            tag_recheck::settle(db, id);
            let mut track = db.get_track_by_track_id(id).ok().flatten()?;
            let checked = tag_recheck::values_for_tags(db, &track);
            let album_artist = checked
                .album_artist
                .filter(|_| !album_artist_is_substitute(&track))
                .map(str::to_string);
            let genre = checked.genre.map(str::to_string);
            track.album_artist = album_artist;
            track.genre = genre;
            Some(track)
        })
        .collect()
}

fn convert_one(
    out_dir: &Path,
    t: &Track,
    format: ConvertFormat,
    bitrate: Option<u32>,
    ffmpeg: &Path,
) -> Result<PathBuf, String> {
    let input = t.location_path.as_deref().ok_or("No file path for track")?;
    let input_path = Path::new(input);
    if !input_path.exists() {
        return Err("Source file not found".to_string());
    }

    let stem = input_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("track");
    let out_path = unique_path(out_dir, stem, format.extension());

    // カバー対応フォーマットはまずカバー保持で試し、失敗したら無しで再試行。
    if format.supports_cover()
        && run_ffmpeg(ffmpeg, input_path, &out_path, format, bitrate, t, true).is_ok()
    {
        return Ok(out_path);
    }
    run_ffmpeg(ffmpeg, input_path, &out_path, format, bitrate, t, false)?;
    Ok(out_path)
}

/// 衝突しないパスを返す (`name.ext`, `name (2).ext`, …)。
pub(crate) fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut p = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    p
}

/// 出力フォーマットのエンコーダ指定 (`-c:a ...` とビットレート) を足す。
/// MP3 は LAME の既定設定のまま CBR (`-c:a libmp3lame -b:a <N>k`) で、追加のフラグは付けない。
pub(crate) fn push_codec_args(cmd: &mut Command, format: ConvertFormat, bitrate: Option<u32>) {
    match format {
        ConvertFormat::Mp3 => {
            cmd.args(["-c:a", "libmp3lame", "-b:a"]);
            cmd.arg(format!("{}k", bitrate.unwrap_or(320)));
        }
        ConvertFormat::Flac => {
            cmd.args(["-c:a", "flac", "-compression_level", "8"]);
        }
        ConvertFormat::Alac => {
            cmd.args(["-c:a", "alac"]);
        }
        ConvertFormat::Aac => {
            cmd.args(["-c:a", "aac", "-b:a"]);
            cmd.arg(format!("{}k", bitrate.unwrap_or(256)));
        }
        ConvertFormat::Opus => {
            cmd.args(["-c:a", "libopus", "-b:a"]);
            cmd.arg(format!("{}k", bitrate.unwrap_or(192)));
        }
        ConvertFormat::Wav => {
            cmd.args(["-c:a", "pcm_s16le"]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_ffmpeg(
    ffmpeg: &Path,
    input: &Path,
    output: &Path,
    format: ConvertFormat,
    bitrate: Option<u32>,
    t: &Track,
    with_cover: bool,
) -> Result<(), String> {
    let mut cmd = Command::new(ffmpeg);
    cmd.arg("-y").arg("-loglevel").arg("error");
    cmd.arg("-i").arg(input);

    if with_cover {
        // 音声 + (あれば) カバー画像をマップ。`?` で動画ストリームが無くても失敗しない。
        cmd.args(["-map", "0:a:0", "-map", "0:v?", "-c:v", "copy"]);
    } else {
        cmd.arg("-vn");
    }

    push_codec_args(&mut cmd, format, bitrate);
    if format == ConvertFormat::Mp3 {
        cmd.args(["-id3v2_version", "3"]);
    }

    // ソースのタグを引き継ぎつつ、ライブラリ (DB) の値で主要フィールドを上書き。
    cmd.args(["-map_metadata", "0"]);
    let meta: [(&str, Option<&str>); 6] = [
        ("title", t.name.as_deref()),
        ("artist", t.artist.as_deref()),
        ("album", t.album.as_deref()),
        ("album_artist", t.album_artist.as_deref()),
        ("genre", t.genre.as_deref()),
        ("composer", t.composer.as_deref()),
    ];
    for (k, v) in meta {
        if let Some(val) = v {
            cmd.arg("-metadata").arg(format!("{k}={val}"));
        }
    }
    if let Some(y) = t.year {
        cmd.arg("-metadata").arg(format!("date={y}"));
    }
    if let Some(n) = t.track_number {
        let s = match t.track_count {
            Some(c) => format!("{n}/{c}"),
            None => n.to_string(),
        };
        cmd.arg("-metadata").arg(format!("track={s}"));
    }
    if let Some(b) = t.bpm {
        cmd.arg("-metadata").arg(format!("TBPM={b}"));
    }

    cmd.arg(output);

    // Windows でコンソール窓を出さない (課題1)。
    crate::proc::no_window(&mut cmd);
    let status = cmd.status().map_err(|e| {
        format!("`ffmpeg` not found ({e}). Make sure it's in PATH (use `nix develop`).")
    })?;
    if !status.success() {
        // 失敗時は中途半端な出力を消しておく。
        let _ = std::fs::remove_file(output);
        return Err(format!("ffmpeg exited with {status}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tag_recheck::tests::Legacy;

    /// 変換先のタグに書く値は、以前の版が取り込みで読み落とした値ではなく、曲のファイルにある値。
    #[test]
    fn converted_files_get_the_values_of_the_source_file() {
        let t = Legacy::with_missed_tags(false);
        let tracks = load_tracks(&t.db, &[t.id, 9999]);
        assert_eq!(tracks.len(), 1, "見つからない曲は飛ばす");
        assert_eq!(tracks[0].album_artist.as_deref(), Some("Various Artists"));
        assert_eq!(tracks[0].genre.as_deref(), Some("House Techno"));

        // 確かめるのに失敗した曲は、読み落とした値を書かずに元のファイルのタグを引き継ぐ。
        let t = Legacy::with_missed_tags(false);
        t.fail_checks();
        let track = &load_tracks(&t.db, &[t.id])[0];
        assert_eq!((&track.album_artist, &track.genre), (&None, &None));
        assert_eq!(track.artist.as_deref(), Some("Guest"));
    }

    /// 取り込みがアーティストで代用したアルバムアーティストは、変換先のタグに書かない。元のファイルのタグにある値と、
    /// アーティストと違う値は書く。
    #[test]
    fn a_substituted_album_artist_is_not_written_to_the_converted_file() {
        let dir = tempfile::tempdir().unwrap();
        for (i, (tag, library, expected)) in [
            (None, "Guest", None),
            (Some("Guest"), "Guest", Some("Guest")),
            // ドライブが外れているあいだに DB だけが変わった曲。
            (Some("Label"), "Guest", Some("Guest")),
            (None, "Label", Some("Label")),
        ]
        .into_iter()
        .enumerate()
        {
            let db = Database::open_memory().unwrap();
            let f = dir.path().join(format!("{i}.wav"));
            crate::importer::tests::comp_wav(&f, "Song", "Guest", None);
            if let Some(tag) = tag {
                crate::metadata::tags::tests::add_items(
                    &f,
                    &[(lofty::tag::ItemKey::AlbumArtist, tag)],
                );
            }
            let id = importer::import_in_place(&db, &f).unwrap();
            db.conn
                .execute("UPDATE tracks SET album_artist = ?1", [library])
                .unwrap();
            let track = &load_tracks(&db, &[id])[0];
            assert_eq!(track.album_artist.as_deref(), expected, "{tag:?} {library}");
            assert_eq!(track.artist.as_deref(), Some("Guest"));
        }
    }
}
