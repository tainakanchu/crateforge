//! GitHub Releases ベースの軽量アップデートチェック。
//!
//! `tauri-plugin-updater` を使わない単純版: 起動時に `GET /repos/.../releases/latest`
//! を叩き、`tag_name` を `Cargo.toml` のバージョンと比較する。利用可能なら
//! HTML URL とタグ名を返し、フロントが「アップデートする / あとで」ダイアログを出す。
//!
//! その場で差し替えて再起動できる OS:
//! - Windows: `*_portable.zip` の exe を差し替える（インストーラ必須版はインストーラを起動）。
//! - macOS: `*_<arch>.app.zip` の .app バンドルを丸ごと差し替える（[`macos`]）。
//! - Linux: AppImage で動いているときだけ、`*_<arch>.AppImage` で AppImage ファイルを差し替える（[`linux`]）。
//!   .deb で入れた場合は差し替えず、リリースページを開く。

use serde::Serialize;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

const RELEASES_API: &str = "https://api.github.com/repos/tainakanchu/crateforge/releases/latest";
const USER_AGENT: &str = concat!("Crateforge/", env!("CARGO_PKG_VERSION"), " (update-check)");

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub available: bool,
    pub current_version: String,
    pub latest_version: String,
    pub release_url: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    /// この OS 向けの直接ダウンロード URL (見つからない・その場で更新できなければ None)。
    /// Windows はポータブル zip かインストーラ、macOS は `.app.zip`、Linux は `.AppImage` を指す。
    pub download_url: Option<String>,
    /// ポータブル運用（exe の隣に portable.txt がある）か。
    pub portable: bool,
    /// 選んだ更新がインストーラ無しのその場差し替え（再起動のみ）か。
    /// Windows の portable zip・macOS の `.app.zip`・Linux の `.AppImage` が該当する。
    pub self_replace: bool,
}

#[derive(Debug, serde::Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    name: Option<String>,
    body: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, serde::Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

/// 実行ファイルの隣に `portable.txt` があればポータブル運用とみなす。
pub fn is_portable() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("portable.txt")))
        .map(|m| m.exists())
        .unwrap_or(false)
}

/// その URL がポータブル zip を指すか（自己差し替え対象か）。
pub fn is_portable_zip_url(url: &str) -> bool {
    let u = url.to_lowercase();
    u.ends_with("_portable.zip") || (u.contains("portable") && u.ends_with(".zip"))
}

/// その URL が macOS の更新用 `.app.zip`（.app バンドルを ditto で固めたもの）を指すか。
pub fn is_macos_app_zip_url(url: &str) -> bool {
    url.to_lowercase().ends_with(".app.zip")
}

/// その URL が Linux の AppImage を指すか。
pub fn is_appimage_url(url: &str) -> bool {
    url.to_lowercase().ends_with(".appimage")
}

/// 選んだ URL がインストーラ無しのその場差し替え（再起動のみ）になるか。
fn is_self_replace_url(url: &str) -> bool {
    is_portable_zip_url(url) || is_macos_app_zip_url(url) || is_appimage_url(url)
}

/// リリース body に `[installer-required]` マーカーがあれば true。
/// その版は exe 単純差し替えでは不足するため、インストーラ経由に強制する安全弁
/// （将来 exe 以外の同梱物が増えた版で立てる運用）。
fn body_requires_installer(body: Option<&str>) -> bool {
    body.map(|b| b.to_lowercase().contains("[installer-required]"))
        .unwrap_or(false)
}

