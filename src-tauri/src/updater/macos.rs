//! macOS の自己アップデート: `.app` バンドルを丸ごと差し替えて起動し直す。
//!
//! 1. Release の `Crateforge_<ver>_<arch>.app.zip`（CI が `ditto -c -k --keepParent` で作る）を、
//!    .app と同じフォルダの隠しフォルダ `.<X>.app.update-<pid>/` に書いて `ditto -x -k` で展開する。
//!    同じボリュームに置くので、あとの rename が原子的にできる。zip crate ではなく ditto を使うのは、
//!    シンボリックリンク・実行ビット・署名 (拡張属性を含む) をそのまま戻すため。
//! 2. 展開した .app を検証する（.app が 1 つだけ・同じ実行ファイル名・同じ CFBundleIdentifier・
//!    `codesign --verify --deep --strict` が通る）。隔離属性 (quarantine) は念のため外す。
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
    // 壊れた・改ざんされたバンドルで置き換えない。CI は署名 (自己署名か ad-hoc) して検証済み。
    run(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&new_app),
        "署名の検証 (codesign --verify)",
    )?;

    // 3. 差し替え（同じフォルダ内の rename なので原子的）
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(&bundle, &old).map_err(|e| format!("旧アプリの退避に失敗: {e}"))?;
    if let Err(e) = std::fs::rename(&new_app, &bundle) {
        // 失敗時はロールバックして元のアプリを残す。
        let _ = std::fs::rename(&old, &bundle);
        return Err(format!("差し替えに失敗: {e}"));
    }

    // 4. 起動し直す
    spawn_relaunch(&bundle, &old)?;
    Ok(bundle.to_string_lossy().into_owned())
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

/// 前回の更新で残った `.<X>.app.old` と `.<X>.app.update-*` を消す。
pub(super) fn cleanup_stale() {
    let Ok((bundle, _)) = current_bundle() else {
        return;
    };
    let (Some(parent), Some(name)) = (bundle.parent(), bundle.file_name()) else {
        return;
    };
    let name = name.to_string_lossy();
    let _ = std::fs::remove_dir_all(parent.join(format!(".{name}.old")));
    let staging_prefix = format!(".{name}.update-");
    if let Ok(entries) = std::fs::read_dir(parent) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with(&staging_prefix) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}
