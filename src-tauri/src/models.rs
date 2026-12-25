use serde::{Deserialize, Serialize};

use crate::audio::RepeatMode;

// === Library models ===

/// ライブラリの曲。
///
/// ## JSON の `id` は `trackId` の別名 (非推奨)
/// API・Tauri IPC・同期ワイヤのどこでも、曲の指定はすべて `trackId` (`tracks.track_id`)。
/// 以前は JSON の `id` に内部の行 id (`tracks.id`) を出していたが、両者は同じ数値範囲なので
/// `id` を trackId と取り違えたクライアントが 200 のまま無関係な曲を上書きする事故が起きた
/// (タグの一括書き換え、モバイルの★/タグ)。そこで直列化では `id` に **trackId の値**を出す
/// (古いパーサー向けにキー自体は残す)。読み込みでは `id` が無くてもよく、値は無視する。
/// 実装: derive は `remote = "Self"` で inherent な `Track::serialize` / `Track::deserialize`
/// を生成させ、`Serialize` 実装でそこへ `"id": track_id` を足す (フィールドを二重管理しない)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase")]
pub struct Track {
    /// 内部の行 id (`tracks.id`)。Rust 内部専用で JSON には出さない
    /// (JSON の `id` は `track_id` の別名。上記参照)。デシリアライズ時は常に 0。
    #[serde(skip)]
    pub id: i64,
    pub track_id: i64,
    pub persistent_id: Option<String>,
    pub name: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub composer: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub rating: Option<i64>,
    pub play_count: Option<i64>,
    pub skip_count: Option<i64>,
    pub total_time_ms: Option<i64>,
    pub date_added: Option<String>,
    pub date_modified: Option<String>,
    pub bpm: Option<i64>,
    pub comments: Option<String>,
    pub location_raw: Option<String>,
    pub location_path: Option<String>,
    pub track_type: Option<String>,
    pub disabled: bool,
    pub compilation: bool,
    pub disc_number: Option<i64>,
    pub disc_count: Option<i64>,
    pub track_number: Option<i64>,
    pub track_count: Option<i64>,
    pub file_exists: bool,
    /// アプリ内で最後に再生した時刻 (ISO8601 UTC)。未再生なら None。
    pub last_played: Option<String>,
    // --- 技術メタデータ (#171)。ファイル由来で、未取得なら None。
    // 旧サーバー/クライアントの JSON に無くても読めるよう `default` を付ける (追加のみの互換)。
    /// 音声ビットレート (kbps)。
    #[serde(default)]
    pub bitrate_kbps: Option<i64>,
    /// サンプルレート (Hz)。
    #[serde(default)]
    pub sample_rate_hz: Option<i64>,
    /// ビット深度 (ロスレス / PCM 系のみ)。
    #[serde(default)]
    pub bit_depth: Option<i64>,
    /// チャンネル数。
    #[serde(default)]
    pub channels: Option<i64>,
    /// ファイルサイズ (bytes)。
    #[serde(default)]
    pub file_size_bytes: Option<i64>,
    /// コーデック表示名 ("FLAC" / "MP3" / "AAC" / "ALAC" …)。
    #[serde(default)]
    pub codec: Option<String>,
    /// ユーザーが手動で上書きした Key (Camelot 表記, 例 "8A")。未設定なら None。
    /// 解析値 (`track_analysis.key_camelot`) とは別に持ち、再解析で消えない。
    /// 実効キーは「上書き ?? ファイルのキー ?? 解析値」。同期ワイヤ互換のため欠落時は None。
    #[serde(default)]
    pub key_camelot_user: Option<String>,
    /// ファイルのタグから読んだ Key (Camelot 表記, 例 "5A")。取り込みのときに入る。タグに無いか、
    /// キーとして解釈できなければ None。同期ワイヤ互換のため欠落時は None。
    #[serde(default)]
    pub key_camelot_file: Option<String>,
    /// グルーピング (iTunes の "Grouping" / タグの TIT1・GRP1・©grp)。未設定なら None。
    /// 同期ワイヤ互換のため欠落時は None。
    #[serde(default)]
    pub grouping: Option<String>,
    // --- 並べ替え用の読み (#156。iTunes の Sort Name / Sort Artist / Sort Album / Sort Album Artist、
    // タグの TSOT・TSOP・TSOA・TSO2 / sonm・soar・soal・soaa / TITLESORT など)。
    // 未設定なら None で、並べ替えは表示値を畳んだもので行う (`natural_sort::sort_key`)。
    // 同期ワイヤ・旧サーバーの JSON に無くても読めるよう `default` を付ける。
    /// 曲名の読み (Sort Name)。
    #[serde(default)]
    pub sort_name: Option<String>,
    /// アーティストの読み (Sort Artist)。
    #[serde(default)]
    pub sort_artist: Option<String>,
    /// アルバムの読み (Sort Album)。
    #[serde(default)]
    pub sort_album: Option<String>,
    /// アルバムアーティストの読み (Sort Album Artist)。
    #[serde(default)]
    pub sort_album_artist: Option<String>,
}

