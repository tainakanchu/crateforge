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
/// macOS / Linux のその場差し替えで受け付けるダウンロード URL (`https://github.com` の) パスの接頭辞。
/// `download_and_run_update` は WebView から任意の URL で呼べるので、このリポジトリの Release 以外は拒む。
const RELEASE_DOWNLOAD_PATH_PREFIX: &str = "/tainakanchu/crateforge/releases/download/";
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
    /// `download_url` の資産の SHA-256 (小文字 16 進)。GitHub の Releases API の `digest` から取る。
    /// macOS / Linux のその場差し替えは、これと一致したダウンロードだけを適用する
    /// (無ければ差し替えず、`download_url` も None にしてリリースページへ案内する)。
    pub download_sha256: Option<String>,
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
    /// `"sha256:<hex>"`。GitHub が資産ごとに計算して返す (古い資産には無いことがある)。
    #[serde(default)]
    digest: Option<String>,
}

/// GitHub の資産の `digest` (`"sha256:<hex>"`) から SHA-256 の 16 進 (小文字) を取り出す。
fn parse_sha256_digest(digest: Option<&str>) -> Option<String> {
    let hex = digest?.trim().strip_prefix("sha256:")?.to_ascii_lowercase();
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

/// URL を解析し、このリポジトリの GitHub Release の資産なら解析済みの URL を返す。
/// 文字列の前方一致では足りない: reqwest (url crate) は `%2e%2e`・`\`・タブなどを正規化するので、
/// 見かけは接頭辞が一致しても別のリポジトリを指せる。正規化後のパスで判定し、その URL で取得する。
fn parse_trusted_release_url(url: &str) -> Option<reqwest::Url> {
    let u = reqwest::Url::parse(url).ok()?;
    let ok = u.scheme() == "https"
        && u.host_str() == Some("github.com")
        && u.username().is_empty()
        && u.password().is_none()
        && u.port().is_none()
        && u.path().starts_with(RELEASE_DOWNLOAD_PATH_PREFIX)
        && !u.path().split('/').any(|seg| seg == ".." || seg == ".");
    ok.then_some(u)
}

/// macOS / Linux のその場差し替え (バンドル / AppImage を丸ごと置き換える) か。
fn is_unix_self_replace_url(url: &str) -> bool {
    is_macos_app_zip_url(url) || is_appimage_url(url)
}

/// ダウンロードした中身の SHA-256 が期待値 (16 進) と一致するか。
fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let actual = format!("{:x}", Sha256::digest(bytes));
    if actual.eq_ignore_ascii_case(expected_hex.trim()) {
        Ok(())
    } else {
        Err(format!(
            "ダウンロードしたファイルの SHA-256 が Release と一致しません ({actual} ≠ {})",
            expected_hex.trim()
        ))
    }
}

/// macOS / Linux のその場差し替えの前提 (このリポジトリの Release・SHA-256 が分かっている) を確かめ、
/// 取得に使う解析済みの URL を返す。
fn check_unix_self_replace_source(
    url: &str,
    expected_sha256: Option<&str>,
) -> Result<reqwest::Url, String> {
    let parsed = parse_trusted_release_url(url)
        .ok_or_else(|| format!("この URL からは更新を適用しません: {url}"))?;
    match expected_sha256 {
        Some(h) if !h.trim().is_empty() => Ok(parsed),
        _ => Err("Release の SHA-256 が分からないため、更新を適用しません".to_string()),
    }
}

/// 直近の `check_for_update` で選んだ macOS / Linux の差し替え用の (URL, SHA-256)。
/// `download_and_run_update` は WebView から任意の引数で呼べるので、差し替えはバックエンド自身が
/// 確かめたこの組だけを受け付ける (古い版への差し替えや、呼び出し側が渡す SHA-256 を信用しない)。
static LAST_UNIX_UPDATE: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

fn remember_unix_update(v: Option<(String, String)>) {
    if let Ok(mut g) = LAST_UNIX_UPDATE.lock() {
        *g = v;
    }
}

fn remembered_unix_update() -> Option<(String, String)> {
    LAST_UNIX_UPDATE.lock().ok().and_then(|g| g.clone())
}