/// Windows 向けの資産選択（純粋関数・クロスプラットフォームでテスト可能）。
/// ポータブル運用、または installer 必須でない通常更新は `*_portable.zip` を優先
/// （= その場で exe 差し替え・インストーラ不要）。zip が無い / installer 必須なら
/// インストーラ（setup → msi → exe）にフォールバックする。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn select_windows_asset(
    assets: &[GhAsset],
    portable: bool,
    installer_required: bool,
) -> Option<String> {
    let find = |pred: &dyn Fn(&str) -> bool| {
        assets
            .iter()
            .find(|a| pred(&a.name.to_lowercase()))
            .map(|a| a.browser_download_url.clone())
    };
    if portable || !installer_required {
        if let Some(z) = find(&|n| is_portable_zip_url(n)) {
            return Some(z);
        }
    }
    find(&|n| n.ends_with("-setup.exe") || n.contains("setup"))
        .or_else(|| find(&|n| n.ends_with(".msi")))
        .or_else(|| find(&|n| n.ends_with(".exe")))
}

/// macOS のリリース資産名に入るアーキテクチャ名 (Tauri の dmg と同じ: `aarch64` / `x64`)。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_arch_token(arch: &str) -> &str {
    match arch {
        "x86_64" => "x64",
        other => other,
    }
}

/// macOS 向けの資産選択（純粋関数）。このアーキテクチャの `*.app.zip` を選ぶ。
/// dmg は手動ダウンロード用なので選ばない。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn select_macos_asset(assets: &[GhAsset], arch: &str) -> Option<String> {
    let arch = arch.to_lowercase();
    assets
        .iter()
        .find(|a| {
            let n = a.name.to_lowercase();
            is_macos_app_zip_url(&n) && n.contains(&arch)
        })
        .map(|a| a.browser_download_url.clone())
}

/// Linux のリリース資産名に入るアーキテクチャ名 (Tauri の AppImage と同じ: `amd64` / `aarch64`)。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn linux_arch_token(arch: &str) -> &str {
    match arch {
        "x86_64" => "amd64",
        other => other,
    }
}

/// Linux 向けの資産選択（純粋関数）。このアーキテクチャの `*.AppImage` を選ぶ。
/// .deb はパッケージマネージャの管理下なので選ばない。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn select_linux_asset(assets: &[GhAsset], arch: &str) -> Option<String> {
    let arch = arch.to_lowercase();
    assets
        .iter()
        .find(|a| {
            let n = a.name.to_lowercase();
            is_appimage_url(&n) && n.contains(&arch)
        })
        .map(|a| a.browser_download_url.clone())
}

/// この OS 向けのダウンロード資産を選ぶ。
/// macOS / Linux は、その場で差し替えられる配置のときだけ URL を返す (そうでなければ None で、
/// フロントはリリースページを開く)。`[installer-required]` は Windows の exe 単体差し替え向けの
/// 安全弁なので、バンドル / AppImage を丸ごと差し替える macOS / Linux では見ない。
fn pick_asset(assets: &[GhAsset], portable: bool, installer_required: bool) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        select_windows_asset(assets, portable, installer_required)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (portable, installer_required);
        let url = select_macos_asset(assets, macos_arch_token(std::env::consts::ARCH))?;
        match macos::updatable_bundle() {
            Ok(_) => Some(url),
            Err(reason) => {
                log_self_update_unavailable(&reason);
                None
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = (portable, installer_required);
        let url = select_linux_asset(assets, linux_arch_token(std::env::consts::ARCH))?;
        match linux::updatable_appimage() {
            Ok(_) => Some(url),
            Err(reason) => {
                log_self_update_unavailable(&reason);
                None
            }
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (assets, portable, installer_required);
        None
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn log_self_update_unavailable(reason: &str) {
    crate::logging::write_line(
        "info",
        &format!("updater: in-app update unavailable, falling back to the release page: {reason}"),
    );
}

/// `dir` にファイルを作れるか (= 差し替え・退避の rename ができるか) を、実際に一時ディレクトリを
/// 作って消して確かめる。権限ビットだけでは ACL や読み取り専用ボリュームを判定できないため。
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn probe_writable(dir: &std::path::Path) -> Result<(), String> {
    let probe = dir.join(format!(".crateforge-write-test-{}", std::process::id()));
    match std::fs::create_dir(&probe) {
        Ok(()) => {
            let _ = std::fs::remove_dir(&probe);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_dir(&probe);
            Ok(())
        }
        Err(e) => Err(format!("{} に書き込めません: {e}", dir.display())),
    }
}

/// macOS: 実行ファイル `<X>.app/Contents/MacOS/<bin>` から .app バンドル `<X>.app` を求める
/// （純粋関数）。.app の中で動いていなければ None。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_bundle_from_exe(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()? != "MacOS" {
        return None;
    }
    let contents = macos_dir.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    let bundle = contents.parent()?;
    if bundle.extension()? != "app" {
        return None;
    }
    Some(bundle.to_path_buf())
}

/// macOS: その場で差し替えてはいけない置き場所なら理由を返す（純粋関数）。
/// - App Translocation: 隔離属性 (quarantine) 付きのまま「ダウンロード」などから起動すると、
///   読み取り専用のランダムなパスへ複製されて動く。そこを差し替えても元の .app は変わらない。
/// - `/Volumes/` 配下: dmg をマウントしたまま中の .app を起動している（読み取り専用）。
///   外付けディスクに置いた .app もここに入るが、安全側に倒してリリースページへ案内する。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_location_blocker(bundle: &std::path::Path) -> Option<&'static str> {
    let s = bundle.to_string_lossy();
    if s.contains("/AppTranslocation/") {
        return Some(
            "the app runs translocated (quarantined); move it to /Applications and start it again",
        );
    }
    if s.starts_with("/Volumes/") {
        return Some("the app runs from a mounted volume (e.g. the dmg)");
    }
    None
}

