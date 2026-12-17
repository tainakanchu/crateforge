//! macOS の自己アップデート: `.app` バンドルを丸ごと差し替えて起動し直す。
//!
//! 1. Release の `Crateforge_<ver>_<arch>.app.zip`（CI が `ditto -c -k --keepParent` で作る）を、
//!    .app と同じフォルダの隠しフォルダ `.<X>.app.update-<pid>/` に書いて `ditto -x -k` で展開する。
//!    同じボリュームに置くので、あとの rename が原子的にできる。zip crate ではなく ditto を使うのは、
//!    シンボリックリンク・実行ビット・署名 (拡張属性を含む) をそのまま戻すため。
//!    ダウンロードは、このリポジトリの Release の URL で、Release の SHA-256 と一致することを
//!    呼び出し側 (`download_and_run`) で確かめ済み。
//! 2. 展開した .app を検証する（.app が 1 つだけ・同じ実行ファイル名・同じ CFBundleIdentifier）。
//!    隔離属性 (quarantine) は念のため外す。`codesign --verify` は結果をログに残すだけにする:
//!    自己署名の証明書はユーザーの Mac では信頼されておらず、検証の結果が証明書の信頼に左右され得るため
//!    (出所と改ざんの確認は SHA-256 で行う)。
//! 3. 動いている .app を `.<X>.app.old` へ退避し、新しい .app を元のパスへ rename する（失敗したら戻す）。
//!    動いているプロセスはファイルを開いたままなので、バンドルを rename しても動き続ける。
//! 4. このプロセスの終了を待ってから `open -n` で起動し直し、`.old` を消す `/bin/sh` を切り離して起動する
//!    （このプロセスの終了は呼び出し側 `commands::updater` が行う）。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// 動いている .app バンドルのパスと、実行ファイル名 (`Contents/MacOS/<bin>`)。
pub(super) fn current_bundle() -> Result<(PathBuf, String), String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("現在の実行ファイルを取得できません: {e}"))?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let bundle = super::macos_bundle_from_exe(&exe)
        .ok_or_else(|| format!("not running inside an .app bundle: {}", exe.display()))?;
    let exe_name = exe
        .file_name()
        .ok_or("実行ファイル名を取得できません")?
        .to_string_lossy()
        .into_owned();
    Ok((bundle, exe_name))
}

/// その場で差し替えられるなら、動いている .app と実行ファイル名を返す。できなければ理由。
/// App Translocation・dmg からの起動・書き込めないフォルダ（一般ユーザーの /Applications など）は不可。
pub(super) fn updatable_bundle() -> Result<(PathBuf, String), String> {
    let (bundle, exe_name) = current_bundle()?;
    if let Some(reason) = super::macos_location_blocker(&bundle) {
        return Err(reason.to_string());
    }
    let parent = bundle
        .parent()
        .ok_or("the app bundle has no parent folder")?;
    super::probe_writable(parent)?;
    Ok((bundle, exe_name))
}

/// 中身を消すガード。展開用の一時フォルダを、成功・失敗のどちらでも片付ける。
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// コマンドを実行し、失敗なら stderr を添えて Err にする。
fn run(cmd: &mut Command, what: &str) -> Result<(), String> {
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{what} を実行できません: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{what} に失敗しました ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// .app の `Contents/Info.plist` から CFBundleIdentifier を読む。
/// `plutil -extract ... raw` は macOS 12 以降にしか無いので、古くからある PlistBuddy を使う。
fn bundle_id(app: &Path) -> Result<String, String> {
    let plist = app.join("Contents").join("Info.plist");
    let out = Command::new("/usr/libexec/PlistBuddy")
        .arg("-c")
        .arg("Print :CFBundleIdentifier")
        .arg(&plist)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("PlistBuddy を実行できません: {e}"))?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || id.is_empty() {
        return Err(format!(
            "CFBundleIdentifier を読めません: {}",
            plist.display()
        ));
    }
    Ok(id)
}

