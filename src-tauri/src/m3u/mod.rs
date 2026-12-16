//! M3U / M3U8 プレイリストの取り込みと書き出し (#290)。`itunes_xml` と並ぶモジュール。
//!
//! - [`parser`]: ファイルのバイト列 → 項目の列 (文字コードの判定、`#EXTINF`、パスの解決)。DB に触れない。
//! - [`writer`]: 曲の列 → M3U8 のテキスト (絶対パス / 書き出し先からの相対パス)。DB に触れない。
//! - [`library`]: ライブラリとの突き合わせ (取り込み) と、プレイリストの書き出し。
//!
//! パスは OS の流儀 ([`PathFlavor`]) を引数で受け、Linux 上のテストでも Windows のパスを確かめられるようにする。

pub mod library;
pub mod parser;
pub mod writer;

/// パスの書き方の流儀。実行中の OS で決まる ([`PathFlavor::current`])。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathFlavor {
    /// `/` 区切り。`/` 始まりが絶対パス。
    Unix,
    /// `\` 区切り (`/` も受け付ける)。`C:\` / `\\server\share` が絶対パス。
    Windows,
}

impl PathFlavor {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            PathFlavor::Windows
        } else {
            PathFlavor::Unix
        }
    }

    fn sep(self) -> char {
        match self {
            PathFlavor::Unix => '/',
            PathFlavor::Windows => '\\',
        }
    }
}

/// パスを「根 (ルート)」と「要素の列」に分ける。`.` は落とし、`..` は 1 つ上へ (根より上へは出ない)。
/// 根: Unix は `/` (相対なら空)、Windows は `C:\` / `\\server\share\` / `\` (ドライブ無しの絶対) / 空 (相対)。
pub(crate) fn split_path(path: &str, flavor: PathFlavor) -> (String, Vec<String>) {
    let (root, rest) = match flavor {
        PathFlavor::Unix => {
            if let Some(rest) = path.strip_prefix('/') {
                ("/".to_string(), rest.to_string())
            } else {
                (String::new(), path.to_string())
            }
        }
        PathFlavor::Windows => {
            let p = path.replace('/', "\\");
            // 長いパスの接頭辞 (`\\?\C:\...` / `\\?\UNC\server\...`) は外して普通の形にする。
            let p = if let Some(rest) = p.strip_prefix("\\\\?\\UNC\\") {
                format!("\\\\{rest}")
            } else if let Some(rest) = p.strip_prefix("\\\\?\\") {
                rest.to_string()
            } else {
                p
            };
            let b = p.as_bytes();
            if let Some(rest) = p.strip_prefix("\\\\") {
                // UNC: \\server\share\rest
                let mut parts = rest.splitn(3, '\\');
                let server = parts.next().unwrap_or("");
                let share = parts.next().unwrap_or("");
                let rest = parts.next().unwrap_or("");
                (format!("\\\\{server}\\{share}\\"), rest.to_string())
            } else if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
                let drive = p[..2].to_ascii_uppercase();
                let rest = p[2..].trim_start_matches('\\');
                (format!("{drive}\\"), rest.to_string())
            } else if let Some(rest) = p.strip_prefix('\\') {
                ("\\".to_string(), rest.to_string())
            } else {
                (String::new(), p)
            }
        }
    };
    let sep = flavor.sep();
    let mut parts: Vec<String> = Vec::new();
    for comp in rest.split(sep) {
        match comp {
            "" | "." => {}
            ".." => {
                // 根のある (絶対) パスでは根より上へは出ない。相対パスでは先頭の `..` を残す。
                if parts.last().is_some_and(|l| l != "..") {
                    parts.pop();
                } else if root.is_empty() {
                    parts.push("..".to_string());
                }
            }
            c => parts.push(c.to_string()),
        }
    }
    (root, parts)
}

/// 根と要素を流儀どおりの文字列に戻す。
pub(crate) fn join_path(root: &str, parts: &[String], flavor: PathFlavor) -> String {
    let sep = flavor.sep().to_string();
    format!("{root}{}", parts.join(&sep))
}

/// 根を比べるためのキー (Windows はドライブ名・サーバー名の大文字小文字を区別しない)。
pub(crate) fn root_key(root: &str, flavor: PathFlavor) -> String {
    match flavor {
        PathFlavor::Unix => root.to_string(),
        PathFlavor::Windows => root.to_lowercase(),
    }
}
