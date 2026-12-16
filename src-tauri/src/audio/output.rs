//! 出力デバイスの列挙と、指定デバイスでの rodio 出力ストリームのオープン (#170)。
//!
//! 選択は **cpal の `DeviceId` (文字列化したもの) と表示名** の組 ([`DeviceKey`]) で覚える (#203)。
//! 開くときは ID の一致を優先し、ID が無い (旧い保存値) / 見つからない (ドライバの入れ直し等で
//! ID が変わった) ときは名前で探す。同名デバイスが複数あれば先頭を使う。
//! 選択値 `None` は「システム既定」(OS の既定出力に追従) を表す。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::stream::MixerDeviceSink;
use rodio::DeviceSinkBuilder;
use serde::{Deserialize, Serialize};

/// フロントへ返す出力デバイス 1 件。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OutputDeviceInfo {
    /// cpal の `DeviceId` を文字列化したもの (`"wasapi:{...}"` など)。取れなければ None。
    pub id: Option<String>,
    pub name: String,
    /// OS の既定出力デバイスか。
    pub is_default: bool,
}

/// 出力デバイスの選択 (保存値) / 一覧上の 1 台を表すキー。フロントとの受け渡しにも使う。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceKey {
    /// cpal の `DeviceId` の文字列。旧い保存値 (#170 の名前だけの保存) や
    /// ID を取れないバックエンドでは None。
    pub id: Option<String>,
    pub name: String,
}

impl DeviceKey {
    pub fn new(id: Option<String>, name: impl Into<String>) -> Self {
        DeviceKey {
            id: id.map(|i| i.trim().to_string()).filter(|i| !i.is_empty()),
            name: name.into(),
        }
    }

    /// 既定デバイスの変化を見るための比較キー (ID があれば ID、無ければ名前)。
    pub fn identity(&self) -> String {
        match &self.id {
            Some(id) => format!("id:{}", id),
            None => format!("name:{}", self.name.trim()),
        }
    }
}

/// 保存済みの選択に当たるデバイスを `candidates` から選び、その添字を返す。
///
/// 1. ID が保存されていて、同じ ID のデバイスがあればそれ。
/// 2. 名前の完全一致 (同名が複数あれば先頭)。
/// 3. 前後空白と大文字小文字を無視した名前の一致 (OS 更新でケースが変わる程度の揺れを吸収)。
///
/// ID が保存されていても見つからなければ名前で探す (ドライバの入れ直し等で ID が変わる場合や、
/// ID を取れないバックエンドに備える)。名前が空なら名前では探さない。
pub fn pick_device(saved: &DeviceKey, candidates: &[DeviceKey]) -> Option<usize> {
    if let Some(id) = saved.id.as_deref() {
        if let Some(i) = candidates.iter().position(|c| c.id.as_deref() == Some(id)) {
            return Some(i);
        }
    }
    let name = saved.name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(i) = candidates.iter().position(|c| c.name == saved.name) {
        return Some(i);
    }
    let folded = name.to_lowercase();
    candidates
        .iter()
        .position(|c| c.name.trim().to_lowercase() == folded)
}

/// 列挙結果を `OutputDeviceInfo` の一覧にする。名前が空のものは除き、同じデバイスの
/// 重複 (ID が同じ / ID が無く名前が同じ) は先頭だけ残す。**同名でも ID が違えば別の
/// デバイスとして残す** (#203)。既定の印は既定デバイスに当たる 1 台だけに付ける。
pub fn build_device_list(
    entries: Vec<DeviceKey>,
    default: Option<&DeviceKey>,
) -> Vec<OutputDeviceInfo> {
    let mut out: Vec<OutputDeviceInfo> = Vec::new();
    for e in entries {
        let name = e.name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let dup = out.iter().any(|d| match (&d.id, &e.id) {
            (Some(a), Some(b)) => a == b,
            (None, None) => d.name == name,
            _ => false,
        });
        if dup {
            continue;
        }
        out.push(OutputDeviceInfo {
            id: e.id,
            name,
            is_default: false,
        });
    }
    if let Some(def) = default {
        let keys: Vec<DeviceKey> = out
            .iter()
            .map(|d| DeviceKey::new(d.id.clone(), d.name.clone()))
            .collect();
        if let Some(i) = pick_device(def, &keys) {
            out[i].is_default = true;
        }
    }
    out
}

fn device_name(d: &rodio::cpal::Device) -> Option<String> {
    d.description().ok().map(|desc| desc.name().to_string())
}

