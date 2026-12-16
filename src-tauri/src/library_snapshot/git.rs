//! スナップショットの git 同期 (#274)。
//!
//! 書き出した `<root>` (リポジトリのトップ) で、スナップショットのパスだけを `git add -A` →
//! 変更があれば `git commit` → 現在のブランチに upstream の設定があれば `git push`。
//! - アプリはリポジトリを作らない (`<root>` が git リポジトリのトップでなければエラー)。
//! - 認証はユーザーの git の資格情報に任せる (トークンをアプリで持たない)。対話プロンプトは出さない。
//! - push 前に push 先が GitHub なら公開範囲を確認し (gh → 未認証の GitHub API)、公開なら push しない。
//!   公開でないと確かめられなかったとき (レート制限・タイムアウト・通信失敗) も push しない。
//! - 1 つのリポジトリには 1 台の PC から書き込む前提 (pull / merge はしない)。
//! - 子プロセスには [`CHILD_TIMEOUT`] のタイムアウトを付け、超えたら kill する。

use std::io::Read;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// git / gh の子プロセス 1 回あたりの上限時間。
pub const CHILD_TIMEOUT: Duration = Duration::from_secs(120);

/// スナップショットとして git で扱うパス (root からの相対)。これ以外はステージもコミットもしない。
pub const SNAPSHOT_PATHS: [&str; 4] = ["README.md", "index.json", "artists", "playlists"];

/// git 同期の結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitOutcome {
    /// コミットした場合の短縮ハッシュ。
    pub committed: Option<String>,
    pub pushed: bool,
    /// 判定した GitHub リポジトリの公開範囲 ("PRIVATE" / "PUBLIC" / "INTERNAL")。判定しなかった / できなかったら None。
    pub visibility: Option<String>,
    /// push したが公開範囲を判定できなかった (GitHub と分からない push 先、または未認証の API が 404 で
    /// 「公開ではない」としか分からなかった)。
    pub visibility_unknown: bool,
}

/// 子プロセスの結果 (`std::process::Output` 相当)。
struct ChildOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl ChildOutput {
    fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim().to_string()
    }
    fn stderr_str(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_string()
    }
}

fn run(program: &str, root: &Path, args: &[&str]) -> std::io::Result<ChildOutput> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(root)
        // 資格情報が無いときに対話プロンプトで固まらないようにする。
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::proc::no_window(&mut cmd);
    let mut child = cmd.spawn()?;

    // パイプが詰まらないよう別スレッドで読み切る。
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });

    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() >= CHILD_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!(
                    "{program} {} が {} 秒以内に終わらなかったため中断しました",
                    args.first().copied().unwrap_or(""),
                    CHILD_TIMEOUT.as_secs()
                ),
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    Ok(ChildOutput {
        status,
        stdout: out_reader.join().unwrap_or_default(),
        stderr: err_reader.join().unwrap_or_default(),
    })
}

fn git(root: &Path, args: &[&str]) -> Result<ChildOutput, String> {
    run("git", root, args).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            "git コマンドが見つかりません。git をインストールしてください".to_string()
        }
        std::io::ErrorKind::TimedOut => e.to_string(),
        _ => format!("git の起動に失敗しました: {e}"),
    })
}

/// 成功を要求する git 呼び出し。失敗時は stderr を含むエラー。
fn git_ok(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = git(root, args)?;
    if out.status.success() {
        Ok(out.stdout_str())
    } else {
        Err(format!(
            "git {} に失敗しました: {}",
            args.first().copied().unwrap_or(""),
            out.stderr_str()
        ))
    }
}

/// `root` が git リポジトリのトップ (作業ツリーの最上位) であることを確かめる。
pub fn ensure_repo(root: &Path) -> Result<(), String> {
    const NOT_REPO: &str =
        "出力先が git リポジトリではありません。プライベートリポジトリを clone したフォルダを指定してください";
    if !root.is_dir() {
        return Err(NOT_REPO.to_string());
    }
    let out = git(root, &["rev-parse", "--is-inside-work-tree"])?;
    if !(out.status.success() && out.stdout_str() == "true") {
        return Err(NOT_REPO.to_string());
    }
    let prefix = git_ok(root, &["rev-parse", "--show-prefix"])?;
    if !prefix.is_empty() {
        return Err(
            "出力先には git リポジトリのトップのフォルダ (clone したフォルダそのもの) を指定してください"
                .to_string(),
        );
    }
    Ok(())
}