/// macOS: 差し替え後に新しい .app を起動し直す `/bin/sh -c` のスクリプト。
/// 引数: `$1` = 待つ PID（このプロセス）, `$2` = .app のパス, `$3` = 退避した旧 .app,
/// `$4` = `open` コマンド（テストで差し替えるため）, `$5...` = アプリに渡す元の引数。
/// 引数は文字列に埋め込まず位置引数で渡すので、空白や記号を含んでいても壊れない。
/// このプロセスが終わるまで（最大 30 秒）待ってから `open -n` する。先に起動すると、終了中の
/// このプロセスへ single-instance で転送されて消えるため (#324)。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MACOS_RELAUNCH_SCRIPT: &str = r#"pid="$1"; bundle="$2"; old="$3"; open_bin="$4"; shift 4
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 300 ]; do
  sleep 0.1
  i=$((i + 1))
done
if [ "$#" -gt 0 ]; then
  "$open_bin" -n "$bundle" --args "$@"
else
  "$open_bin" -n "$bundle"
fi
rm -rf "$old"
"#;

/// Linux: AppImage として妥当そうか（ELF で始まり、極端に小さくない）を確かめる（純粋関数）。
/// 404 の HTML やエラー応答などで AppImage を壊さないための最低限の確認。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn validate_appimage_bytes(bytes: &[u8]) -> Result<(), String> {
    const MIN_SIZE: usize = 1024 * 1024;
    if !bytes.starts_with(b"\x7fELF") {
        return Err("ダウンロードしたファイルが AppImage (ELF) ではありません".to_string());
    }
    if bytes.len() < MIN_SIZE {
        return Err(format!(
            "ダウンロードした AppImage が小さすぎます ({} bytes)",
            bytes.len()
        ));
    }
    Ok(())
}