/// 展開先からただ 1 つの `*.app` を探す。
fn find_single_app(dir: &Path) -> Result<PathBuf, String> {
    let apps: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("展開先を読めません: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "app") && p.is_dir())
        .collect();
    match apps.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err("更新の zip に .app が入っていません".to_string()),
        _ => Err(format!(
            "更新の zip に .app が複数入っています ({} 個)",
            apps.len()
        )),
    }
}

/// `.app.zip` を展開・検証して動いている .app と差し替え、起動し直す。戻り値は .app のパス。
pub(super) fn apply_update(zip_bytes: &[u8]) -> Result<String, String> {
    let (bundle, exe_name) = updatable_bundle()?;
    let parent = bundle
        .parent()
        .ok_or("the app bundle has no parent folder")?
        .to_path_buf();
    let bundle_name = bundle
        .file_name()
        .ok_or("the app bundle has no name")?
        .to_string_lossy()
        .into_owned();
    let staging = parent.join(format!(".{bundle_name}.update-{}", std::process::id()));
    let old = parent.join(format!(".{bundle_name}.old"));

    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir(&staging).map_err(|e| format!("一時フォルダを作れません: {e}"))?;
    let _cleanup = RemoveOnDrop(staging.clone());

    // 1. 展開
    let zip_path = staging.join("update.zip");
    std::fs::write(&zip_path, zip_bytes).map_err(|e| format!("zip の書き込みに失敗: {e}"))?;
    let extracted = staging.join("x");
    run(
        Command::new("/usr/bin/ditto")
            .arg("-x")
            .arg("-k")
            .arg(&zip_path)
            .arg(&extracted),
        "ditto (zip の展開)",
    )?;
    let _ = std::fs::remove_file(&zip_path);

    // 2. 検証
    let new_app = find_single_app(&extracted)?;
    if !new_app
        .join("Contents")
        .join("MacOS")
        .join(&exe_name)
        .is_file()
    {
        return Err(format!(
            "新しい .app に Contents/MacOS/{exe_name} がありません"
        ));
    }
    let want = bundle_id(&bundle)?;
    let got = bundle_id(&new_app)?;
    if want != got {
        return Err(format!(
            "新しい .app の CFBundleIdentifier が違います ({got} ≠ {want})"
        ));
    }
    // ダウンロードしたファイルではないが (アプリが書いたので quarantine は付かない)、念のため外す。
    let _ = Command::new("/usr/bin/xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&new_app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    // 署名の検証はログに残すだけ (自己署名は信頼されていないため、結果で適用を止めない)。
    if let Err(e) = run(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&new_app),
        "codesign --verify",
    ) {
        crate::logging::write_line("warn", &format!("updater: {e}"));
    }

    // 3. 差し替え（同じフォルダ内の rename なので原子的）
    // `.old` の持ち主 (このプロセス) の印を先に置く。このプロセスは退避後も `.old` から動いているので、
    // 生きているあいだは別の起動の掃除 (`cleanup_stale`) に `.old` を消させない。
    let _ = std::fs::remove_dir_all(&old);
    let owner = old_owner_marker(&old, std::process::id());
    let _ = std::fs::write(&owner, b"");
    if let Err(e) = std::fs::rename(&bundle, &old) {
        let _ = std::fs::remove_file(&owner);
        return Err(rename_error("旧アプリの退避に失敗", e));
    }
    if let Err(e) = std::fs::rename(&new_app, &bundle) {
        // 失敗時はロールバックして元のアプリを残す。
        if let Err(back) = std::fs::rename(&old, &bundle) {
            // 元に戻せなかった。元のアプリは `.old` にしか無いので場所を伝える (掃除でも消さない)。
            return Err(format!(
                "{}。元に戻すこともできませんでした ({back})。元のアプリは {} にあります",
                rename_error("差し替えに失敗", e),
                old.display()
            ));
        }
        let _ = std::fs::remove_file(&owner);
        return Err(rename_error("差し替えに失敗", e));
    }

    // 4. 起動し直す。失敗しても新しい版はもう入っているのでエラーにはしない
    // (呼び出し側がこのプロセスを終えるので、次に起動すれば新しい版が動く)。
    if let Err(e) = spawn_relaunch(&bundle, &old) {
        crate::logging::write_line(
            "warn",
            &format!("updater: app replaced but relaunch failed: {e}"),
        );
    }
    Ok(bundle.to_string_lossy().into_owned())
}