fn device_id(d: &rodio::cpal::Device) -> Option<String> {
    d.id().ok().map(|id| id.to_string())
}

fn device_key(d: &rodio::cpal::Device) -> Option<DeviceKey> {
    device_name(d).map(|name| DeviceKey::new(device_id(d), name))
}

/// cpal の既定ホストで出力デバイスを列挙する (名前を取れないものは除く)。
fn enumerate() -> Vec<(rodio::cpal::Device, DeviceKey)> {
    let host = rodio::cpal::default_host();
    match host.output_devices() {
        Ok(devs) => devs
            .filter_map(|d| device_key(&d).map(|k| (d, k)))
            .collect(),
        Err(e) => {
            crate::logging::write_line("warn", &format!("output devices: {}", e));
            Vec::new()
        }
    }
}

/// 出力デバイスの一覧。デバイスが無い / 列挙に失敗した場合は空を返す (エラーにはしない)。
pub fn list_output_devices() -> Vec<OutputDeviceInfo> {
    let default = default_device_key();
    let keys = enumerate().into_iter().map(|(_, k)| k).collect();
    build_device_list(keys, default.as_ref())
}

/// OS 既定の出力デバイス (無ければ None)。
pub fn default_device_key() -> Option<DeviceKey> {
    rodio::cpal::default_host()
        .default_output_device()
        .as_ref()
        .and_then(device_key)
}

/// 開いた出力ストリームと、その「デバイス喪失」フラグ。
pub struct OpenedSink {
    pub sink: MixerDeviceSink,
    /// 実際に開いたデバイス (取れなければ None)。
    pub key: Option<DeviceKey>,
    /// cpal のエラーコールバックが `DeviceNotAvailable` / `StreamInvalidated` を
    /// 受けたら立つ。ストリームごとに別の Arc なので、差し替え後の古いストリームの
    /// エラーで新しいストリームを誤って開き直すことはない。
    pub lost: Arc<AtomicBool>,
}

fn error_callback(lost: Arc<AtomicBool>) -> impl FnMut(rodio::cpal::StreamError) + Send + Clone {
    move |err: rodio::cpal::StreamError| {
        use rodio::cpal::StreamError;
        // アンダーラン等は一時的なグリッチなので開き直さない。
        let fatal = matches!(
            err,
            StreamError::DeviceNotAvailable | StreamError::StreamInvalidated
        );
        if fatal && !lost.swap(true, Ordering::Relaxed) {
            crate::logging::write_line("warn", &format!("audio output lost: {}", err));
        }
    }
}

fn open_device(device: rodio::cpal::Device, key: Option<DeviceKey>) -> Result<OpenedSink, String> {
    let lost = Arc::new(AtomicBool::new(false));
    let builder = DeviceSinkBuilder::from_device(device).map_err(|e| e.to_string())?;
    let mut sink = builder
        .with_error_callback(error_callback(lost.clone()))
        .open_sink_or_fallback()
        .map_err(|e| e.to_string())?;
    // drop 時に stderr へ "Dropping DeviceSink..." を吐くのを抑止する。
    sink.log_on_drop(false);
    Ok(OpenedSink { sink, key, lost })
}

/// システム既定の出力を開く。既定デバイスで開けなければ rodio と同様に
/// 他のデバイスを順に試す (その場合は喪失検知のコールバックは付かない)。
pub fn open_default() -> Result<OpenedSink, String> {
    let host = rodio::cpal::default_host();
    if let Some(dev) = host.default_output_device() {
        let key = device_key(&dev);
        if let Ok(opened) = open_device(dev, key) {
            return Ok(opened);
        }
    }
    let mut sink = DeviceSinkBuilder::open_default_sink().map_err(|e| e.to_string())?;
    sink.log_on_drop(false);
    Ok(OpenedSink {
        sink,
        key: None,
        lost: Arc::new(AtomicBool::new(false)),
    })
}