pub async fn check_for_update() -> Result<UpdateInfo, String> {
    let portable = is_portable();
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("HTTP client init failed: {}", e))?;

    let resp = client
        .get(RELEASES_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Release check request failed: {}", e))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(UpdateInfo {
            available: false,
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            latest_version: String::new(),
            release_url: String::new(),
            release_notes: String::new(),
            published_at: None,
            download_url: None,
            portable,
            self_replace: false,
        });
    }
    if !resp.status().is_success() {
        return Err(format!("GitHub API returned {}", resp.status()));
    }

    let rel: GhRelease = resp
        .json()
        .await
        .map_err(|e| format!("Invalid release JSON: {}", e))?;

    if rel.draft || rel.prerelease {
        return Ok(UpdateInfo {
            available: false,
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            latest_version: rel.tag_name,
            release_url: rel.html_url,
            release_notes: rel.body.unwrap_or_default(),
            published_at: rel.published_at,
            download_url: None,
            portable,
            self_replace: false,
        });
    }

    let current = env!("CARGO_PKG_VERSION").to_string();
    let latest_clean = rel.tag_name.trim_start_matches('v').to_string();
    let available = is_newer(&latest_clean, &current);
    let installer_required = body_requires_installer(rel.body.as_deref());
    let download_url = pick_asset(&rel.assets, portable, installer_required);
    let self_replace = download_url
        .as_deref()
        .map(is_self_replace_url)
        .unwrap_or(false);

    Ok(UpdateInfo {
        available,
        current_version: current,
        latest_version: rel.tag_name,
        release_url: rel.html_url,
        release_notes: rel.name.unwrap_or_default() + "\n\n" + &rel.body.unwrap_or_default(),
        published_at: rel.published_at,
        download_url,
        portable,
        self_replace,
    })
}

/// 更新をダウンロードして適用する。
/// - その場差し替え (Windows の portable zip / macOS の `.app.zip` / Linux の AppImage):
///   差し替えて新しいプロセスを起動する (新しいプロセスはこのプロセスの終了を待つ)。戻り値は差し替えたパス。
/// - インストーラ (Windows のみ): 一時ファイルに保存して起動する。戻り値は保存先パス。
///
/// どちらも、このプロセスの終了は呼び出し側 (`commands::updater`) が行う。
pub async fn download_and_run(url: &str) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        // AppImage / .app.zip は数十〜百 MB あるので、遅い回線でも切れないよう長めにとる。
        .timeout(std::time::Duration::from_secs(600))
        .build()
        .map_err(|e| format!("HTTP client init failed: {}", e))?;

    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Download request failed: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("Download returned {}", resp.status()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Reading download failed: {}", e))?;

    // macOS: .app バンドルを丸ごと差し替えて再起動する。
    if is_macos_app_zip_url(url) {
        #[cfg(target_os = "macos")]
        {
            return macos::apply_update(&bytes);
        }
        #[cfg(not(target_os = "macos"))]
        {
            return Err("App bundle self-update is only supported on macOS".to_string());
        }
    }

    // Linux: AppImage ファイルを差し替えて再起動する。
    if is_appimage_url(url) {
        #[cfg(target_os = "linux")]
        {
            return linux::apply_update(&bytes);
        }
        #[cfg(not(target_os = "linux"))]
        {
            return Err("AppImage self-update is only supported on Linux".to_string());
        }
    }

    // ポータブル zip なら exe を自己差し替えして再起動する。
    if is_portable_zip_url(url) {
        #[cfg(target_os = "windows")]
        {
            return apply_portable_update(&bytes);
        }
        #[cfg(not(target_os = "windows"))]
        {
            return Err("Portable self-update is only supported on Windows".to_string());
        }
    }

    let fname = url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("crateforge-setup.exe");
    let path = std::env::temp_dir().join(fname);
    std::fs::write(&path, &bytes).map_err(|e| format!("Saving installer failed: {}", e))?;

    launch_installer(&path)?;
    Ok(path.to_string_lossy().to_string())
}