impl Track {
    /// 曲が持つキー (Camelot)。手動の上書き ?? ファイルのキー。どちらも無ければ None (呼び出し側は解析値を使う)。
    /// 実効キーの順をここに置き、使う側で上書きとファイルのキーを別々に見ないようにする。
    pub fn own_key(&self) -> Option<&str> {
        self.key_camelot_user
            .as_deref()
            .or(self.key_camelot_file.as_deref())
    }
}

/// 並べ替え用の読み 4 項目 (#156)。タグから読んだ値を DB に入れるときなどにまとめて運ぶ。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SortFields {
    pub name: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
}

impl SortFields {
    /// どれも設定されていないか。
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.artist.is_none()
            && self.album.is_none()
            && self.album_artist.is_none()
    }
}

impl Serialize for Track {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        /// derive 生成の inherent `Track::serialize` (全フィールド) を呼ぶ薄いラッパー。
        struct Fields<'a>(&'a Track);
        impl Serialize for Fields<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                Track::serialize(self.0, serializer)
            }
        }
        #[derive(Serialize)]
        struct Wire<'a> {
            /// 非推奨: `trackId` の別名 (行 id ではない)。
            id: i64,
            #[serde(flatten)]
            fields: Fields<'a>,
        }
        Wire {
            id: self.track_id,
            fields: Fields(self),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Track {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // 旧ピアが送る `id` (行 id) は未知フィールドとして無視される。
        Track::deserialize(deserializer)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: i64,
    pub playlist_id: i64,
    pub persistent_id: Option<String>,
    pub parent_persistent_id: Option<String>,
    pub name: String,
    pub is_folder: bool,
    pub is_smart: bool,
    pub is_user_created: bool,
    pub track_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackState {
    pub is_playing: bool,
    pub current_track_id: Option<i64>,
    pub position_ms: u64,
    pub duration_ms: u64,
    /// シャッフルの ON/OFF。リモート API 経由でも変わるためフロントと同期する。
    pub shuffle: bool,
    /// リピートモード ("off"|"all"|"one")。
    pub repeat: RepeatMode,
    /// 音量 (0.0-1.0)。ReplayGain 適用前のユーザー設定値。
    pub volume: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub track_count: usize,
    pub playlist_count: usize,
    pub missing_files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub output_path: String,
    pub track_count: usize,
    pub playlist_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryStats {
    pub track_count: i64,
    pub playlist_count: i64,
    pub total_time_ms: i64,
    /// Artists ビューのアーティスト数 (表示名で束ねた数。旧 JSON に無くても読めるよう default)。
    #[serde(default)]
    pub artist_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueState {
    pub track_ids: Vec<i64>,
    pub current_index: Option<i64>,
    pub shuffle: bool,
    pub repeat: String,
    pub volume: f32,
}

/// トラックの編集可能フィールドのパッチ。
/// - `String` 系: `Some("")` で空文字に、`None` で変更なし
/// - 数値系の Option<Option<T>>: `Some(Some(v))` で設定、`Some(None)` で NULL に、`None` で変更なし
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TrackEdit {
    pub name: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub composer: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub comments: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub year: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option")]
    pub bpm: Option<Option<i64>>,
    pub rating: Option<i64>,
    #[serde(default, deserialize_with = "double_option")]
    pub track_number: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option")]
    pub track_count: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option")]
    pub disc_number: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option")]
    pub disc_count: Option<Option<i64>>,
    /// コンピレーション・フラグ。`Some(true/false)` で設定、`None` で変更なし。
    pub compilation: Option<bool>,
    /// 無効フラグ (チェックを外した曲)。`Some(true/false)` で設定、`None` で変更なし。
    /// DB のみ更新 (ファイルタグには書かない)。
    pub disabled: Option<bool>,
    /// 再生回数。`Some(Some(v))` で設定、`Some(None)` で NULL、`None` で変更なし。DB のみ。
    #[serde(default, deserialize_with = "double_option")]
    pub play_count: Option<Option<i64>>,
    /// スキップ回数。`Some(Some(v))` で設定、`Some(None)` で NULL、`None` で変更なし。DB のみ。
    #[serde(default, deserialize_with = "double_option")]
    pub skip_count: Option<Option<i64>>,
    /// Key の手動上書き (Camelot 表記)。`Some(Some(v))` で設定、`Some(None)` で解除
    /// (解析値へ戻す)、`None` で変更なし。DB のみ (XML の LWW 時計 date_modified は進めない)。
    #[serde(default, deserialize_with = "double_option")]
    pub key_camelot_user: Option<Option<String>>,
    /// 並べ替え用の読み (#156)。`Some(v)` で設定 (空文字・空白のみは未設定 = NULL に戻す)、`None` で変更なし。
    /// ファイルのタグ (TSOT 等) と iTunes XML の Sort 項目に書く。
    pub sort_name: Option<String>,
    pub sort_artist: Option<String>,
    pub sort_album: Option<String>,
    pub sort_album_artist: Option<String>,
}

/// `null` を「明示的にクリア」と扱うために、二重 Option を必要とする。
fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenreTagCount {
    pub tag: String,
    pub count: i64,
}

/// first-class Tag (Genre とは独立)。`namespace` が空文字なら free tag。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub id: i64,
    pub namespace: String,
    pub value: String,
}

/// タグとその付与曲数。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagCount {
    pub id: i64,
    pub namespace: String,
    pub value: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumRow {
    pub album_key: String,
    pub album: String,
    pub album_artist: String,
    pub is_compilation: bool,
    pub track_count: i64,
    pub cover_track_id: Option<i64>,
    pub cover_location_path: Option<String>,
    pub cover_file_exists: bool,
    pub total_time_ms: i64,
    pub year: Option<i64>,
    pub date_added: Option<String>,
    pub rating: Option<i64>,
    pub play_count: i64,
    pub bpm_min: Option<i64>,
    pub bpm_max: Option<i64>,
}

/// Artists ビュー (サーバ集約) が返すアーティスト 1 件分の情報。
/// `name` は表示名 (コンピレーションは "Various Artists" に束ねる)。
/// `artwork_track_id` / `artwork_location_path` は代表曲 (実ファイルがある曲を優先)。
/// パスはファイルが存在しない場合 None (ジャケットを引けないため)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistRow {
    pub name: String,
    pub album_count: i64,
    pub track_count: i64,
    pub artwork_track_id: Option<i64>,
    pub artwork_location_path: Option<String>,
}

// === Audio analysis (DJ 向け: BPM / key / energy / loudness / similarity) ===

/// 1 曲の解析結果。`track_analysis` テーブルに 1:1 で保存される。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackAnalysis {
    pub track_id: i64,
    /// 解析器のバージョン。アルゴリズム更新時に再解析判定へ使う。
    pub version: i64,
    pub analyzed_at: String,
    /// 解析で推定した BPM。
    pub bpm: Option<f64>,
    /// Camelot 表記 (例 "8A")。ハーモニックミキシング用。
    pub key_camelot: Option<String>,
    /// 人間可読のキー名 (例 "A minor")。
    pub key_name: Option<String>,
    /// ユーザーの手動 Key 上書き (Camelot 表記)。`tracks.key_camelot_user` を読み出し時に
    /// 合成する (track_analysis には保存しない)。`key_camelot` は常に解析値のまま。
    /// 実効キーは [`TrackAnalysis::effective_key_camelot`] を使う。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_camelot_user: Option<String>,
    /// ファイルのタグから読んだ Key (Camelot 表記)。`tracks.key_camelot_file` を、上と同じく合成する。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_camelot_file: Option<String>,
    /// エネルギー (0..1)。体感の激しさ・推進力の近似。
    pub energy: Option<f64>,
    /// EBU R128 統合ラウドネス (LUFS)。
    pub loudness_lufs: Option<f64>,
    /// ReplayGain 相当のゲイン (dB)。再生時の音量正規化に使う。
    pub replaygain_db: Option<f64>,
    /// 類似度計算用の特徴ベクトル (正規化済み)。
    pub vector: Vec<f64>,
    /// 波形オーバービュー (0..1 のピーク列)。一覧取得では空 (get_analysis でのみ充填)。
    #[serde(default)]
    pub peaks: Vec<f32>,
}

impl TrackAnalysis {
    /// 実効キー (Camelot)。手動上書き ?? ファイルのキー ?? 解析値。
    pub fn effective_key_camelot(&self) -> Option<&str> {
        self.own_key().or(self.key_camelot.as_deref())
    }

    /// 曲が持つキー ([`Track::own_key`] と同じ値)。解析値は含まない。
    fn own_key(&self) -> Option<&str> {
        self.key_camelot_user
            .as_deref()
            .or(self.key_camelot_file.as_deref())
    }

    /// `key_camelot` / `key_name` を実効キーで置き換えた版を返す。
    /// 上書きフィールドを知らない外部クライアント (LAN API) へ渡す用。
    pub fn into_effective_key(mut self) -> Self {
        if let Some(key) = self.own_key().map(str::to_string) {
            self.key_name = self.effective_key_name();
            self.key_camelot = Some(key);
        }
        self
    }

    /// 実効キーの人間可読名 ("A minor" 等)。解析値でなければ Camelot から導出する。
    pub fn effective_key_name(&self) -> Option<String> {
        match self.own_key() {
            Some(k) => crate::analyzer::similarity::camelot_to_key_name(k),
            None => self.key_name.clone(),
        }
    }
}

/// 解析進捗イベント (`analysis-progress`)。RipProgress と同じノリのタグ付き enum。
/// フィールド (track_id) も camelCase にするため `rename_all_fields` を併用する。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum AnalysisProgress {
    Start {
        total: usize,
    },
    Item {
        track_id: i64,
        done: usize,
        total: usize,
        ok: bool,
    },
    Finished {
        analyzed: usize,
        failed: usize,
    },
}