/// 保存済みの選択に当たるデバイス ([`pick_device`]) を開く。見つからなければ Err。
pub fn open_selected(saved: &DeviceKey) -> Result<OpenedSink, String> {
    let mut devices = enumerate();
    let keys: Vec<DeviceKey> = devices.iter().map(|(_, k)| k.clone()).collect();
    let i = pick_device(saved, &keys)
        .ok_or_else(|| format!("Output device not found: {}", saved.name))?;
    let (dev, key) = devices.swap_remove(i);
    open_device(dev, Some(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(id: Option<&str>, name: &str) -> DeviceKey {
        DeviceKey::new(id.map(str::to_string), name)
    }

    fn named(v: &[&str]) -> Vec<DeviceKey> {
        v.iter().map(|n| key(None, n)).collect()
    }

    #[test]
    fn id_match_wins_over_name() {
        let avail = vec![
            key(Some("wasapi:A"), "USB Audio"),
            key(Some("wasapi:B"), "USB Audio"),
        ];
        // 同名 2 台のうち、ID で 2 台目を選べる (#203)。
        assert_eq!(
            pick_device(&key(Some("wasapi:B"), "USB Audio"), &avail),
            Some(1)
        );
        // 名前が変わっていても ID が同じなら同じデバイス。
        assert_eq!(
            pick_device(&key(Some("wasapi:A"), "Renamed"), &avail),
            Some(0)
        );
    }

    #[test]
    fn name_only_saved_value_picks_first_duplicate() {
        // 旧い保存値 (名前だけ) は名前で探し、同名が複数なら先頭。
        let avail = vec![
            key(Some("wasapi:A"), "USB Audio"),
            key(Some("wasapi:B"), "USB Audio"),
        ];
        assert_eq!(pick_device(&key(None, "USB Audio"), &avail), Some(0));
    }

    #[test]
    fn unknown_id_falls_back_to_name() {
        let avail = vec![
            key(Some("alsa:x"), "Speakers"),
            key(Some("alsa:y"), "Booth"),
        ];
        assert_eq!(
            pick_device(&key(Some("alsa:gone"), "Booth"), &avail),
            Some(1)
        );
        assert_eq!(pick_device(&key(Some("alsa:gone"), "Other"), &avail), None);
        assert_eq!(pick_device(&key(Some("alsa:gone"), ""), &avail), None);
    }

    #[test]
    fn exact_name_wins_over_case_insensitive() {
        let avail = named(&["booth", "Booth"]);
        assert_eq!(pick_device(&key(None, "Booth"), &avail), Some(1));
    }

    #[test]
    fn case_and_whitespace_differences_are_tolerated() {
        let avail = named(&["Speakers", "USB Audio CODEC "]);
        assert_eq!(pick_device(&key(None, "usb audio codec"), &avail), Some(1));
    }

    #[test]
    fn missing_device_is_none() {
        assert_eq!(
            pick_device(&key(None, "Booth"), &named(&["Speakers"])),
            None
        );
        // デバイスが 1 つも無い環境でも panic せず None。
        assert_eq!(pick_device(&key(Some("a:b"), "Booth"), &[]), None);
    }

    #[test]
    fn blank_id_is_treated_as_missing() {
        assert_eq!(key(Some("  "), "X").id, None);
        assert_eq!(key(Some("a:b"), "X").identity(), "id:a:b");
        assert_eq!(key(None, " X ").identity(), "name:X");
    }

    #[test]
    fn device_list_dedupes_and_marks_default() {
        let list = build_device_list(
            named(&["Speakers", "Booth", "Speakers", " ", "HDMI"]),
            Some(&key(None, "Booth")),
        );
        let names: Vec<(&str, bool)> = list
            .iter()
            .map(|d| (d.name.as_str(), d.is_default))
            .collect();
        assert_eq!(
            names,
            vec![("Speakers", false), ("Booth", true), ("HDMI", false)]
        );
        assert!(build_device_list(Vec::new(), None).is_empty());
    }

    #[test]
    fn device_list_keeps_same_name_with_different_ids() {
        let list = build_device_list(
            vec![
                key(Some("w:A"), "USB Audio"),
                key(Some("w:B"), "USB Audio"),
                key(Some("w:A"), "USB Audio"),
            ],
            Some(&key(Some("w:B"), "USB Audio")),
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id.as_deref(), Some("w:A"));
        assert!(!list[0].is_default);
        // 既定の印は ID が一致する 1 台だけに付く。
        assert!(list[1].is_default);
    }

    /// 実機に依存するが、デバイスが 0 個の環境 (CI / コンテナ) でも panic せず、
    /// 存在しないデバイスは Err になることだけを確かめる。
    #[test]
    fn enumeration_tolerates_missing_hardware() {
        let list = list_output_devices();
        assert!(list.iter().filter(|d| d.is_default).count() <= 1);
        assert!(open_selected(&key(
            Some("alsa:nonexistent-203"),
            "crateforge-nonexistent-device-170"
        ))
        .is_err());
    }
}
