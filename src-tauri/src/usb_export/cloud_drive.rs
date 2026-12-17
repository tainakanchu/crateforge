//! 書き出し先の候補から、USB ではないクラウド同期ドライブを外す。
//!
//! rbx-cli の `devices list` (上流 rbl-devices) は、Windows では C: 以外のドライブ文字を
//! すべて候補に出す。Google ドライブ パソコン版 (DriveFS) の仮想ドライブは FAT32・固定
//! ディスクを名乗るので、ファイルシステムや removable では見分けられない。ここでは
//! ボリューム名とドライブ直下の目印で判定し、Crateforge 側で一覧から外す
//! (`removable` なデバイスは外さない)。「フォルダ…」で選べば今までどおり書き出せる。
//!
//! Windows ではネットワークドライブ (`GetDriveTypeW` が `DRIVE_REMOTE`) も外す。

use std::path::Path;

use super::wire::DeviceInfo;

/// Google ドライブ パソコン版のボリューム名。
const GOOGLE_DRIVE_LABEL: &str = "Google Drive";

/// Google ドライブ パソコン版のドライブ直下にある目印 (どれか 1 つあれば該当)。
const GOOGLE_DRIVE_MARKERS: &[&str] = &[".shortcut-targets-by-id", "My Drive", "マイドライブ"];

/// クラウド同期の仮想ドライブらしいか。`exists` はドライブ直下のパスの存在確認
/// (テストで差し替えられるように注入する)。`removable` なデバイスは常に false。
pub fn looks_like_cloud_drive(
    name: &str,
    mount_point: &str,
    removable: bool,
    exists: impl Fn(&Path) -> bool,
) -> bool {
    if removable {
        return false;
    }
    if name.trim().eq_ignore_ascii_case(GOOGLE_DRIVE_LABEL) {
        return true;
    }
    if mount_point.is_empty() {
        return false;
    }
    let root = Path::new(mount_point);
    GOOGLE_DRIVE_MARKERS
        .iter()
        .any(|marker| exists(&root.join(marker)))
}

/// 書き出し先の候補として出さないデバイスか (クラウド同期ドライブ・ネットワークドライブ)。
fn should_hide(device: &DeviceInfo) -> bool {
    if device.removable {
        return false;
    }
    // ネットワークドライブは先に外す (切れた共有で直下の存在確認が待たされないように)。
    if is_network_drive(&device.mount_point) {
        return true;
    }
    looks_like_cloud_drive(&device.name, &device.mount_point, device.removable, |p| {
        p.exists()
    })
}

/// 書き出し先の候補からクラウド同期ドライブ・ネットワークドライブを外す。
/// ファイルシステムに触れるので、非同期ランタイムでは `spawn_blocking` から呼ぶ。
pub fn filter_export_targets(devices: Vec<DeviceInfo>) -> Vec<DeviceInfo> {
    devices.into_iter().filter(|d| !should_hide(d)).collect()
}

#[cfg(target_os = "windows")]
fn is_network_drive(mount_point: &str) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    // windows-sys では `Win32_System_WindowsProgramming` にある定数。機能を増やさないよう直書きする。
    const DRIVE_REMOTE: u32 = 4;

    if mount_point.is_empty() {
        return false;
    }
    let mut root: String = mount_point.to_string();
    if !root.ends_with('\\') && !root.ends_with('/') {
        root.push('\\');
    }
    let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` は NUL 終端の UTF-16 文字列で、呼び出しの間生きている。
    unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_REMOTE }
}

#[cfg(not(target_os = "windows"))]
fn is_network_drive(_mount_point: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// `present` にあるパスだけ存在するとみなす。
    fn exists_in(present: &[&str]) -> impl Fn(&Path) -> bool {
        let present: Vec<PathBuf> = present.iter().map(PathBuf::from).collect();
        move |p: &Path| present.iter().any(|q| q == p)
    }

    #[test]
    fn google_drive_label_is_hidden() {
        assert!(looks_like_cloud_drive(
            "Google Drive",
            "G:\\",
            false,
            exists_in(&[])
        ));
        assert!(looks_like_cloud_drive(
            "google drive",
            "G:\\",
            false,
            exists_in(&[])
        ));
        assert!(looks_like_cloud_drive(
            " GOOGLE DRIVE ",
            "",
            false,
            exists_in(&[])
        ));
    }

    #[test]
    fn signature_dirs_are_hidden() {
        let root = Path::new("G:\\");
        for marker in GOOGLE_DRIVE_MARKERS {
            let path = root.join(marker);
            let path = path.to_str().unwrap();
            assert!(
                looks_like_cloud_drive("", "G:\\", false, exists_in(&[path])),
                "{marker}"
            );
        }
        // ボリューム名が別でも目印があれば外す。
        let path = root.join("My Drive");
        assert!(looks_like_cloud_drive(
            "Work",
            "G:\\",
            false,
            exists_in(&[path.to_str().unwrap()])
        ));
    }

    #[test]
    fn removable_is_never_hidden() {
        let root = Path::new("E:\\");
        let markers: Vec<String> = GOOGLE_DRIVE_MARKERS
            .iter()
            .map(|m| root.join(m).to_str().unwrap().to_string())
            .collect();
        let markers: Vec<&str> = markers.iter().map(String::as_str).collect();
        assert!(!looks_like_cloud_drive(
            "Google Drive",
            "E:\\",
            true,
            exists_in(&markers)
        ));
    }

    #[test]
    fn ordinary_usb_stick_is_kept() {
        assert!(!looks_like_cloud_drive(
            "REKORDBOX",
            "D:\\",
            true,
            exists_in(&[])
        ));
        // 固定ディスクを名乗る USB メモリでも、目印が無ければ残す。
        assert!(!looks_like_cloud_drive(
            "REKORDBOX",
            "D:\\",
            false,
            exists_in(&[])
        ));
    }

    #[test]
    fn ntfs_external_ssd_is_kept() {
        let other = Path::new("E:\\").join("Music");
        assert!(!looks_like_cloud_drive(
            "Extreme SSD",
            "E:\\",
            false,
            exists_in(&[other.to_str().unwrap()])
        ));
        assert!(!looks_like_cloud_drive(
            "Extreme SSD",
            "/Volumes/Extreme SSD",
            false,
            exists_in(&[])
        ));
    }

    #[test]
    fn filter_keeps_removable_and_drops_label_match() {
        let devices = vec![
            DeviceInfo {
                name: "Google Drive".into(),
                mount_point: String::new(),
                file_system: "FAT32".into(),
                ..Default::default()
            },
            DeviceInfo {
                name: "Google Drive".into(),
                mount_point: String::new(),
                removable: true,
                ..Default::default()
            },
            DeviceInfo {
                name: "REKORDBOX".into(),
                mount_point: String::new(),
                ..Default::default()
            },
        ];
        let kept = filter_export_targets(devices);
        assert_eq!(kept.len(), 2);
        assert!(kept[0].removable);
        assert_eq!(kept[1].name, "REKORDBOX");
    }
}