/// 解析状況のサマリ (バッジ表示用)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisStatus {
    /// 現行バージョンで解析済みの曲数。
    pub analyzed: i64,
    /// ファイルが存在する曲の総数 (解析対象母数)。
    pub total: i64,
}

/// 類似度検索の 1 ヒット (曲 + 距離。距離が小さいほど似ている)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimilarHit {
    pub track: Track,
    pub distance: f64,
}

// === CD / ripping models ===

/// 物理 CD ドライブから読み取った TOC + disc id。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscToc {
    /// `cd-discid` が返した freedb 形式の disc id (16 進)。
    pub freedb_id: String,
    /// MusicBrainz 形式の disc id (Base64-like)。
    pub musicbrainz_id: Option<String>,
    /// CD ドライブパス (例: /dev/sr0)。
    pub device: String,
    pub track_count: usize,
    /// 各トラックのフレーム単位の長さ (75 frames/sec)。
    pub track_lengths_sec: Vec<u32>,
    /// CD 全体のセクタ長 (info 用)。リードアウトのオフセット (MusicBrainz の TOC 照会に使う)。
    pub total_sectors: u32,
    /// 最初のトラック番号 (通常 1)。TOC 照会 (`GET /api/disc/lookup`) に使う。
    #[serde(default = "default_first_track")]
    pub first_track: u32,
    /// 各トラックの開始オフセット (セクタ、リードイン 150 を含む)。TOC 照会に使う。
    #[serde(default)]
    pub offsets: Vec<u32>,
}