/// push 先の URL から GitHub の `owner/repo` を取り出す。GitHub でなければ None。
///
/// 対応する形: `https://[user@]github.com/o/r(.git)`、`ssh://[user@]github.com[:port]/o/r(.git)`、
/// `ssh://git@ssh.github.com:443/o/r.git`、scp 形式 `[user@]github.com:o/r(.git)`。
pub fn parse_github_repo(url: &str) -> Option<String> {
    let url = url.trim();
    let (host, path) = if let Some((_, after_scheme)) = url.split_once("://") {
        // userinfo を落とす (パスに @ は来ない前提で、最初の / より前だけを見る)。
        let (authority, path) = after_scheme.split_once('/')?;
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = host_port.split(':').next().unwrap_or(host_port);
        (host, path)
    } else {
        // scp 形式: [user@]host:path (最初の / より前に : がある)。
        let colon = url.find(':')?;
        if url.find('/').is_some_and(|slash| slash < colon) {
            return None; // ローカルパス
        }
        let (authority, path) = (&url[..colon], &url[colon + 1..]);
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        (host, path)
    };
    let host = host.to_ascii_lowercase();
    if !matches!(
        host.as_str(),
        "github.com" | "www.github.com" | "ssh.github.com"
    ) {
        return None;
    }
    let path = path.trim_start_matches('/').trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let owner = parts.next().filter(|s| !s.is_empty())?;
    let repo = parts.next().filter(|s| !s.is_empty())?;
    if parts.next().is_some() {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

/// `gh` で公開範囲を調べる。gh が無い・判定できなければ None。
fn visibility_via_gh(root: &Path, repo: &str) -> Option<String> {
    let out = run(
        "gh",
        root,
        &[
            "repo",
            "view",
            repo,
            "--json",
            "visibility",
            "-q",
            ".visibility",
        ],
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let v = out.stdout_str().to_ascii_uppercase();
    (!v.is_empty()).then_some(v)
}

/// 未認証の GitHub API の答え。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApiVisibility {
    /// 200 で `"private": false`。
    Public,
    /// 200 で `"private": true` (未認証では通常起きない)。
    Private,
    /// 404。未認証から見えない = 公開ではない (非公開か、存在しない)。
    NotFound,
    /// それ以外 (403 のレート制限・タイムアウト・通信失敗など)。公開かどうか分からない。
    Unknown,
}

/// 未認証の GitHub API で公開範囲を調べる。
fn visibility_via_api(repo: &str) -> ApiVisibility {
    let url = format!("https://api.github.com/repos/{repo}");
    // このコマンドは同期関数なので、専用スレッドに小さなランタイムを立てて待つ
    // (呼び出し元が tokio のランタイム上かどうかに依存しない)。
    std::thread::spawn(move || -> ApiVisibility {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return ApiVisibility::Unknown;
        };
        rt.block_on(async move {
            let Ok(client) = reqwest::Client::builder()
                .user_agent("Crateforge")
                .timeout(Duration::from_secs(15))
                .build()
            else {
                return ApiVisibility::Unknown;
            };
            let Ok(resp) = client
                .get(&url)
                .header("Accept", "application/vnd.github+json")
                .send()
                .await
            else {
                return ApiVisibility::Unknown;
            };
            match resp.status() {
                reqwest::StatusCode::NOT_FOUND => ApiVisibility::NotFound,
                reqwest::StatusCode::OK => {
                    let private = resp
                        .json::<serde_json::Value>()
                        .await
                        .ok()
                        .and_then(|v| v.get("private").and_then(|p| p.as_bool()));
                    match private {
                        Some(false) => ApiVisibility::Public,
                        Some(true) => ApiVisibility::Private,
                        None => ApiVisibility::Unknown,
                    }
                }
                _ => ApiVisibility::Unknown,
            }
        })
    })
    .join()
    .unwrap_or(ApiVisibility::Unknown)
}

/// GitHub の push 先へ push してよいかの判定。
#[derive(Debug, Clone, PartialEq, Eq)]
enum PushCheck {
    /// push してよい。`visibility` は判定できた公開範囲 (404 で「公開ではない」とだけ分かったときは None)。
    Allow { visibility: Option<String> },
    /// 公開リポジトリ。push しない。
    DenyPublic,
    /// 公開でないと確かめられなかった。push しない。
    DenyUnknown,
}

/// gh の答え (`gh` が無い・失敗なら None) と、未認証 API の答え (gh で分からなかったときだけ呼ぶ) から判定する。
/// 公開でないと分かったとき (gh が PUBLIC 以外を返した / API が private / API が 404) だけ push を許す。
fn check_github_push(gh: Option<String>, api: impl FnOnce() -> ApiVisibility) -> PushCheck {
    match gh {
        Some(v) if v.eq_ignore_ascii_case("public") => PushCheck::DenyPublic,
        Some(v) => PushCheck::Allow {
            visibility: Some(v),
        },
        None => match api() {
            ApiVisibility::Public => PushCheck::DenyPublic,
            ApiVisibility::Private => PushCheck::Allow {
                visibility: Some("PRIVATE".to_string()),
            },
            ApiVisibility::NotFound => PushCheck::Allow { visibility: None },
            ApiVisibility::Unknown => PushCheck::DenyUnknown,
        },
    }
}

/// push の失敗メッセージ。リモートに別の変更がある (non-fast-forward) ときは取り込み方を添える。
fn push_error(stderr: &str) -> String {
    let mut msg = format!("git push に失敗しました: {stderr}");
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("non-fast-forward")
        || lower.contains("fetch first")
        || lower.contains("[rejected]")
    {
        msg.push_str("\nリモートに別の変更があります。git pull --rebase で取り込んでください");
    }
    msg
}

/// スナップショットのパスのうち、ディスク上にファイルがあるか git が追跡しているものだけ
/// (存在も追跡もされていないパスを pathspec に渡すと git add が失敗するため)。
fn pathspecs(root: &Path) -> Result<Vec<&'static str>, String> {
    fn has_file(p: &Path) -> bool {
        if p.is_file() {
            return true;
        }
        std::fs::read_dir(p)
            .map(|rd| rd.filter_map(|e| e.ok()).any(|e| has_file(&e.path())))
            .unwrap_or(false)
    }
    let mut out = Vec::new();
    for p in SNAPSHOT_PATHS {
        if has_file(&root.join(p)) || !git_ok(root, &["ls-files", "--", p])?.is_empty() {
            out.push(p);
        }
    }
    Ok(out)
}