/// macOS / Linux の差し替えで、取得する URL と照合する SHA-256 を決める (純粋関数)。
/// `remembered` (直近の更新確認で選んだ組) と URL が一致するときだけ受け付け、SHA-256 はその組のものを
/// 使う。呼び出し側の SHA-256 は、渡されていれば一致を求める (古いフロントは渡さない)。
fn resolve_unix_update(
    url: &str,
    caller_sha256: Option<&str>,
    remembered: Option<&(String, String)>,
) -> Result<(reqwest::Url, String), String> {
    let (want_url, sha) =
        remembered.ok_or("更新の確認がまだ済んでいないため、更新を適用しません")?;
    if url != want_url {
        return Err(format!(
            "確認した更新と違う URL のため、適用しません: {url}"
        ));
    }
    if let Some(c) = caller_sha256.filter(|c| !c.trim().is_empty()) {
        if !c.trim().eq_ignore_ascii_case(sha) {
            return Err("確認した更新と SHA-256 が違うため、適用しません".to_string());
        }
    }
    let parsed = check_unix_self_replace_source(url, Some(sha))?;
    Ok((parsed, sha.clone()))
}

/// `"<pid>"` (一時ファイル名の末尾) のプロセスが生きているか。読めない値・自分の PID は死んでいる扱い
/// (自分の PID と同じなら、前に同じ PID だった別のプロセスの残りもの)。
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn pid_suffix_is_live(pid: &str) -> bool {
    let Ok(pid) = pid.parse::<u32>() else {
        return false;
    };
    if pid == std::process::id() || pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: シグナル 0 は送らずに存在と権限だけを確かめる。
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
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
            // 前に同じ PID だったプロセスの残りもの。消せれば書き込める。
            std::fs::remove_dir(&probe)
                .map_err(|e| format!("{} に書き込めません: {e}", dir.display()))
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
/// このプロセスへ single-instance で転送されて消えるため (#324)。待ちきれなかったときは、
/// まだ動いているかもしれないこのプロセスの旧 .app を消さない (次回起動時の掃除に任せる)。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MACOS_RELAUNCH_SCRIPT: &str = r#"pid="$1"; bundle="$2"; old="$3"; open_bin="$4"; shift 4
i=0
while kill -0 "$pid" 2>/dev/null; do
  if [ "$i" -ge 300 ]; then
    timed_out=1
    break
  fi
  sleep 0.1
  i=$((i + 1))
done
if [ "$#" -gt 0 ]; then
  "$open_bin" -n "$bundle" --args "$@"
else
  "$open_bin" -n "$bundle"
fi
if [ -z "${timed_out:-}" ]; then
  rm -rf "$old"
  rm -f "$old.owner-$pid"
fi
"#;

/// Linux: AppImage として妥当そうか（ELF + AppImage type 2 のマジック、極端に小さくない）を確かめる
/// （純粋関数）。SHA-256 の照合に加えた、AppImage でないもので置き換えないための確認。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn validate_appimage_bytes(bytes: &[u8]) -> Result<(), String> {
    const MIN_SIZE: usize = 1024 * 1024;
    if !bytes.starts_with(b"\x7fELF") || bytes.get(8..11) != Some(b"AI\x02".as_slice()) {
        return Err("ダウンロードしたファイルが AppImage ではありません".to_string());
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
            download_sha256: None,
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
            download_sha256: None,
        });
    }

    let current = env!("CARGO_PKG_VERSION").to_string();
    let latest_clean = rel.tag_name.trim_start_matches('v').to_string();
    let available = is_newer(&latest_clean, &current);
    let installer_required = body_requires_installer(rel.body.as_deref());
    let mut download_url = pick_asset(&rel.assets, portable, installer_required);
    let download_sha256 = download_url.as_deref().and_then(|u| {
        rel.assets
            .iter()
            .find(|a| a.browser_download_url == u)
            .and_then(|a| parse_sha256_digest(a.digest.as_deref()))
    });
    // macOS / Linux は SHA-256 で照合できない (digest が無い) 資産を適用しない → リリースページへ。
    if let Some(u) = download_url.as_deref() {
        if is_unix_self_replace_url(u) {
            if let Err(reason) = check_unix_self_replace_source(u, download_sha256.as_deref()) {
                crate::logging::write_line(
                    "info",
                    &format!("updater: in-app update unavailable: {reason}"),
                );
                download_url = None;
            }
        }
    }
    let self_replace = download_url
        .as_deref()
        .map(is_self_replace_url)
        .unwrap_or(false);
    remember_unix_update(
        match (download_url.as_deref(), download_sha256.as_deref()) {
            (Some(u), Some(h)) if is_unix_self_replace_url(u) => {
                Some((u.to_string(), h.to_string()))
            }
            _ => None,
        },
    );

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
        download_sha256,
    })
}

