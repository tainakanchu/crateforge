//! 終了中の古いプロセスから次のプロセスへ起動を受け渡す (#324 の 1 / 3)。
//!
//! single-instance は、起動中のプロセスがあれば新しいプロセスの argv をそこへ転送して、新しいほうを
//! すぐ終わらせる。古いプロセスが終了の途中だと、転送された起動はどこにも届かずに消える。
//! アプリ内の更新で起動し直すとき (古いプロセスがまだ終わっていない) や、終了中に起動したときに起きる。
//!
//! 対策: 古いプロセスが次のプロセスを起動するときは、環境変数 [`WAIT_LOCK_ENV`] に、自分が起動中
//! ずっと持っている `server.lock` のパスを渡す。次のプロセスは `main` の先頭 (single-instance の
//! プラグインより前) で、そのロックが離される (= 古いプロセスが終わる) まで待つ ([`WAIT_TIMEOUT`] まで)。
//! ロックはプロセスが終わると OS が離すので、強制終了されても待ち続けることはない。
//! PID ではなくロックで待つのは、OS ごとの API (と依存) を増やさずに同じ方法で待てるため。

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// 次のプロセスが待つロックファイルのパスを渡す環境変数。
pub const WAIT_LOCK_ENV: &str = "CRATEFORGE_WAIT_LOCK";

/// 古いプロセスの終了を待つ上限。終了処理 (API サーバーの停止など) は通常 1 秒もかからない。
pub const WAIT_TIMEOUT: Duration = Duration::from_secs(10);

const POLL: Duration = Duration::from_millis(50);

/// このプロセスが持っているロックファイル (`server.lock`) のパス。デスクトップの setup でロックを
/// 取れたときに 1 回だけ設定する。
static HELD_LOCK: OnceLock<PathBuf> = OnceLock::new();

/// このプロセスが起動中ずっと持つロックファイルを覚えておく (次のプロセスに待たせるため)。
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn set_held_lock(path: PathBuf) {
    let _ = HELD_LOCK.set(path);
}

/// 自分の実行ファイル。AppImage は `$APPIMAGE` (AppImage 自体のパス。`current_exe` はマウント先の
/// 一時パスで、このプロセスが終わると消える)。
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn own_executable() -> std::io::Result<PathBuf> {
    if let Some(appimage) = own_appimage() {
        return Ok(appimage);
    }
    std::env::current_exe()
}

/// このプロセス自身が AppImage として動いているなら、その AppImage ファイルのパス (`$APPIMAGE`)。
///
/// `$APPIMAGE` / `$APPDIR` は AppImage のランタイムが設定し、子プロセスにもそのまま引き継がれる。
/// 別の AppImage (エディタやターミナル) から起動された .deb 版や `tauri dev` にも付いてくるので、
/// 値があるだけでは信用しない。次の両方を満たすときだけ自分の AppImage とみなす:
/// - `current_exe()` が `$APPDIR` (マウント先 / 展開先) の中にある
/// - `$APPIMAGE` が AppImage のマジック (オフセット 8 の `AI\x02` = type 2) を持つファイル
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn own_appimage() -> Option<PathBuf> {
    let appimage = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty())?;
    let appdir = std::env::var_os("APPDIR").filter(|v| !v.is_empty())?;
    let exe = std::env::current_exe().ok()?;
    validate_own_appimage(Path::new(&appimage), Path::new(&appdir), &exe)
}

/// [`own_appimage`] の判定 (環境変数を読まない部分)。
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn validate_own_appimage(appimage: &Path, appdir: &Path, exe: &Path) -> Option<PathBuf> {
    let exe = std::fs::canonicalize(exe).ok()?;
    let appdir = std::fs::canonicalize(appdir).ok()?;
    if !exe.starts_with(&appdir) {
        return None;
    }
    if !has_appimage_magic(appimage) {
        return None;
    }
    Some(appimage.to_path_buf())
}

/// ファイルが AppImage type 2 のマジック (ELF ヘッダのオフセット 8 に `AI\x02`) を持つか。
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
fn has_appimage_magic(path: &Path) -> bool {
    use std::io::Read as _;
    let mut head = [0u8; 11];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .map(|()| head.starts_with(b"\x7fELF") && &head[8..11] == b"AI\x02")
        .unwrap_or(false)
}

/// このプロセスの終了を待ってから動く、次のプロセスの `Command` を作る。
/// ロックを持っていなければ (ロックファイルを作れなかった環境) 待たせない (従来どおり)。
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn successor_command<I>(exe: &Path, args: I) -> std::process::Command
where
    I: IntoIterator<Item = OsString>,
{
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args);
    match HELD_LOCK.get() {
        Some(lock) => {
            cmd.env(WAIT_LOCK_ENV, lock);
        }
        None => {
            cmd.env_remove(WAIT_LOCK_ENV);
        }
    }
    cmd
}