/// ポータブル運用の自己アップデート。zip から `crateforge.exe` を取り出し、
/// 実行中の exe を `.old` へ退避してから差し替え、新しい exe を起動する。
/// （実行中の exe はリネーム可能。`.old` は次回起動時に掃除する。）
#[cfg(target_os = "windows")]
fn apply_portable_update(zip_bytes: &[u8]) -> Result<String, String> {
    use std::io::Read;

    let cur =
        std::env::current_exe().map_err(|e| format!("現在の実行ファイルを取得できません: {e}"))?;
    let dir = cur
        .parent()
        .ok_or("実行ファイルのフォルダを取得できません")?;

    // zip から crateforge.exe を取り出す。
    let reader = std::io::Cursor::new(zip_bytes);
    let mut zip = zip::ZipArchive::new(reader).map_err(|e| format!("zip を開けません: {e}"))?;
    let mut idx = None;
    for i in 0..zip.len() {
        let name = {
            let f = zip.by_index(i).map_err(|e| e.to_string())?;
            f.name()
                .map_err(|e| e.to_string())?
                .replace('\\', "/")
                .to_lowercase()
        };
        if name.ends_with("crateforge.exe") {
            idx = Some(i);
            break;
        }
    }
    let i = idx.ok_or("zip 内に crateforge.exe が見つかりません")?;
    let mut new_bytes = Vec::new();
    zip.by_index(i)
        .map_err(|e| e.to_string())?
        .read_to_end(&mut new_bytes)
        .map_err(|e| e.to_string())?;

    let new_exe = dir.join("crateforge.new.exe");
    let old_exe = dir.join("crateforge.old.exe");
    std::fs::write(&new_exe, &new_bytes)
        .map_err(|e| format!("新しい実行ファイルの書き込みに失敗: {e}"))?;

    let _ = std::fs::remove_file(&old_exe);
    std::fs::rename(&cur, &old_exe).map_err(|e| format!("旧 exe の退避に失敗: {e}"))?;
    if let Err(e) = std::fs::rename(&new_exe, &cur) {
        // 失敗時はロールバックして整合性を保つ。
        let _ = std::fs::rename(&old_exe, &cur);
        return Err(format!("差し替えに失敗: {e}"));
    }

    // 新しい exe を起動（現プロセスは呼び出し側で終了する）。起動したときの引数
    // (`--server` / `--port` / `--lan` / `--data-dir` など) をそのまま渡す。新しいプロセスは
    // このプロセスが終わるのを待ってから起動する (終了中のこのプロセスへ single-instance で
    // 転送されて消えないように。#324)。
    crate::relaunch::successor_command(&cur, std::env::args_os().skip(1))
        .spawn()
        .map_err(|e| format!("再起動に失敗: {e}"))?;
    Ok(cur.to_string_lossy().to_string())
}

/// 起動時に、前回のポータブル更新で残った `crateforge.old.exe` を掃除する。
#[cfg(target_os = "windows")]
pub fn cleanup_stale() {
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let _ = std::fs::remove_file(dir.join("crateforge.old.exe"));
            let _ = std::fs::remove_file(dir.join("crateforge.new.exe"));
        }
    }
}

/// 起動時に、前回の更新で残った旧 .app (`.Crateforge.app.old`) と展開途中のもの
/// (`.Crateforge.app.update-*`) を掃除する。
#[cfg(target_os = "macos")]
pub fn cleanup_stale() {
    macos::cleanup_stale();
}

/// 起動時に、前回の更新で残った書き込み途中の AppImage (`.<name>.new-*`) を掃除する。
#[cfg(target_os = "linux")]
pub fn cleanup_stale() {
    linux::cleanup_stale();
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub fn cleanup_stale() {}

#[cfg(target_os = "windows")]
fn launch_installer(path: &std::path::Path) -> Result<(), String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let spawn = if ext == "msi" {
        std::process::Command::new("msiexec")
            .arg("/i")
            .arg(path)
            .spawn()
    } else {
        std::process::Command::new(path).spawn()
    };
    spawn
        .map(|_| ())
        .map_err(|e| format!("Launching installer failed: {}", e))
}

#[cfg(not(target_os = "windows"))]
fn launch_installer(_path: &std::path::Path) -> Result<(), String> {
    Err("Direct install is only supported on Windows".to_string())
}

/// `a > b` を SemVer 風の比較で判定 (suffix は無視)。
fn is_newer(a: &str, b: &str) -> bool {
    let pa = parse_semver(a);
    let pb = parse_semver(b);
    pa > pb
}