/// 更新をダウンロードして適用する。
/// - その場差し替え (Windows の portable zip / macOS の `.app.zip` / Linux の AppImage):
///   差し替えて新しいプロセスを起動する (新しいプロセスはこのプロセスの終了を待つ)。戻り値は差し替えたパス。
/// - インストーラ (Windows のみ): 一時ファイルに保存して起動する。戻り値は保存先パス。
///
/// どちらも、このプロセスの終了は呼び出し側 (`commands::updater`) が行う。
///
/// macOS / Linux のその場差し替えは、直近の `check_for_update` で選んだこのリポジトリの Release の
/// URL だけを受け付け、そのとき Release から得た SHA-256 と一致したダウンロードだけを適用する
/// (`expected_sha256` は渡されていれば一致を求めるだけ)。Windows の流れは変えない。
pub async fn download_and_run(url: &str, expected_sha256: Option<&str>) -> Result<String, String> {
    let (target, verified_sha256) = if is_unix_self_replace_url(url) {
        let (parsed, sha) =
            resolve_unix_update(url, expected_sha256, remembered_unix_update().as_ref())?;
        (parsed, Some(sha))
    } else {
        (
            reqwest::Url::parse(url).map_err(|e| format!("Invalid download URL: {e}"))?,
            None,
        )
    };

    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        // AppImage / .app.zip は数十〜百 MB あるので、遅い回線でも切れないよう長めにとる。
        .timeout(std::time::Duration::from_secs(600))
        .build()
        .map_err(|e| format!("HTTP client init failed: {}", e))?;

    let resp = client
        .get(target)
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

    if let Some(sha) = verified_sha256.as_deref() {
        verify_sha256(&bytes, sha)?;
    }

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
            digest: None,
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
        let mut ok = b"\x7fELF\x02\x01\x01\x00AI\x02".to_vec();
        ok.resize(2 * 1024 * 1024, 0);
        assert!(validate_appimage_bytes(&ok).is_ok());
        // ELF だが AppImage のマジックが無い。
        let mut elf = b"\x7fELF\x02\x01\x01\x00\x00\x00\x00".to_vec();
        elf.resize(2 * 1024 * 1024, 0);
        assert!(validate_appimage_bytes(&elf).is_err());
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
    fn sha256_digest_is_parsed() {
        let hex = "ab".repeat(32);
        assert_eq!(
            parse_sha256_digest(Some(&format!("sha256:{hex}"))),
            Some(hex.clone())
        );
        assert_eq!(
            parse_sha256_digest(Some(&format!("sha256:{}", hex.to_uppercase()))),
            Some(hex)
        );
        assert_eq!(parse_sha256_digest(None), None);
        assert_eq!(parse_sha256_digest(Some("sha256:abc")), None);
        assert_eq!(
            parse_sha256_digest(Some(&format!("md5:{}", "ab".repeat(32)))),
            None
        );
        assert_eq!(
            parse_sha256_digest(Some(&format!("sha256:{}", "zz".repeat(32)))),
            None
        );
    }

    #[test]
    fn digest_is_read_from_release_json() {
        let json = r#"{"tag_name":"v1.0.0","html_url":"h","assets":[
            {"name":"a.AppImage","browser_download_url":"u","digest":"sha256:00"},
            {"name":"b.dmg","browser_download_url":"v"}]}"#;
        let rel: GhRelease = serde_json::from_str(json).unwrap();
        assert_eq!(rel.assets[0].digest.as_deref(), Some("sha256:00"));
        assert_eq!(rel.assets[1].digest, None);
    }

    #[test]
    fn sha256_is_verified() {
        // echo -n hello | sha256sum
        let h = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert!(verify_sha256(b"hello", h).is_ok());
        assert!(verify_sha256(b"hello", &h.to_uppercase()).is_ok());
        assert!(verify_sha256(b"hellO", h).is_err());
    }

    #[test]
    fn unix_self_replace_requires_release_url_and_digest() {
        let ok = "https://github.com/tainakanchu/crateforge/releases/download/v1.0.0/Crateforge_1.0.0_aarch64.app.zip";
        let h = "ab".repeat(32);
        assert!(check_unix_self_replace_source(ok, Some(&h)).is_ok());
        assert!(check_unix_self_replace_source(ok, None).is_err());
        assert!(check_unix_self_replace_source(ok, Some("")).is_err());
        for bad in [
            "https://example.com/Crateforge_1.0.0_aarch64.app.zip",
            "https://github.com/someone/crateforge/releases/download/v1/x.AppImage",
            "http://github.com/tainakanchu/crateforge/releases/download/v1/x.AppImage",
            "https://github.com/tainakanchu/crateforge/releases/download/../../evil/x.AppImage",
            // 正規化 (url crate) で別のリポジトリへ抜けるもの。
            "https://github.com/tainakanchu/crateforge/releases/download/%2e%2e/%2e%2e/%2e%2e/%2e%2e/evil/repo/releases/download/v1/x.AppImage",
            "https://github.com/tainakanchu/crateforge/releases/download/..\\..\\..\\..\\evil/repo/releases/download/v1/x.AppImage",
            "https://github.com/tainakanchu/crateforge/releases/download/.\t./.\t./.\t./.\t./evil/repo/releases/download/v1/x.AppImage",
            // 名前が前方一致する別のリポジトリ・別のホスト・認証情報・ポート。
            "https://github.com/tainakanchu/crateforge-foo/releases/download/v1/x.AppImage",
            "https://github.com.evil.test/tainakanchu/crateforge/releases/download/v1/x.AppImage",
            "https://user@github.com/tainakanchu/crateforge/releases/download/v1/x.AppImage",
            "https://github.com:8443/tainakanchu/crateforge/releases/download/v1/x.AppImage",
            "not a url",
        ] {
            assert!(
                check_unix_self_replace_source(bad, Some(&h)).is_err(),
                "{bad}"
            );
        }
        // 取得に使うのは解析済みの URL。
        let parsed = check_unix_self_replace_source(ok, Some(&h)).unwrap();
        assert_eq!(parsed.as_str(), ok);
    }

    #[test]
    fn unix_update_must_match_the_last_check() {
        let url = "https://github.com/tainakanchu/crateforge/releases/download/v2.0.0/Crateforge_2.0.0_amd64.AppImage";
        let old = "https://github.com/tainakanchu/crateforge/releases/download/v1.0.0/Crateforge_1.0.0_amd64.AppImage";
        let sha = "ab".repeat(32);
        let remembered = (url.to_string(), sha.clone());
        // 確認した組と同じなら、記憶した SHA-256 を使う (呼び出し側が省略しても可)。
        let (u, s) = resolve_unix_update(url, None, Some(&remembered)).unwrap();
        assert_eq!((u.as_str(), s.as_str()), (url, sha.as_str()));
        assert!(resolve_unix_update(url, Some(&sha.to_uppercase()), Some(&remembered)).is_ok());
        // 呼び出し側の SHA-256 が違う・別の URL (古い版など)・確認前は拒む。
        assert!(resolve_unix_update(url, Some(&"cd".repeat(32)), Some(&remembered)).is_err());
        assert!(resolve_unix_update(old, Some(&sha), None).is_err());
        assert!(resolve_unix_update(old, Some(&sha), Some(&remembered)).is_err());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn pid_liveness() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        assert!(pid_suffix_is_live(&child.id().to_string()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!pid_suffix_is_live(&child.id().to_string()));
        // 自分の PID・数字でない値は「死んでいる」(= 消してよい残りもの) 扱い。
        assert!(!pid_suffix_is_live(&std::process::id().to_string()));
        assert!(!pid_suffix_is_live("abc"));
        assert!(!pid_suffix_is_live(""));
    }

    /// 待ちきれなかった (PID がまだ生きている) ときは旧 .app を消さないこと。
    #[cfg(unix)]
    #[test]
    fn macos_relaunch_script_keeps_old_on_timeout() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake_open = dir.path().join("fake-open");
        std::fs::write(&fake_open, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&fake_open, std::fs::Permissions::from_mode(0o755)).unwrap();
        let old = dir.path().join(".Crateforge.app.old");
        std::fs::create_dir_all(&old).unwrap();
        // 待ち時間を短くしたスクリプトで、生きている PID (このテスト自身) を待たせる。
        let script = MACOS_RELAUNCH_SCRIPT.replace("-ge 300", "-ge 3");
        assert_ne!(script, MACOS_RELAUNCH_SCRIPT);
        let status = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(&script)
            .arg("crateforge-relaunch")
            .arg(std::process::id().to_string())
            .arg(dir.path().join("Crateforge.app"))
            .arg(&old)
            .arg(&fake_open)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(
            old.exists(),
            "old bundle must be kept when the wait timed out"
        );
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
