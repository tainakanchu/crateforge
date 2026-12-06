//! スナップショットの差分書き込みと掃除 (#274)。
//!
//! - 内容が既存ファイルと異なるときだけ書く (同じなら mtime も変えない)。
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

/// 出力先に crateforge 以外のファイルが無いことを確かめる (完全ミラーで他人のファイルを消さないため)。
/// - `<root>/index.json` があり、`generator` が crateforge でない (読めない) なら拒否。
/// - `index.json` が無いのに `artists/` か `playlists/` の下に `.json` があれば拒否。
/// - 空のフォルダや、`.git` / README / LICENSE だけの clone 直後のフォルダは通す。
pub fn ensure_snapshot_root(root: &Path) -> Result<(), String> {
    const FOREIGN: &str =
        "出力先に crateforge 以外のファイルがあります。空のフォルダかスナップショット専用のフォルダを指定してください";
    let index = root.join("index.json");
    match std::fs::read(&index) {
        Ok(bytes) => {
            let ours = serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .and_then(|v| v.get("generator").and_then(|g| g.as_str()).map(|g| g == super::GENERATOR))
                .unwrap_or(false);
            if ours {
                Ok(())
            } else {
                Err(FOREIGN.to_string())
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let mut found = Vec::new();
            for dir in MANAGED_DIRS {
                collect_json(root, &root.join(dir), &mut found)
                    .map_err(|e| format!("出力先を読めませんでした: {e}"))?;
            }
            if found.is_empty() {
                Ok(())
            } else {
                Err(FOREIGN.to_string())
            }
        }
        Err(e) => Err(format!("出力先を読めませんでした: {e}")),
    }
}

/// `files` (root からの相対パスと内容) を `root` に書き出す。
pub fn write_snapshot(root: &Path, files: &[(String, Vec<u8>)]) -> io::Result<WriteStats> {
    std::fs::create_dir_all(root)?;
    let mut stats = WriteStats::default();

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
    for (rel, bytes) in files {
        let path = to_fs_path(root, rel);
        match std::fs::read(&path) {
            Ok(cur) if cur == *bytes => {
                stats.unchanged += 1;
                continue;
            }
            _ => {}
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, bytes)?;
        stats.written += 1;
    }

    // 3. 空ディレクトリの掃除 (管理下ディレクトリ自身は残す)。
    for dir in MANAGED_DIRS {
        prune_empty(&root.join(dir), true)?;
    }

    Ok(stats)
}