fn parse_semver(s: &str) -> (u64, u64, u64) {
    // Strip pre-release / build metadata after a '-' or '+' (e.g. "0.2.0-beta.1").
    let base = s.split(|c| c == '-' || c == '+').next().unwrap_or(s);
    let mut parts = base.split('.');
    let major = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_compares() {
        assert!(is_newer("0.0.2", "0.0.1"));
        assert!(is_newer("0.1.0", "0.0.99"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.0.1", "0.0.1"));
        assert!(!is_newer("0.0.0", "0.0.1"));
    }

    #[test]
    fn ignores_prerelease_suffix() {
        // "0.2.0-beta.1" is parsed as 0.2.0, so equal to "0.2.0".
        assert!(!is_newer("0.2.0-beta.1", "0.2.0"));
    }

    fn asset(name: &str) -> GhAsset {
        GhAsset {
            name: name.to_string(),
            browser_download_url: format!("https://example.test/{name}"),
        }
    }

    #[test]
    fn select_prefers_portable_zip_for_installed() {
        let assets = vec![
            asset("Crateforge_0.6.3_x64-setup.exe"),
            asset("Crateforge_0.6.3_x64_portable.zip"),
            asset("Crateforge_0.6.3_x64_en-US.msi"),
        ];
        let url = select_windows_asset(&assets, false, false).unwrap();
        assert!(url.ends_with("_portable.zip"), "got {url}");
    }

    #[test]
    fn select_forces_installer_when_required() {
        let assets = vec![
            asset("Crateforge_0.6.3_x64-setup.exe"),
            asset("Crateforge_0.6.3_x64_portable.zip"),
        ];
        let url = select_windows_asset(&assets, false, true).unwrap();
        assert!(url.contains("setup"), "got {url}");
    }

    #[test]
    fn select_portable_prefers_zip_even_if_installer_required() {
        let assets = vec![
            asset("Crateforge_0.6.3_x64-setup.exe"),
            asset("Crateforge_0.6.3_x64_portable.zip"),
        ];
        let url = select_windows_asset(&assets, true, true).unwrap();
        assert!(url.ends_with("_portable.zip"), "got {url}");
    }

    #[test]
    fn select_falls_back_to_installer_when_no_zip() {
        let assets = vec![
            asset("Crateforge_0.6.3_x64-setup.exe"),
            asset("Crateforge_0.6.3_x64_en-US.msi"),
        ];
        let url = select_windows_asset(&assets, false, false).unwrap();
        assert!(url.contains("setup"), "got {url}");
    }

    fn release_assets() -> Vec<GhAsset> {
        vec![
            asset("Crateforge_0.26.0_x64-setup.exe"),
            asset("Crateforge_0.26.0_x64_portable.zip"),
            asset("Crateforge_0.26.0_aarch64.dmg"),
            asset("Crateforge_0.26.0_aarch64.app.zip"),
            asset("Crateforge_0.26.0_amd64.AppImage"),
            asset("Crateforge_0.26.0_amd64.deb"),
            asset("crateforge-server-0.26.0-linux-x86_64.tar.gz"),
            asset("crateforge-server-0.26.0-linux-aarch64.tar.gz"),
        ]
    }

    #[test]
    fn select_macos_picks_app_zip_for_arch() {
        let url = select_macos_asset(&release_assets(), macos_arch_token("aarch64")).unwrap();
        assert!(
            url.ends_with("Crateforge_0.26.0_aarch64.app.zip"),
            "got {url}"
        );
        // dmg やサーバー版の tar.gz は選ばない。
        assert!(!url.ends_with(".dmg"));
    }

    #[test]
    fn select_macos_none_for_other_arch_or_without_zip() {
        // Intel 版は配布していないので、x86_64 では何も選ばない（リリースページへ）。
        assert_eq!(
            select_macos_asset(&release_assets(), macos_arch_token("x86_64")),
            None
        );
        let only_dmg = vec![asset("Crateforge_0.26.0_aarch64.dmg")];
        assert_eq!(select_macos_asset(&only_dmg, "aarch64"), None);
    }

    #[test]
    fn select_linux_picks_appimage_for_arch() {
        let url = select_linux_asset(&release_assets(), linux_arch_token("x86_64")).unwrap();
        assert!(
            url.ends_with("Crateforge_0.26.0_amd64.AppImage"),
            "got {url}"
        );
        // aarch64 の AppImage は配布していない（サーバー版 tar.gz は選ばない）。
        assert_eq!(
            select_linux_asset(&release_assets(), linux_arch_token("aarch64")),
            None
        );
        let with_arm = vec![
            asset("Crateforge_0.26.0_amd64.AppImage"),
            asset("Crateforge_0.26.0_aarch64.AppImage"),
        ];
        let url = select_linux_asset(&with_arm, linux_arch_token("aarch64")).unwrap();
        assert!(url.ends_with("_aarch64.AppImage"), "got {url}");
    }

    #[test]
    fn self_replace_urls() {
        assert!(is_self_replace_url(
            "https://x/Crateforge_1.0.0_x64_portable.zip"
        ));
        assert!(is_self_replace_url(
            "https://x/Crateforge_1.0.0_aarch64.app.zip"
        ));
        assert!(is_self_replace_url(
            "https://x/Crateforge_1.0.0_amd64.AppImage"
        ));
        assert!(!is_self_replace_url(
            "https://x/Crateforge_1.0.0_x64-setup.exe"
        ));
        assert!(!is_self_replace_url(
            "https://x/Crateforge_1.0.0_aarch64.dmg"
        ));
        // .app.zip はポータブル zip 扱いしない（Windows の差し替えに回さない）。
        assert!(!is_portable_zip_url(
            "https://x/Crateforge_1.0.0_aarch64.app.zip"
        ));
    }

    #[test]
    fn macos_bundle_is_found_from_exe() {
        use std::path::{Path, PathBuf};
        assert_eq!(
            macos_bundle_from_exe(Path::new(
                "/Applications/Crateforge.app/Contents/MacOS/crateforge"
            )),
            Some(PathBuf::from("/Applications/Crateforge.app"))
        );
        assert_eq!(
            macos_bundle_from_exe(Path::new(
                "/Users/me/Apps/My Crateforge.app/Contents/MacOS/crateforge"
            )),
            Some(PathBuf::from("/Users/me/Apps/My Crateforge.app"))
        );
        // .app の外（cargo run など）では None。
        assert_eq!(
            macos_bundle_from_exe(Path::new("/repo/target/debug/crateforge")),
            None
        );
        assert_eq!(
            macos_bundle_from_exe(Path::new("/x/Crateforge/Contents/MacOS/crateforge")),
            None
        );
    }

    #[test]
    fn macos_location_blockers() {
        use std::path::Path;
        assert_eq!(
            macos_location_blocker(Path::new("/Applications/Crateforge.app")),
            None
        );
        assert_eq!(
            macos_location_blocker(Path::new("/Users/me/Applications/Crateforge.app")),
            None
        );
        assert!(macos_location_blocker(Path::new(
            "/private/var/folders/ab/T/AppTranslocation/1234-5678/d/Crateforge.app"
        ))
        .is_some());
        assert!(macos_location_blocker(Path::new("/Volumes/Crateforge/Crateforge.app")).is_some());
    }

    #[test]
    fn appimage_bytes_validation() {
        let mut ok = b"\x7fELF".to_vec();
        ok.resize(2 * 1024 * 1024, 0);
        assert!(validate_appimage_bytes(&ok).is_ok());
        let mut html = b"<!DOCTYPE html>".to_vec();
        html.resize(2 * 1024 * 1024, b' ');
        assert!(validate_appimage_bytes(&html).is_err());
        assert!(validate_appimage_bytes(b"\x7fELF tiny").is_err());
    }

    /// 再起動スクリプトが、待つ PID が終わっていれば `open -n <bundle> --args <元の引数>` を
    /// 引数を壊さずに呼び、旧 .app を消すこと（`open` は記録するだけの偽物に差し替える）。
    #[cfg(unix)]
    #[test]
    fn macos_relaunch_script_passes_args_verbatim() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("open.log");
        let fake_open = dir.path().join("fake-open");
        std::fs::write(
            &fake_open,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake_open, std::fs::Permissions::from_mode(0o755)).unwrap();
        let old = dir.path().join(".Crateforge.app.old");
        std::fs::create_dir_all(old.join("Contents")).unwrap();
        let bundle = dir.path().join("My Crateforge.app");

        // すでに終わって回収済みのプロセスの PID（kill -0 が失敗する）。
        let mut done = std::process::Command::new("true").spawn().unwrap();
        done.wait().unwrap();
        let pid = done.id().to_string();

        let status = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(MACOS_RELAUNCH_SCRIPT)
            .arg("crateforge-relaunch")
            .arg(&pid)
            .arg(&bundle)
            .arg(&old)
            .arg(&fake_open)
            .args([
                "--server",
                "--data-dir",
                "/tmp/a b",
                "$(touch pwned)",
                "it's",
            ])
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert!(status.success());
        let got = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = got.lines().collect();
        assert_eq!(
            lines,
            vec![
                "-n",
                bundle.to_str().unwrap(),
                "--args",
                "--server",
                "--data-dir",
                "/tmp/a b",
                "$(touch pwned)",
                "it's"
            ]
        );
        assert!(!old.exists(), "old bundle should be removed");
        assert!(!dir.path().join("pwned").exists());

        // 引数なしなら --args を付けない。
        std::fs::create_dir_all(&old).unwrap();
        let status = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(MACOS_RELAUNCH_SCRIPT)
            .arg("crateforge-relaunch")
            .arg(&pid)
            .arg(&bundle)
            .arg(&old)
            .arg(&fake_open)
            .status()
            .unwrap();
        assert!(status.success());
        let got = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            got.lines().collect::<Vec<_>>(),
            vec!["-n", bundle.to_str().unwrap()]
        );
    }

    /// 待つ PID が生きているあいだは `open` しないこと。
    #[cfg(unix)]
    #[test]
    fn macos_relaunch_script_waits_for_pid() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("open.log");
        let fake_open = dir.path().join("fake-open");
        std::fs::write(
            &fake_open,
            format!("#!/bin/sh\ndate +%s%N > '{}'\n", log.display()),
        )
        .unwrap();
        std::fs::set_permissions(&fake_open, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut sleeper = std::process::Command::new("sleep")
            .arg("1")
            .spawn()
            .unwrap();
        let pid = sleeper.id().to_string();
        // kill -0 がゾンビで成功し続けないよう、終わったらすぐ回収する。
        let reaper = std::thread::spawn(move || {
            sleeper.wait().unwrap();
            std::time::Instant::now()
        });
        let start = std::time::Instant::now();
        let status = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(MACOS_RELAUNCH_SCRIPT)
            .arg("crateforge-relaunch")
            .arg(&pid)
            .arg(dir.path().join("Crateforge.app"))
            .arg(dir.path().join(".Crateforge.app.old"))
            .arg(&fake_open)
            .status()
            .unwrap();
        assert!(status.success());
        let exited = reaper.join().unwrap();
        assert!(log.exists());
        assert!(start.elapsed() >= std::time::Duration::from_millis(900));
        assert!(std::time::Instant::now() >= exited);
    }

    #[test]
    fn body_marker_detected() {
        assert!(body_requires_installer(Some(
            "notes...\n[installer-required]\nx"
        )));
        assert!(body_requires_installer(Some("[Installer-Required]")));
        assert!(!body_requires_installer(Some("normal notes")));
        assert!(!body_requires_installer(None));
    }
}