fn default_first_track() -> u32 {
    1
}

/// MusicBrainz から取得したリリース候補。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseCandidate {
    pub release_id: String,
    pub title: String,
    pub artist: String,
    pub date: Option<String>,
    pub country: Option<String>,
    pub barcode: Option<String>,
    pub track_count: usize,
    pub tracks: Vec<ReleaseTrack>,
    pub cover_art_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseTrack {
    pub position: usize,
    pub title: String,
    pub artist: String,
    pub length_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EncodeFormat {
    Flac,
    Mp3,
    Alac,
    Wav,
}

impl EncodeFormat {
    pub fn extension(&self) -> &'static str {
        match self {
            EncodeFormat::Flac => "flac",
            EncodeFormat::Mp3 => "mp3",
            EncodeFormat::Alac => "m4a",
            EncodeFormat::Wav => "wav",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RipRequest {
    pub device: String,
    pub output_dir: Option<String>,
    pub format: EncodeFormat,
    /// 1-based トラック番号 (空なら全件)。
    pub tracks: Vec<usize>,
    /// 適用するメタデータ (見つからなければ None — その場合はトラック番号で命名)。
    pub release: Option<ReleaseCandidate>,
    /// 取り込み完了後にライブラリに追加するか。
    pub add_to_library: bool,
    /// トラックごとの扱い (取り込み済み検出の結果)。指定の無いトラックは取り込む。
    /// skip はリップ自体をしない。replace は既存曲を新しいファイルへ置き換える。
    #[serde(default)]
    pub track_actions: Vec<RipTrackAction>,
}

impl RipRequest {
    /// 実際に読み取るトラック番号 (昇順は要求のまま)。`tracks` が空ならリリースの全トラック、
    /// そこからスキップ指定のトラックを除く。`ripper::rip_cd` とジョブ状態 (`rip_job`) が同じ数え方をする。
    pub fn tracks_to_rip(&self) -> Result<Vec<usize>, String> {
        let all: Vec<usize> = if self.tracks.is_empty() {
            match self.release {
                Some(ref rel) => (1..=rel.track_count).collect(),
                None => {
                    return Err("No tracks specified and no release metadata available".to_string())
                }
            }
        } else {
            self.tracks.clone()
        };
        Ok(all
            .into_iter()
            .filter(|&n| self.action_of(n).0 != ItemAction::Skip)
            .collect())
    }

    /// トラックごとの扱い (取り込み済み検出の結果)。指定の無いトラックは取り込む。
    pub fn action_of(&self, position: usize) -> (ItemAction, Option<i64>) {
        self.track_actions
            .iter()
            .find(|a| a.position == position)
            .map(|a| (a.action, a.replace_track_id))
            .unwrap_or((ItemAction::Import, None))
    }
}

/// リッピング中のトラックの工程 (UI の「読み取り中 / エンコード中」表示用)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RipStage {
    Reading,
    Encoding,
}

// NOTE: 内部タグ付き enum では `rename_all` はバリアント名にしか効かない。
// struct バリアントのフィールド (output_path 等) も camelCase にするには
// `rename_all_fields` が別途必要 (無いと フロントが `outputPath` を読めず undefined になる)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum RipProgress {
    Start {
        total: usize,
    },
    TrackStart {
        index: usize,
        total: usize,
        label: String,
    },
    /// トラック内の進捗。`percent` はそのトラック全体 (読み取り+エンコード) に対する
    /// 0〜100 の割合で、`stage` は現在の工程。読み取りが大半の時間を占めるので
    /// 読み取り = 0〜90%、エンコード開始 = 90% として配分する (ripper.rs 参照)。
    TrackProgress {
        index: usize,
        percent: u8,
        stage: RipStage,
    },
    TrackDone {
        index: usize,
        output_path: String,
    },
    Done {
        written_files: Vec<String>,
        added_tracks: usize,
        /// 既存曲を置き換えた数。
        replaced_tracks: usize,
        /// 置き換え時に退避した旧ファイルの場所。
        moved_old_files: Vec<String>,
        /// 置き換えに失敗したトラックの説明 (既存曲・旧ファイルはそのまま)。
        replace_errors: Vec<String>,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportFileResult {
    pub added_tracks: usize,
    pub skipped: usize,
}

/// フォルダ取り込み (`import_folders`) の結果。
/// `skipped` は「既にライブラリにあるパス」、`failed` は「読み込み/追加に失敗」。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub imported: usize,
    pub skipped: usize,
    pub failed: usize,
}

/// 取り込み済み検出で一致した既存曲 (リップ / ファイル取り込み共通)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateHit {
    pub track_id: i64,
    pub name: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub total_time_ms: Option<i64>,
    pub location_path: Option<String>,
    pub health: crate::library_match::health::FileHealth,
    pub kind: crate::library_match::MatchKind,
}

/// CD の 1 トラック分の照合結果。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RipTrackDuplicates {
    pub position: usize,
    pub hits: Vec<DuplicateHit>,
}

