//! スナップショットの差分書き込みと掃除 (#274)。
//!
//! - 内容が既存ファイルと異なるときだけ書く (同じなら mtime も変えない)。
//!   書くときは同じディレクトリの一時ファイル (`.<name>.tmp`) に書いてから rename する。
//! - 目印の `index.json` を最初に書く (途中で止まっても次回 crateforge の出力先と分かる)。
//! - 管理下ディレクトリ (`artists/`, `playlists/`) にあって今回生成しなかった `.json` は削除し、
//!   空になったディレクトリも消す (完全ミラー)。
//! - `README.md` / `index.json` 以外の root 直下のファイルや `.git` には触らない。

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

/// 書き出し結果の件数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WriteStats {
    pub written: usize,
    pub deleted: usize,
    pub unchanged: usize,
}

/// 管理下ディレクトリ (root 直下)。
pub const MANAGED_DIRS: [&str; 2] = ["artists", "playlists"];

fn to_fs_path(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for comp in rel.split('/') {
        p.push(comp);
    }
    p
}

/// `dir` 配下の `.json` ファイルを root からの相対パス (`/` 区切り) で集める。
/// シンボリックリンクはたどらない。
fn collect_json(root: &Path, dir: &Path, out: &mut Vec<String>) -> io::Result<()> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in rd {
        let entry = entry?;
        let ft = entry.file_type()?;
        let path = entry.path();
        if ft.is_dir() {
            collect_json(root, &path, out)?;
        } else if ft.is_file()
            && path.extension().and_then(|e| e.to_str()) == Some("json")
        {
            if let Ok(rel) = path.strip_prefix(root) {
                let rel = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push(rel);
            }
        }
    }
    Ok(())
}

/// 空になったサブディレクトリを下から消す。`dir` 自身が空なら true。
fn prune_empty(dir: &Path, is_root: bool) -> io::Result<bool> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let mut empty = true;
    for entry in rd {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            if !prune_empty(&entry.path(), false)? {
                empty = false;
            }
        } else {
            empty = false;
        }
    }
    if empty && !is_root {
        std::fs::remove_dir(dir)?;
    }
    Ok(empty)
}

/// 一時ファイルか (`.<name>.tmp`)。書き込み途中で止まったときの残骸として掃除する。
fn is_temp_name(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".tmp")
}

/// `<root>/README.md` が crateforge の生成物か (先頭行の固定マーカー)。
fn readme_is_ours(root: &Path) -> bool {
    std::fs::read_to_string(root.join("README.md"))
        .ok()
        .and_then(|s| s.lines().next().map(|l| l.trim() == super::README_MARKER))
        .unwrap_or(false)
}

/// clone 直後のフォルダにあってよい root 直下の名前 (初回の書き出し前の判定用)。
fn allowed_on_first_run(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".git"
        || lower == ".gitignore"
        || lower == ".gitattributes"
        || lower.starts_with("readme")
        || lower.starts_with("license")
        || MANAGED_DIRS.contains(&lower.as_str())
        || lower == ".index.json.tmp"
        || lower == ".readme.md.tmp"
}

