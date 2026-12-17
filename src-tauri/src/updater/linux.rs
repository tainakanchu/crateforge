//! Linux (AppImage) の自己アップデート: AppImage ファイルを差し替えて起動し直す。
//!
//! 自分の AppImage として動いているとき (`relaunch::own_appimage`: 実行ファイルが `$APPDIR` の中にあり、
//! `$APPIMAGE` が AppImage のマジックを持つ。そのフォルダに書ける) だけ対象。別の AppImage から
//! 引き継いだ `$APPIMAGE` で、その AppImage を上書きしないため。
//! .deb で入れた場合はパッケージマネージャの管理下なので差し替えない (リリースページへ案内する)。
//!
//! 1. 新しい AppImage を同じフォルダの隠しファイル `.<name>.new-<pid>` に書き (同じファイルシステム)、
//!    元のファイルのモードを引き継ぐ (所有者の実行ビットは必ず立てる)。ダウンロードは Release の
//!    SHA-256 と一致することを呼び出し側で確かめ済みで、ここでも ELF + AppImage のマジックを確かめる。
//! 2. `$APPIMAGE` へ rename して原子的に置き換える。ファイル名 (版を含むことが多い
//!    `Crateforge_0.25.0_amd64.AppImage`) はそのまま使う。デスクトップのショートカットや
//!    ランチャーの登録を壊さないため。
//!    動いている AppImage は、ランタイムが自分のファイルを開いたまま squashfs を FUSE で
//!    マウントしている (`APPIMAGE_EXTRACT_AND_RUN` なら展開済みのコピーで動いている) ので、
//!    パスを置き換えても古い inode は開いている限り残り、このプロセスは動き続ける。
//! 3. 新しい `$APPIMAGE` を同じ引数で起動する。新しいプロセスは `main` の先頭で、このプロセスが
//!    持っているロックが離される (= このプロセスが終わる) まで待つ (`relaunch::successor_command`)。
//!    終了中のこのプロセスへ single-instance で転送されて消えないように (#324)。

use std::io::Write as _;
use std::path::{Path, PathBuf};

/// 動いている AppImage のパス (`$APPIMAGE`)。自分の AppImage として動いていなければ理由。
fn current_appimage() -> Result<PathBuf, String> {
    crate::relaunch::own_appimage()
        .ok_or_else(|| "not running as an AppImage (e.g. installed from the .deb)".to_string())
}

/// その場で差し替えられるなら、動いている AppImage のパスを返す。できなければ理由。
pub(super) fn updatable_appimage() -> Result<PathBuf, String> {
    let path = current_appimage()?;
    let dir = path.parent().ok_or("the AppImage has no parent folder")?;
    super::probe_writable(dir)?;
    Ok(path)
}

fn temp_prefix(name: &str) -> String {
    format!(".{name}.new-")
}

/// `target` を `bytes` で原子的に置き換える。同じフォルダの一時ファイルに書き、元のモード
/// (所有者の実行ビットは必ず立てる。元が読めなければ 0755) にして rename し、フォルダを fsync する。
/// 失敗したら一時ファイルを消す (`target` は元のまま)。
fn replace_file(target: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let dir = target.parent().ok_or("the AppImage has no parent folder")?;
    let name = target
        .file_name()
        .ok_or("the AppImage has no file name")?
        .to_string_lossy()
        .into_owned();
    let tmp = dir.join(format!("{}{}", temp_prefix(&name), std::process::id()));

    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        let mode = std::fs::metadata(target)
            .map(|m| m.permissions().mode() & 0o7777)
            .unwrap_or(0o755)
            | 0o100;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&tmp, target)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("AppImage の差し替えに失敗: {e}"));
    }
    // rename を電源断などでも残すため、フォルダのエントリも書き出す (失敗しても差し替えは済んでいる)。
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// 新しい AppImage で `$APPIMAGE` を置き換え、起動し直す。戻り値は AppImage のパス。
pub(super) fn apply_update(bytes: &[u8]) -> Result<String, String> {
    super::validate_appimage_bytes(bytes)?;
    let target = updatable_appimage()?;
    replace_file(&target, bytes)?;

    // 新しい AppImage を起動（現プロセスは呼び出し側で終了する）。起動したときの引数をそのまま渡す。
    // 起動に失敗しても新しい版はもう入っているので、エラーにはしない (終了後に手動で起動すれば新しい版)。
    if let Err(e) = crate::relaunch::successor_command(&target, std::env::args_os().skip(1)).spawn()
    {
        crate::logging::write_line(
            "warn",
            &format!("updater: AppImage replaced but relaunch failed: {e}"),
        );
    }
    Ok(target.to_string_lossy().into_owned())
}

/// 前回の更新で残った書き込み途中の `.<name>.new-<pid>` を消す。
/// single-instance より前に呼ばれるので、まだ動いているプロセス (別インスタンスが更新中) の
/// 一時ファイルは消さない。
pub(super) fn cleanup_stale() {
    let Ok(path) = current_appimage() else {
        return;
    };
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let prefix = temp_prefix(&name.to_string_lossy());
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let file_name = e.file_name();
            let file_name = file_name.to_string_lossy();
            let Some(pid) = file_name.strip_prefix(&prefix) else {
                continue;
            };
            if !super::pid_suffix_is_live(pid) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// 動いている AppImage を開いたまま置き換えても、開いている側は古い中身を読めること
    /// (= 動いているプロセスは影響を受けない) と、新しい中身・0755・一時ファイルなしになること。
    #[test]
    fn replaces_file_atomically_keeping_open_handles() {
        use std::io::Read as _;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("Crateforge_0.25.0_amd64.AppImage");
        std::fs::write(&target, b"old contents").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o750)).unwrap();
        let mut running = std::fs::File::open(&target).unwrap();

        replace_file(&target, b"new contents").unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), b"new contents");
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        // 元のモードを引き継ぐ。
        assert_eq!(mode, 0o750);
        let mut old = String::new();
        running.read_to_string(&mut old).unwrap();
        assert_eq!(old, "old contents");
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".new-"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn replace_sets_owner_exec_bit() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("Crateforge.AppImage");
        std::fs::write(&target, b"old").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        replace_file(&target, b"new").unwrap();
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o740);
    }

    #[test]
    fn failed_replace_keeps_target_and_removes_temp() {
        let dir = tempfile::tempdir().unwrap();
        // 置き換え先がディレクトリだと rename が失敗する。
        let target = dir.path().join("Crateforge.AppImage");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep"), b"x").unwrap();
        assert!(replace_file(&target, b"new").is_err());
        assert!(target.join("keep").exists());
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["Crateforge.AppImage".to_string()]);
    }
}