/// `.old` の持ち主 (退避したプロセス) を表す印 `<old>.owner-<pid>`。
fn old_owner_marker(old: &Path, pid: u32) -> PathBuf {
    let mut name = old.as_os_str().to_owned();
    name.push(format!(".owner-{pid}"));
    PathBuf::from(name)
}

/// rename の失敗を読めるメッセージにする。macOS の「App 管理」(Ventura 以降) に止められると
/// 書き込みの確認 (probe) は通っても、.app の rename が EPERM になる。
fn rename_error(what: &str, e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        format!(
            "{what}: macOS の設定でアプリの書き換えが許可されていません（システム設定 →「プライバシーとセキュリティ」→「App 管理」）"
        )
    } else {
        format!("{what}: {e}")
    }
}

/// このプロセスの終了を待ってから新しい .app を `open -n` し、旧 .app を消すシェルを切り離して起動する。
/// 起動したときの引数 (`--server` / `--port` / `--lan` / `--data-dir` など) はそのまま渡す。
/// `open` 経由 (LaunchServices) では環境変数が渡らないので、Windows / Linux のようにロック
/// (`relaunch::WAIT_LOCK_ENV`) で待たせず、シェル側で PID の終了を待つ。
fn spawn_relaunch(bundle: &Path, old: &Path) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    Command::new("/bin/sh")
        .arg("-c")
        .arg(super::MACOS_RELAUNCH_SCRIPT)
        .arg("crateforge-relaunch")
        .arg(std::process::id().to_string())
        .arg(bundle)
        .arg(old)
        .arg("/usr/bin/open")
        .args(std::env::args_os().skip(1))
        .env_remove(crate::relaunch::WAIT_LOCK_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // このプロセスのプロセスグループから外し、終了に巻き込まれないようにする。
        .process_group(0)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("再起動に失敗: {e}"))
}

/// 前回の更新で残った `.<X>.app.update-<pid>` と `.<X>.app.old`（と持ち主の印 `.old.owner-<pid>`）を消す。
///
/// single-instance より前 (起動直後) に呼ばれるので、別のインスタンスが更新の途中のこともある。
/// - `.update-<pid>` は、その PID のプロセスが生きていれば消さない (展開・検証中)。
/// - `.old` は、持ち主の印の PID が生きていれば消さない。退避したプロセスは、終了するまで `.old`
///   から動いているため。
/// - `.<X>.app` 本体が無いときも `.old` を消さない (差し替えも巻き戻しも失敗し、元のアプリが
///   `.old` にしか無い)。
pub(super) fn cleanup_stale() {
    let Ok((bundle, _)) = current_bundle() else {
        return;
    };
    let (Some(parent), Some(name)) = (bundle.parent(), bundle.file_name()) else {
        return;
    };
    let name = name.to_string_lossy();
    let staging_prefix = format!(".{name}.update-");
    let owner_prefix = format!(".{name}.old.owner-");
    let mut live_owner = false;
    let mut dead_owners = Vec::new();
    if let Ok(entries) = std::fs::read_dir(parent) {
        for e in entries.flatten() {
            let file_name = e.file_name();
            let file_name = file_name.to_string_lossy();
            if let Some(pid) = file_name.strip_prefix(&staging_prefix) {
                if !super::pid_suffix_is_live(pid) {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            } else if let Some(pid) = file_name.strip_prefix(&owner_prefix) {
                if super::pid_suffix_is_live(pid) {
                    live_owner = true;
                } else {
                    dead_owners.push(e.path());
                }
            }
        }
    }
    if live_owner || !bundle.exists() {
        return;
    }
    let _ = std::fs::remove_dir_all(parent.join(format!(".{name}.old")));
    for marker in dead_owners {
        let _ = std::fs::remove_file(marker);
    }
}
