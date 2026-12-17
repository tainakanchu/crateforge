//! 書き出し先の候補から、USB ではない Google ドライブ (パソコン版) の仮想ドライブを外す。
//!
//! rbx-cli 0.3.0 までの `devices list` (上流 rbl-devices) は、Windows では C: 以外のドライブ文字を
//! すべて候補に出していた。Google ドライブ パソコン版 (DriveFS) の仮想ドライブは FAT32・固定
//! ディスクを名乗るので、ファイルシステムや removable では見分けられない。
//! rbx-cli 1.13.0 からは OS が外付けの USB / SD と認めたボリュームだけが出るので通常は
//! ここで外すものは無いが、指定パスの古い rbx-cli にも備えて残す。
//!
//! 実機 (Google ドライブ パソコン版の `G:\`) の直下は、`マイドライブ`・`その他のパソコン`・
//! `.shortcut-targets-by-id`・`$RECYCLE.BIN`・`.Encrypted` だった。`My Drive` / `マイドライブ`
//! のようなフォルダ名だけでは、同名フォルダを作った外付け SSD (removable=false を返す) を
//! 巻き込むので判定に使わない。外すのは removable でなく、かつ次のどちらかのとき:
//!
//! - ドライブ直下に `.shortcut-targets-by-id` がある (DriveFS が作る隠しフォルダ)
//! - ボリューム名 (前後の空白を除き小文字にしたもの) が `google drive` で始まる、
//!   または `googledrive` で始まる/一致する
//!
//! `removable` なデバイスは外さない。「フォルダ…」で選べば今までどおり書き出せる。

use std::path::Path;

use super::wire::DeviceInfo;

/// Google ドライブ パソコン版のボリューム名の接頭辞 (小文字、空白あり/なし)。
const GOOGLE_DRIVE_LABEL_PREFIXES: &[&str] = &["google drive", "googledrive"];

/// Google ドライブ パソコン版のドライブ直下にある目印 (あれば該当)。
const GOOGLE_DRIVE_MARKER: &str = ".shortcut-targets-by-id";

/// Google ドライブ (パソコン版) の仮想ドライブらしいか。`exists` はドライブ直下のパスの存在確認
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
    let label = name.trim().to_lowercase();
    if GOOGLE_DRIVE_LABEL_PREFIXES
        .iter()
        .any(|prefix| label.starts_with(prefix))
    {
        return true;
    }
    if mount_point.is_empty() {
        return false;
    }
    let root = Path::new(mount_point);
    exists(&root.join(GOOGLE_DRIVE_MARKER))
}

/// 書き出し先の候補として出さないデバイスか (Google ドライブ パソコン版)。
fn should_hide(device: &DeviceInfo) -> bool {
    if device.removable {
        return false;
    }
    looks_like_cloud_drive(&device.name, &device.mount_point, device.removable, |p| {
        p.exists()
    })
}

/// 書き出し先の候補から Google ドライブ パソコン版を外す。
/// ファイルシステムに触れるので、非同期ランタイムでは `spawn_blocking` から呼ぶ。
pub fn filter_export_targets(devices: Vec<DeviceInfo>) -> Vec<DeviceInfo> {
    devices.into_iter().filter(|d| !should_hide(d)).collect()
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
    fn label_variants_are_hidden() {
        for name in ["Google Drive", "google drive (account)", "GoogleDrive"] {
            assert!(
                looks_like_cloud_drive(name, "G:\\", false, exists_in(&[])),
                "{name}"
            );
        }
    }

    #[test]
    fn shortcut_targets_dir_is_hidden() {
        let path = Path::new("G:\\").join(GOOGLE_DRIVE_MARKER);
        assert!(looks_like_cloud_drive(
            "Work",
            "G:\\",
            false,
            exists_in(&[path.to_str().unwrap()])
        ));
    }

    #[test]
    fn my_drive_folder_alone_is_kept() {
        let root = Path::new("E:\\");
        for dir in ["My Drive", "マイドライブ"] {
            let path = root.join(dir);
            assert!(
                !looks_like_cloud_drive(
                    "Extreme SSD",
                    "E:\\",
                    false,
                    exists_in(&[path.to_str().unwrap()])
                ),
                "{dir}"
            );
        }
    }

    #[test]
    fn removable_is_never_hidden() {
        let marker = Path::new("E:\\").join(GOOGLE_DRIVE_MARKER);
        assert!(!looks_like_cloud_drive(
            "Google Drive",
            "E:\\",
            true,
            exists_in(&[marker.to_str().unwrap()])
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