/// `find_rip_duplicates` の入力 (選んだリリースのアルバム情報 + トラック)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RipDuplicateQuery {
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub tracks: Vec<ReleaseTrack>,
}

/// 取り込み / リップ時の 1 曲ごとの扱い。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ItemAction {
    #[default]
    Import,
    Skip,
    Replace,
}

/// `plan_import` の 1 ファイル分 (タグと照合結果)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPlanItem {
    pub path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    /// 同じパスの曲を除いた一致 (別ファイルとして取り込み済みの曲)。
    pub hits: Vec<DuplicateHit>,
    /// このパスそのものが既にライブラリにある (従来どおり黙ってスキップする対象)。
    pub already_imported_same_path: bool,
    /// `already_imported_same_path` のうち、表記の違うパス (リンク / ハードリンク経由など) で
    /// 同じ実体が登録済みのとき、その登録済みのパス。文字列として同じパスなら None。
    /// 確認ダイアログで「登録済み（同じファイル）」の行として見せるのに使う (E1)。
    #[serde(default)]
    pub registered_path: Option<String>,
    /// 取り込む側のファイル自体にゼロ埋め破損の疑いがある (既定でスキップする)。
    #[serde(default)]
    pub source_broken: bool,
}

/// `import_with_actions` の 1 ファイル分の指示。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportActionItem {
    pub path: String,
    pub action: ItemAction,
    #[serde(default)]
    pub replace_track_id: Option<i64>,
}