/// 出力先に crateforge 以外のファイルが無いことを確かめる (完全ミラーで他人のファイルを消さないため)。
/// - `index.json` の `generator` が crateforge、または README.md の先頭行が crateforge のマーカーなら通す
///   (前回の書き出しが途中で止まり index.json が無い・壊れている場合も README で分かる)。
/// - どちらでもなく `index.json` があれば (他者のもの・読めない) 拒否。
/// - `index.json` も README のマーカーも無い (初回) とき、`artists/` か `playlists/` の下に `.json` があるか、
///   root 直下に `.git` / README* / LICENSE* / `.gitignore` / `.gitattributes` 以外があれば拒否。
///   空のフォルダ・存在しないフォルダと、clone 直後のフォルダは通す。
pub fn ensure_snapshot_root(root: &Path) -> Result<(), String> {
    const FOREIGN: &str =
        "出力先に crateforge 以外のファイルがあります。空のフォルダかスナップショット専用のフォルダを指定してください";
    let read_err = |e: io::Error| format!("出力先を読めませんでした: {e}");
    match std::fs::read(root.join("index.json")) {
        Ok(bytes) => {
            let ours = serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .and_then(|v| {
                    v.get("generator")
                        .and_then(|g| g.as_str())
                        .map(|g| g == super::GENERATOR)
                })
                .unwrap_or(false);
            if ours || readme_is_ours(root) {
                Ok(())
            } else {
                Err(FOREIGN.to_string())
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if readme_is_ours(root) {
                return Ok(());
            }
            let mut found = Vec::new();
            for dir in MANAGED_DIRS {
                collect_json(root, &root.join(dir), &mut found).map_err(read_err)?;
            }
            if !found.is_empty() {
                return Err(FOREIGN.to_string());
            }
            let rd = match std::fs::read_dir(root) {
                Ok(rd) => rd,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(read_err(e)),
            };
            for entry in rd {
                let entry = entry.map_err(read_err)?;
                if !allowed_on_first_run(&entry.file_name().to_string_lossy()) {
                    return Err(FOREIGN.to_string());
                }
            }
            Ok(())
        }
        Err(e) => Err(read_err(e)),
    }
}

/// 同じディレクトリの一時ファイル (`.<name>.tmp`) に書いてから rename する
/// (途中で止まっても中身が半端なファイルを残さない)。
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    std::fs::write(&tmp, bytes)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// 管理下ディレクトリに残った一時ファイルを消す。
fn remove_temp_files(dir: &Path) -> io::Result<()> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in rd {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_dir() {
            remove_temp_files(&entry.path())?;
        } else if ft.is_file() && is_temp_name(&entry.file_name().to_string_lossy()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// `files` (root からの相対パスと内容) を `root` に書き出す。
/// 目印の `index.json` (と README.md) を最初に書き、そのあと掃除と残りの書き込みをする。
pub fn write_snapshot(root: &Path, files: &[(String, Vec<u8>)]) -> io::Result<WriteStats> {
    std::fs::create_dir_all(root)?;
    let mut stats = WriteStats::default();

    // 前回途中で止まったときの一時ファイルを消す。
    for name in [".index.json.tmp", ".README.md.tmp"] {
        let _ = std::fs::remove_file(root.join(name));
    }
    for dir in MANAGED_DIRS {
        remove_temp_files(&root.join(dir))?;
    }

    let write_one = |rel: &str, bytes: &[u8], stats: &mut WriteStats| -> io::Result<()> {
        let path = to_fs_path(root, rel);
        match std::fs::read(&path) {
            Ok(cur) if cur == bytes => {
                stats.unchanged += 1;
                return Ok(());
            }
            _ => {}
        }
        write_atomic(&path, bytes)?;
        stats.written += 1;
        Ok(())
    };

    // 0. 目印を先に書く。
    let is_marker = |rel: &str| rel == "index.json" || rel == "README.md";
    let mut markers: Vec<&(String, Vec<u8>)> = files.iter().filter(|(p, _)| is_marker(p)).collect();
    markers.sort_by_key(|(p, _)| p != "index.json"); // index.json → README.md
    for (rel, bytes) in markers {
        write_one(rel, bytes, &mut stats)?;
    }

    let generated: HashSet<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
    let generated_lower: HashSet<String> = files.iter().map(|(p, _)| p.to_lowercase()).collect();

    // 1. 今回生成しないファイルを消す。大文字小文字だけ違う既存ファイルも先に消しておく
    //    (大文字小文字を区別しない FS で上書きすると古い表記のまま残り、あとで消してしまうため)。
    let mut existing = Vec::new();
    for dir in MANAGED_DIRS {
        collect_json(root, &root.join(dir), &mut existing)?;
    }
    existing.sort();
    for rel in &existing {
        if generated.contains(rel.as_str()) {
            continue;
        }
        let path = to_fs_path(root, rel);
        match std::fs::remove_file(&path) {
            Ok(()) => {
                // 表記違いの置き換えは「削除」に数えない (直後に書き直すため)。
                if !generated_lower.contains(&rel.to_lowercase()) {
                    stats.deleted += 1;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }

    // 空になったディレクトリを書く前にも消す (ディレクトリ名の表記違いを新しい表記で作り直すため)。
    for dir in MANAGED_DIRS {
        prune_empty(&root.join(dir), true)?;
    }

    // 2. 内容が違うときだけ書く。
    for (rel, bytes) in files.iter().filter(|(p, _)| !is_marker(p)) {
        write_one(rel, bytes, &mut stats)?;
    }

    // 3. 空ディレクトリの掃除 (管理下ディレクトリ自身は残す)。
    for dir in MANAGED_DIRS {
        prune_empty(&root.join(dir), true)?;
    }

    Ok(stats)
}