/// `main` の先頭で呼ぶ。前のプロセスから [`WAIT_LOCK_ENV`] を受け取っていれば、そのプロセスが
/// 終わるまで待つ。環境変数は消す (このプロセスが起動する子に引き継がないため)。
pub fn wait_for_predecessor() {
    let Some(path) = std::env::var_os(WAIT_LOCK_ENV).filter(|v| !v.is_empty()) else {
        return;
    };
    // Rust 2021 では remove_var は safe。まだほかのスレッドを立てていない main の先頭で呼ぶ。
    std::env::remove_var(WAIT_LOCK_ENV);
    let path = PathBuf::from(path);
    if !wait_for_lock_release(&path, WAIT_TIMEOUT, POLL) {
        crate::elog!(
            "crateforge: the previous process did not exit within {}s; starting anyway",
            WAIT_TIMEOUT.as_secs()
        );
    }
}

/// `path` のファイルロックが離されるまで待つ。離された (またはファイルが無い・開けない) なら true、
/// `timeout` を過ぎたら false。取れたロックはすぐ離す (このあと setup で取り直す)。
pub fn wait_for_lock_release(path: &Path, timeout: Duration, poll: Duration) -> bool {
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
    else {
        return true;
    };
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                return true;
            }
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(_)) => return true,
        }
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(poll);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_appimage(path: &Path, magic: &[u8; 3]) {
        let mut bytes = b"\x7fELF\x02\x01\x01\x00".to_vec();
        bytes.extend_from_slice(magic);
        bytes.resize(64, 0);
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn own_appimage_requires_exe_under_appdir_and_magic() {
        let dir = tempfile::tempdir().unwrap();
        let appimage = dir.path().join("Crateforge_0.25.0_amd64.AppImage");
        fake_appimage(&appimage, b"AI\x02");
        let appdir = dir.path().join("mount");
        std::fs::create_dir_all(appdir.join("usr/bin")).unwrap();
        let exe = appdir.join("usr/bin/crateforge");
        std::fs::write(&exe, b"").unwrap();

        assert_eq!(
            validate_own_appimage(&appimage, &appdir, &exe),
            Some(appimage.clone())
        );

        // 別の AppImage から引き継いだ環境変数 (実行ファイルが APPDIR の外) は信用しない。
        let other_exe = dir.path().join("usr-bin-crateforge");
        std::fs::write(&other_exe, b"").unwrap();
        assert_eq!(validate_own_appimage(&appimage, &appdir, &other_exe), None);

        // AppImage のマジックが無いファイルは差し替え対象にしない。
        let not_appimage = dir.path().join("plain.bin");
        fake_appimage(&not_appimage, b"XX\x00");
        assert_eq!(validate_own_appimage(&not_appimage, &appdir, &exe), None);
        assert_eq!(
            validate_own_appimage(&dir.path().join("missing"), &appdir, &exe),
            None
        );
    }

    fn locked_file(dir: &Path) -> (PathBuf, std::fs::File) {
        let path = dir.join("server.lock");
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .unwrap();
        f.try_lock().unwrap();
        (path, f)
    }

    #[test]
    fn returns_once_the_holder_releases_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (path, holder) = locked_file(dir.path());
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(holder);
        });
        let start = Instant::now();
        assert!(wait_for_lock_release(
            &path,
            Duration::from_secs(5),
            Duration::from_millis(10)
        ));
        assert!(start.elapsed() >= Duration::from_millis(100));
        t.join().unwrap();
        // 待ったあとはロックを持っていない (setup で取り直せる)。
        assert!(crate::server_mode::acquire_lock(dir.path())
            .unwrap()
            .is_some());
    }

    #[test]
    fn gives_up_after_the_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _holder) = locked_file(dir.path());
        assert!(!wait_for_lock_release(
            &path,
            Duration::from_millis(100),
            Duration::from_millis(10)
        ));
    }

    #[test]
    fn missing_lock_file_does_not_wait() {
        let dir = tempfile::tempdir().unwrap();
        assert!(wait_for_lock_release(
            &dir.path().join("nope.lock"),
            Duration::from_secs(5),
            Duration::from_millis(10)
        ));
    }

    #[test]
    fn successor_gets_the_lock_path_only_when_held() {
        // HELD_LOCK はプロセス全体で 1 回だけ設定できるので、設定後の状態だけを確かめる。
        let lock = std::env::temp_dir().join("crateforge-test-held.lock");
        set_held_lock(lock.clone());
        let cmd = successor_command(Path::new("crateforge"), [OsString::from("--server")]);
        let env: Vec<_> = cmd.get_envs().collect();
        assert!(env
            .iter()
            .any(|(k, v)| *k == WAIT_LOCK_ENV && *v == Some(lock.as_os_str())));
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["--server"]);
    }
}