/// `import_with_actions` の 1 ファイル分の結果。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportActionResult {
    pub path: String,
    pub action: ItemAction,
    pub ok: bool,
    pub error: Option<String>,
    pub track_id: Option<i64>,
    /// 置き換えで新しく参照するようになったファイル。
    pub new_path: Option<String>,
    /// 置き換えで旧ファイルを退避した先 (退避した場合のみ)。
    pub old_file_moved_to: Option<String>,
}

/// `import_with_actions` の結果。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportActionsSummary {
    pub imported: usize,
    pub skipped: usize,
    pub replaced: usize,
    pub failed: usize,
    pub results: Vec<ImportActionResult>,
}

/// リップ時のトラックごとの扱い ([`RipRequest::track_actions`])。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RipTrackAction {
    pub position: usize,
    pub action: ItemAction,
    #[serde(default)]
    pub replace_track_id: Option<i64>,
}

/// 技術メタデータ一括再読み取り (#171) の結果。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TechMetaRefreshSummary {
    /// 読み直しの対象 (未取得列がある曲 + ファイルサイズが記録と違う曲) の総数。
    pub total: usize,
    /// ファイルから読み直して更新できた曲数。
    pub updated: usize,
    /// ファイルが見つからなかった曲数。
    pub missing: usize,
    /// ファイルはあるが読めなかった曲数 (非対応形式・破損など)。
    pub failed: usize,
    /// サイズを確認した曲数 (技術列が埋まっている曲)。
    #[serde(default)]
    pub checked: usize,
    /// サイズを確認しようとして stat できなかった曲数 (ファイルが無い・保存先に届かない)。
    /// 保存先がオフラインだと全件ここに入り、`total` は 0 になる。
    #[serde(default)]
    pub unchecked: usize,
}