/// スナップショットの変更をコミットし、upstream があれば push する。
pub fn sync(root: &Path, message: &str) -> Result<GitOutcome, String> {
    ensure_repo(root)?;
    let mut outcome = GitOutcome::default();

    // detached HEAD ならコミットも push もしない (エラーにはしない)。
    let Ok(branch) = git_ok(root, &["symbolic-ref", "--short", "-q", "HEAD"]) else {
        return Ok(outcome);
    };

    let specs = pathspecs(root)?;
    if !specs.is_empty() {
        let mut add: Vec<&str> = vec!["add", "-A", "--"];
        add.extend(&specs);
        git_ok(root, &add)?;
        let mut diff: Vec<&str> = vec!["diff", "--cached", "--quiet", "--"];
        diff.extend(&specs);
        let diff_out = git(root, &diff)?;
        match diff_out.status.code() {
            Some(0) => {}
            Some(1) => {
                let mut commit: Vec<&str> = vec![
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-q",
                    "-m",
                    message,
                    "--",
                ];
                commit.extend(&specs);
                git_ok(root, &commit)?;
                outcome.committed = Some(git_ok(root, &["rev-parse", "--short", "HEAD"])?);
            }
            _ => {
                return Err(format!(
                    "git diff に失敗しました: {}",
                    diff_out.stderr_str()
                ))
            }
        }
    }

    // upstream が無ければ push しない (ローカルの履歴だけ残す)。
    // 空のリポジトリを clone した直後は upstream の設定だけあってリモート側の ref がまだ無いので、
    // 設定の有無で判定する。
    let remote_key = format!("branch.{branch}.remote");
    let remote = match git(root, &["config", "--get", &remote_key])? {
        out if out.status.success() => out.stdout_str(),
        _ => return Ok(outcome),
    };
    if remote.is_empty() || remote == "." {
        return Ok(outcome);
    }
    // 先行コミットが無ければ push 不要 (前回 push に失敗した分は残っていればここで送る)。
    let ahead = git(root, &["rev-list", "--count", "@{u}..HEAD"])?;
    let needs_push = if ahead.status.success() {
        ahead.stdout_str().parse::<u64>().unwrap_or(0) > 0
    } else {
        // upstream の ref がまだ無い (初回 push 前)。コミットがあれば送る。
        git(root, &["rev-parse", "--verify", "-q", "HEAD"])?
            .status
            .success()
    };
    if !needs_push {
        return Ok(outcome);
    }

    // プライバシー保護: GitHub の公開リポジトリへは push しない。push 先 URL (pushurl 優先) で判定する。
    // 公開でないと確かめられなかったとき (レート制限・タイムアウト・通信失敗) も push しない。
    // GitHub と分からない push 先 (他のホスト、ssh の Host エイリアス) は確認せずに push する。
    let push_url = git_ok(root, &["remote", "get-url", "--push", &remote]).unwrap_or_default();
    if let Some(repo) = parse_github_repo(&push_url) {
        match check_github_push(visibility_via_gh(root, &repo), || visibility_via_api(&repo)) {
            PushCheck::Allow { visibility } => outcome.visibility = visibility,
            PushCheck::DenyPublic => {
                return Err(format!(
                    "{repo} は公開リポジトリのため push しませんでした。プライベートリポジトリを使ってください"
                ));
            }
            PushCheck::DenyUnknown => {
                return Err(format!(
                    "{repo} の公開範囲を確認できなかったため push しませんでした (変更はローカルにコミット済みで、次回確認できたときに push します)。\
                     ネットワークを確認するか、gh (GitHub CLI) をインストールして gh auth login してください"
                ));
            }
        }
    }
    outcome.visibility_unknown = outcome.visibility.is_none();

    let merge_key = format!("branch.{branch}.merge");
    let merge = git_ok(root, &["config", "--get", &merge_key])
        .unwrap_or_else(|_| format!("refs/heads/{branch}"));
    let refspec = format!("HEAD:{merge}");
    let push = git(root, &["push", "-q", &remote, &refspec])?;
    if !push.status.success() {
        return Err(push_error(&push.stderr_str()));
    }
    outcome.pushed = true;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::{check_github_push, parse_github_repo, push_error, ApiVisibility, PushCheck};

    #[test]
    fn parses_github_urls() {
        let cases = [
            "https://github.com/me/lib-backup.git",
            "https://github.com/me/lib-backup",
            "https://token@github.com/me/lib-backup/",
            "https://GitHub.com/me/lib-backup.git",
            "git@github.com:me/lib-backup.git",
            "me@github.com:me/lib-backup.git",
            "github.com:me/lib-backup",
            "ssh://git@github.com/me/lib-backup.git",
            "ssh://git@ssh.github.com:443/me/lib-backup.git",
            "ssh://github.com:22/me/lib-backup",
        ];
        for url in cases {
            assert_eq!(
                parse_github_repo(url).as_deref(),
                Some("me/lib-backup"),
                "{url}"
            );
        }
    }

    #[test]
    fn non_github_urls_are_none() {
        assert_eq!(parse_github_repo("https://gitlab.com/me/r.git"), None);
        assert_eq!(parse_github_repo("/tmp/remote.git"), None);
        assert_eq!(parse_github_repo("./dir:with/colon"), None);
        assert_eq!(parse_github_repo("git@example.com:me/r.git"), None);
        assert_eq!(parse_github_repo("https://github.com/me"), None);
        assert_eq!(parse_github_repo("https://github.example.com/me/r"), None);
        assert_eq!(parse_github_repo("file:///srv/github.com/me/r"), None);
    }

    #[test]
    fn github_push_is_allowed_only_when_known_not_public() {
        let never = || -> ApiVisibility { panic!("gh が答えたら API は呼ばない") };
        assert_eq!(
            check_github_push(Some("PRIVATE".into()), never),
            PushCheck::Allow {
                visibility: Some("PRIVATE".into())
            }
        );
        assert_eq!(
            check_github_push(Some("INTERNAL".into()), never),
            PushCheck::Allow {
                visibility: Some("INTERNAL".into())
            }
        );
        assert_eq!(
            check_github_push(Some("Public".into()), never),
            PushCheck::DenyPublic
        );
        // gh で分からないときは未認証 API。
        assert_eq!(
            check_github_push(None, || ApiVisibility::Public),
            PushCheck::DenyPublic
        );
        assert_eq!(
            check_github_push(None, || ApiVisibility::Private),
            PushCheck::Allow {
                visibility: Some("PRIVATE".into())
            }
        );
        // 404 = 未認証から見えない = 公開ではない。
        assert_eq!(
            check_github_push(None, || ApiVisibility::NotFound),
            PushCheck::Allow { visibility: None }
        );
        // レート制限・タイムアウト・通信失敗: 確かめられないので push しない。
        assert_eq!(
            check_github_push(None, || ApiVisibility::Unknown),
            PushCheck::DenyUnknown
        );
    }

    #[test]
    fn push_error_hints_rebase_only_for_non_fast_forward() {
        let nff = push_error(" ! [rejected]        HEAD -> main (fetch first)");
        assert!(nff.contains("git pull --rebase"));
        let auth = push_error("fatal: Authentication failed");
        assert!(!auth.contains("git pull --rebase"));
    }
}
