//! スナップショットの git 同期 (#274)。
//!
//! 書き出した `<root>` で `git add -A` → 変更があれば `git commit` → upstream があれば `git push`。
//! - アプリはリポジトリを作らない (`<root>` が git リポジトリでなければエラー)。
//! - 認証はユーザーの git の資格情報に任せる (トークンをアプリで持たない)。
//! - push 前に origin が GitHub を指し `gh` が使えるなら公開範囲を確認し、PUBLIC なら push しない。

use std::path::Path;
use std::process::{Command, Output};

/// git 同期の結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitOutcome {
    /// コミットした場合の短縮ハッシュ。
    pub committed: Option<String>,
    pub pushed: bool,
    /// `gh` で判定した公開範囲 (例 "PRIVATE")。判定しなかった / できなかったら None。
    pub visibility: Option<String>,
}

fn run(program: &str, root: &Path, args: &[&str]) -> std::io::Result<Output> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(root)
        // 資格情報が無いときに対話プロンプトで固まらないようにする。
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(std::process::Stdio::null());
    crate::proc::no_window(&mut cmd);
    cmd.output()
}

fn git(root: &Path, args: &[&str]) -> Result<Output, String> {
    run("git", root, args).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "git コマンドが見つかりません。git をインストールしてください".to_string()
        } else {
            format!("git の起動に失敗しました: {e}")
        }
    })
}

/// 成功を要求する git 呼び出し。失敗時は stderr を含むエラー。
fn git_ok(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = git(root, args)?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(format!(
            "git {} に失敗しました: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// `root` が git の作業ツリー内であることを確かめる。
pub fn ensure_repo(root: &Path) -> Result<(), String> {
    const NOT_REPO: &str =
        "出力先が git リポジトリではありません。プライベートリポジトリを clone したフォルダを指定してください";
    if !root.is_dir() {
        return Err(NOT_REPO.to_string());
    }
    let out = git(root, &["rev-parse", "--is-inside-work-tree"])?;
    if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "true" {
        Ok(())
    } else {
        Err(NOT_REPO.to_string())
    }
}

/// origin の URL から GitHub の `owner/repo` を取り出す。GitHub でなければ None。
pub fn parse_github_repo(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = if let Some(r) = url.strip_prefix("git@github.com:") {
        r
    } else {
        let after_scheme = url.split_once("://").map(|(_, r)| r)?;
        // userinfo (git@ / token@) を落とす。
        let host_and_path = after_scheme.rsplit_once('@').map_or(after_scheme, |(_, r)| r);
        let (host, path) = host_and_path.split_once('/')?;
        let host = host.split(':').next().unwrap_or(host);
        if !host.eq_ignore_ascii_case("github.com") && !host.eq_ignore_ascii_case("www.github.com")
        {
            return None;
        }
        path
    };
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let mut parts = rest.split('/');
    let owner = parts.next().filter(|s| !s.is_empty())?;
    let repo = parts.next().filter(|s| !s.is_empty())?;
    if parts.next().is_some() {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

/// `gh` で公開範囲を調べる。gh が無い・判定できなければ None。
fn github_visibility(root: &Path, repo: &str) -> Option<String> {
    let out = run(
        "gh",
        root,
        &["repo", "view", repo, "--json", "visibility", "-q", ".visibility"],
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!v.is_empty()).then_some(v)
}

/// `root` 配下の変更をコミットし、upstream があれば push する。
pub fn sync(root: &Path, message: &str) -> Result<GitOutcome, String> {
    ensure_repo(root)?;
    let mut outcome = GitOutcome::default();

    // root 配下だけを対象にする (root がリポジトリのサブフォルダでも他を巻き込まない)。
    git_ok(root, &["add", "-A", "--", "."])?;
    let diff = git(root, &["diff", "--cached", "--quiet", "--", "."])?;
    match diff.status.code() {
        Some(0) => {}
        Some(1) => {
            git_ok(root, &["commit", "-q", "-m", message, "--", "."])?;
            outcome.committed = Some(git_ok(root, &["rev-parse", "--short", "HEAD"])?);
        }
        _ => {
            return Err(format!(
                "git diff に失敗しました: {}",
                String::from_utf8_lossy(&diff.stderr).trim()
            ))
        }
    }

    // upstream が無ければ push しない (ローカルの履歴だけ残す)。
    // 空のリポジトリを clone した直後は upstream の設定だけあってリモート側の ref がまだ無いので、
    // 設定の有無で判定する。
    let Ok(branch) = git_ok(root, &["symbolic-ref", "--short", "HEAD"]) else {
        return Ok(outcome); // detached HEAD
    };
    let remote_key = format!("branch.{branch}.remote");
    let remote = match git(root, &["config", "--get", &remote_key])? {
        out if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => return Ok(outcome),
    };
    if remote.is_empty() || remote == "." {
        return Ok(outcome);
    }
    // 先行コミットが無ければ push 不要 (前回 push に失敗した分は残っていればここで送る)。
    let ahead = git(root, &["rev-list", "--count", "@{u}..HEAD"])?;
    let needs_push = if ahead.status.success() {
        String::from_utf8_lossy(&ahead.stdout)
            .trim()
            .parse::<u64>()
            .unwrap_or(0)
            > 0
    } else {
        // upstream の ref がまだ無い (初回 push 前)。コミットがあれば送る。
        git(root, &["rev-parse", "--verify", "-q", "HEAD"])?.status.success()
    };
    if !needs_push {
        return Ok(outcome);
    }

    // プライバシー保護: GitHub の公開リポジトリへは push しない。
    if let Ok(url) = git_ok(root, &["remote", "get-url", &remote]) {
        if let Some(repo) = parse_github_repo(&url) {
            outcome.visibility = github_visibility(root, &repo);
            if outcome
                .visibility
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case("public"))
            {
                return Err(format!(
                    "{repo} は公開リポジトリのため push しませんでした。プライベートリポジトリを使ってください"
                ));
            }
        }
    }

    let merge_key = format!("branch.{branch}.merge");
    let merge = git_ok(root, &["config", "--get", &merge_key])
        .unwrap_or_else(|_| format!("refs/heads/{branch}"));
    let refspec = format!("HEAD:{merge}");
    git_ok(root, &["push", "-q", &remote, &refspec])?;
    outcome.pushed = true;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::parse_github_repo;

    #[test]
    fn parses_github_urls() {
        assert_eq!(
            parse_github_repo("https://github.com/me/lib-backup.git").as_deref(),
            Some("me/lib-backup")
        );
        assert_eq!(
            parse_github_repo("https://github.com/me/lib-backup").as_deref(),
            Some("me/lib-backup")
        );
        assert_eq!(
            parse_github_repo("git@github.com:me/lib-backup.git").as_deref(),
            Some("me/lib-backup")
        );
        assert_eq!(
            parse_github_repo("ssh://git@github.com/me/lib-backup.git").as_deref(),
            Some("me/lib-backup")
        );
        assert_eq!(
            parse_github_repo("https://token@github.com/me/r/").as_deref(),
            Some("me/r")
        );
    }

    #[test]
    fn non_github_urls_are_none() {
        assert_eq!(parse_github_repo("https://gitlab.com/me/r.git"), None);
        assert_eq!(parse_github_repo("/tmp/remote.git"), None);
        assert_eq!(parse_github_repo("git@example.com:me/r.git"), None);
        assert_eq!(parse_github_repo("https://github.com/me"), None);
    }
}