/// リンク切れ再チェック (全曲の実ファイル有無の再確認) の結果。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCheckSummary {
    /// 確認した曲数 (= ライブラリの全曲数)。
    pub checked: usize,
    /// 確認後にファイルが見つからない曲数 (今回から欠損になった曲も含む)。
    pub missing: usize,
    /// 前回まではあったのに、今回見つからなくなった曲数。
    pub newly_missing: usize,
    /// 前回まではリンク切れだったのに、今回見つかった曲数。
    pub newly_found: usize,
}

// === Smart playlists ===

/// スマートプレイリストの条件。トップレベルのルール列 + 入れ子の条件グループを
/// 全/いずれか一致で組み合わせる (iTunes のサブ条件と同じ考え方)。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SmartCriteria {
    /// true = すべての条件に一致 (AND)、false = いずれか (OR)。
    pub match_all: bool,
    pub rules: Vec<SmartRule>,
    /// 入れ子の条件グループ。旧データ (フラットなルール列のみ) にも無いので `default`。
    #[serde(default)]
    pub groups: Vec<SmartGroup>,
    /// 上限曲数 (None で無制限)。
    pub limit: Option<usize>,
    /// 並び替えフィールド (UI 側 SortField 名)。
    pub sort_by: Option<String>,
    #[serde(default)]
    pub sort_desc: bool,
    /// 第 2 キー以降の並び替え (`sort_by` で同順位のときに順に使う)。Rules (YAML) の
    /// 複数キーソート用。旧データ・UI 作成分には無いので `default`、空なら出力しない。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub then_by: Vec<SmartSortKey>,
}

/// 並び替えの 1 キー (第 2 キー以降)。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SmartSortKey {
    pub field: String,
    #[serde(default)]
    pub desc: bool,
}

/// 入れ子の条件グループ。自身のルール列と子グループを `match_all` で組み合わせる。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SmartGroup {
    pub match_all: bool,
    #[serde(default)]
    pub rules: Vec<SmartRule>,
    #[serde(default)]
    pub groups: Vec<SmartGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SmartRule {
    /// フィールド名。`"playlist"` は「プレイリストに含まれる」条件で、
    /// `value` に参照先プレイリストの persistent_id を入れる。
    pub field: String,
    pub op: SmartOp,
    pub value: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SmartOp {
    Is,
    IsNot,
    Contains,
    NotContains,
    /// 前方一致 (文字列)。
    StartsWith,
    /// 後方一致 (文字列)。
    EndsWith,
    Gt,
    Lt,
    Gte,
    Lte,
    Exists,
    NotExists,
    /// 日付フィールドが「過去 N 日 / 週 / か月以内」(評価時点の現在時刻基準)。
    /// `value` は `"30d"` / `"2w"` / `"3m"` (正の整数 + 単位 d / w / m)。
    InLast,
    /// [`SmartOp::InLast`] の否定。日付が無い曲も一致する (isNot / notContains と同じ扱い)。
    NotInLast,
    /// 値を空白 (と `;` `,`) で区切ったタグを **すべて** 持つ (タグ単位の完全一致)。検索構文
    /// `genre:` と同じ判定 (`db::tracks::genre_has_tags`、docs/genre/design.md §3)。
    /// エディタではジャンルにだけ出す (#127)。数値のフィールドでは一致しない。
    HasTag,
}

// === Audio file conversion ===

/// 変換先の音声フォーマット (ffmpeg ベース)。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ConvertFormat {
    Mp3,
    Flac,
    Alac,
    Aac,
    Opus,
    Wav,
}

impl ConvertFormat {
    pub fn extension(&self) -> &'static str {
        match self {
            ConvertFormat::Mp3 => "mp3",
            ConvertFormat::Flac => "flac",
            ConvertFormat::Alac | ConvertFormat::Aac => "m4a",
            ConvertFormat::Opus => "opus",
            ConvertFormat::Wav => "wav",
        }
    }

    /// 埋め込みカバーアートを保持できるコンテナか。
    pub fn supports_cover(&self) -> bool {
        matches!(
            self,
            ConvertFormat::Mp3 | ConvertFormat::Flac | ConvertFormat::Alac | ConvertFormat::Aac
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvertRequest {
    pub track_ids: Vec<i64>,
    pub format: ConvertFormat,
    /// 非可逆フォーマットのビットレート (kbps)。None なら既定値。
    pub bitrate_kbps: Option<u32>,
    pub output_dir: String,
    /// 変換後のファイルをライブラリへ追加するか。
    pub add_to_library: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ConvertProgress {
    Start {
        total: usize,
    },
    Item {
        index: usize,
        total: usize,
        name: String,
        ok: bool,
    },
    Done {
        converted: usize,
        failed: usize,
        added: usize,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track_json() -> serde_json::Value {
        serde_json::json!({
            "trackId": 42,
            "persistentId": "000000000000002A",
            "name": "Song",
            "artist": null,
            "albumArtist": null,
            "composer": null,
            "album": null,
            "genre": null,
            "year": null,
            "rating": null,
            "playCount": null,
            "skipCount": null,
            "totalTimeMs": null,
            "dateAdded": null,
            "dateModified": null,
            "bpm": null,
            "comments": null,
            "locationRaw": null,
            "locationPath": null,
            "trackType": null,
            "disabled": false,
            "compilation": false,
            "discNumber": null,
            "discCount": null,
            "trackNumber": null,
            "trackCount": null,
            "fileExists": true,
            "lastPlayed": null
        })
    }

    /// JSON の `id` は行 id ではなく trackId の別名として出る。
    #[test]
    fn track_serializes_id_as_track_id_alias() {
        let mut track: Track = serde_json::from_value(sample_track_json()).unwrap();
        track.id = 7; // 内部の行 id は JSON に出ない
        let v = serde_json::to_value(&track).unwrap();
        assert_eq!(v["id"], 42);
        assert_eq!(v["trackId"], 42);
        assert_eq!(v["persistentId"], "000000000000002A");
        assert_eq!(v["name"], "Song");
        // 追加分 (default 付き) のフィールドもそのまま出る。
        assert!(v.as_object().unwrap().contains_key("grouping"));
    }

    /// `id` の無い JSON (新形式の想定) も、旧ピアの `id` (行 id) 付き JSON も読める。値は無視する。
    #[test]
    fn track_deserializes_without_id_and_ignores_legacy_id() {
        let track: Track = serde_json::from_value(sample_track_json()).unwrap();
        assert_eq!(track.track_id, 42);
        assert_eq!(track.id, 0);

        let mut legacy = sample_track_json();
        legacy["id"] = serde_json::json!(3);
        let track: Track = serde_json::from_value(legacy).unwrap();
        assert_eq!(track.track_id, 42);
        assert_eq!(track.id, 0, "旧ピアの行 id は採用しない");

        // 往復しても trackId は保たれる。
        let again: Track = serde_json::from_str(&serde_json::to_string(&track).unwrap()).unwrap();
        assert_eq!(again.track_id, 42);
    }

    #[test]
    fn analysis_progress_item_serializes_fields_in_camel_case() {
        let v = serde_json::to_value(AnalysisProgress::Item {
            track_id: 42,
            done: 1,
            total: 3,
            ok: true,
        })
        .unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "kind": "item",
                "trackId": 42,
                "done": 1,
                "total": 3,
                "ok": true
            })
        );
    }
}
