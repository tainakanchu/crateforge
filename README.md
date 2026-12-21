<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/crateforge-lockup-on-dark.svg" />
    <img src="assets/brand/crateforge-lockup-on-light.svg" alt="Crateforge" width="360" />
  </picture>
</h1>

iTunes 風音楽管理デスクトップアプリ。Tauri 2 + React 19 + Vite 6 + Rust 製。
DJ 向けの解析（BPM / Key(Camelot) / Energy）・類似度選曲・フォーマット変換・スマートプレイリストまで備えます。

`iTunes Library.xml` のインポート/エクスポート、CD リッピング (MusicBrainz 連携)、ローカルファイル取り込み、プレイリスト編集、ローカル再生まで **このアプリ単体で完結** します。

## 特徴

- 🚀 **大きなライブラリでも軽い**: SQLite (WAL) + 索引で 10,000+ トラックでも快適。React 側は `@tanstack/react-virtual` で行を仮想化。
- 📥📤 **iTunes Library.xml 互換**: 入出力とも Apple plist 形式 — rekordbox / Serato / Traktor などが読み取れる出力。
- 💿 **CD リッピング**: cdparanoia + flac/lame/ffmpeg。**MusicBrainz** で曲情報を自動取得、**Cover Art Archive** でジャケットも。
- 🎵 **ファイル取り込み**: FLAC / MP3 / M4A / WAV / Ogg / Opus / AIFF などのタグを `lofty` で読み取り。
- 📋 **プレイリスト編集**: 作成・名前変更・削除・フォルダ階層・複数選択追加・並び替え。
- ▶ **ローカル再生**: `rodio` (symphonia) で各種フォーマットを直接デコード。
- 📺 **キャスト再生**: 同じ LAN の Google Cast 端末 (Chromecast / Google TV / Cast スピーカー) へ再生先を切り替え。MP3 / AAC 対応。macOS では OS の AirPlay 出力でも鳴らせる見込み (動作は環境依存)。詳細は `docs/cast/design.md`。
- 📱 **モバイル / Android Auto**: LAN 公開した API を使う Expo 製モバイルクライアント（閲覧・端末再生・リモコン・オフライン DL）。Android は **Android Auto** にも対応し、[GitHub Releases](https://github.com/tainakanchu/crateforge/releases) の署名済み APK（`crateforge-android-<version>.apk`）で配布します。導入手順・検証方法・制約は [`clients/apps/mobile/README.md`](clients/apps/mobile/README.md)。
- 📦 **Nix 完結**: `flake.nix` で Rust/Node/GTK/WebKit/CD ツール/エンコーダ全部を宣言。
- 🤖 **AI 選曲**: ローカル HTTP API を内蔵し、Claude Code プラグイン `dj-curator` から「インプット → コンセプト → DJ 選曲の叩き台」を生成（下記）。

## クイックスタート

### 前提

- [Nix](https://nixos.org/) (flakes 有効) — toolchain と全ライブラリは Nix が用意します
- それ以外は不要 (Node.js / Rust / GTK / WebKit / dbus / ALSA / cdparanoia / flac / lame / ffmpeg / libdiscid / libclang を flake から提供)

### 起動

```bash
nix develop                # dev shell に入る
pnpm install               # 初回のみ
pnpm tauri dev             # デスクトップアプリを起動
```

### リリースビルド

```bash
nix develop
pnpm tauri build           # OS ネイティブパッケージを生成
```

`nix develop` 内では、全 worktree で cargo の target ディレクトリを共有するため `CARGO_TARGET_DIR` が `${XDG_CACHE_HOME:-~/.cache}/crateforge-target` に設定されます (並列ビルドによる OOM 防止と依存の再利用が目的)。そのため成果物は `src-tauri/target/` ではなく `$CARGO_TARGET_DIR/release/` (バンドルは `$CARGO_TARGET_DIR/release/bundle/`) に出力されます。`CARGO_TARGET_DIR` を自分で設定していればそちらが優先され、`CI` 環境では設定されません。

### Windows ビルド (.exe / .msi / .nsis)

Tauri は **OS 上で直接ビルドする方式が前提** です (Windows ビルドは Windows、macOS ビルドは macOS で)。
CI は次のように分かれています:

- `.github/workflows/ci.yml` — PR / main への push で走る**軽量チェック**（デスクトップ TS のテスト `pnpm test` + フロントの型チェック + `cargo test`、Windows は `cargo check`）。インストーラ生成や成果物アップロードはしません。アプリコードに無関係な変更 (docs / plugins) では走りません。
- `.github/workflows/release.yml` — **タグ `v*` を push したとき (または手動実行) だけ** Windows / macOS / Linux のフルビルドを行い、全成果物を添付した GitHub Release を自動作成します。同じタグで **Android APK**（Android Auto 対応・署名済み）もビルドし、desktop の Release とは独立に（APK の成否は desktop Release に影響しません）、両方成功した後に同じ Release へ添付します。
- `.github/workflows/mobile.yml` — `clients/**`（モバイル / TV / 共有パッケージ）の PR / main push で走るモバイル用チェック（型・テスト・`expo prebuild` 回帰・未署名 APK のビルドと検査）。署名鍵は使いません。

```bash
# 初回
git remote add origin git@github.com:<you>/crateforge.git
git push -u origin main
# ↑ push / PR では ci.yml の軽量チェックのみ (フルビルド・成果物生成はしない)。

# リリース (フルビルド + GitHub Release) を作りたいとき
git tag v0.1.0 && git push --tags
# ↑ tag を push すると release.yml が走り、下記を添付した GitHub Release を自動作成:
#   - Windows: 単体 .exe / portable .zip / .msi + setup .exe
#   - macOS:   .dmg + .app.zip (アプリ内アップデート用。自己署名 or ad-hoc 署名)  /  Linux: .AppImage + .deb
#   - Android: crateforge-android-<version>.apk + .apk.sha256 (Android Auto 対応。署名鍵は GitHub Secrets)
```

Android APK を出すには GitHub に Secrets（`CRATEFORGE_ANDROID_KEYSTORE_BASE64` / `_KEYSTORE_PASSWORD` / `_KEY_ALIAS` / `_KEY_PASSWORD`）と
変数（`CRATEFORGE_ANDROID_CERT_SHA256`）の登録が必要です。登録手順（既存の EAS keystore のエクスポートを含む）・鍵のバックアップ・versionCode の規則は
[`clients/apps/mobile/README.md`](clients/apps/mobile/README.md) の「メンテナ向け」を参照してください。

macOS 版を自己署名証明書で署名するには、Secrets（`APPLE_CERTIFICATE` / `APPLE_CERTIFICATE_PASSWORD`）と変数（`APPLE_SIGNING_IDENTITY`）を
登録します（未登録なら ad-hoc 署名）。証明書の作り方は [`.claude/skills/release/SKILL.md`](.claude/skills/release/SKILL.md) の「macOS の署名証明書」を参照してください。

ローカル Windows で直接ビルドしたい場合:

```powershell
# 必要: Node 20+, pnpm, Rust stable, MSVC Build Tools, WebView2 (Win11 は標準)
winget install --id=Microsoft.WebView2Runtime  # 念のため
winget install --id=Microsoft.VisualStudio.2022.BuildTools
# Rust + Node はそれぞれ rustup / nvm-windows などで

pnpm install
pnpm tauri build
# 成果物:
#   src-tauri\target\release\crateforge.exe
#   src-tauri\target\release\bundle\msi\*.msi
#   src-tauri\target\release\bundle\nsis\*-setup.exe
```

**注意**: Windows ビルドでは `discid` クレートを外しているため、**CD リッピング機能 (TOC 自動取得) は無効**になります (`compute_disc_id` で TOC を手動入力すれば MusicBrainz 検索はできます)。物理 CD リッピングを使うには Linux / macOS でビルドした版を使ってください。

### Nix を使わない場合

参考までに必要なシステム依存:

- 共通: Node.js 20+, Rust stable, pkg-config, libclang (bindgen 用)
- Linux: `libgtk-3-dev`, `libwebkit2gtk-4.1-dev`, `libsoup-3.0-dev`, `libdbus-1-dev`, `libasound2-dev`, `librsvg2-dev`, `libdiscid-dev`, `cdparanoia`, `flac`, `lame`, `ffmpeg`
- macOS: 不要 (Xcode CLT + `brew install libdiscid cdparanoia flac lame ffmpeg`)
- Windows: WebView2 + cdparanoia/flac/lame/ffmpeg を別途 PATH に

上記はローカル開発用。配布ビルド (GitHub Release の macOS .app / Linux AppImage) では、libdiscid (LGPL-2.1-or-later) を `third_party/libdiscid/libdiscid.env` で固定した版・SHA-256 のソースから `scripts/build-libdiscid.sh` でビルドして同梱し、対応するソース tarball を各 Release に添付する。libdiscid を更新するときは同ディレクトリの `COPYING` / `AUTHORS` も差し替え、`node scripts/gen-licenses.mjs` を再実行すること。

## 使い方

### ライブラリ操作

| 操作 | 方法 |
|---|---|
| iTunes XML を取り込む | ツールバー「📥 Import XML」 |
| 既存の音楽ファイルを取り込む | ツールバー「🎵 Add Files」(複数選択可) / 「📁 Add Folder」(フォルダを丸ごと・サブフォルダも再帰的に走査、取り込み済みはスキップ) / ウィンドウへファイル・フォルダをドラッグ&ドロップ |
| CD から取り込む | ツールバー「💿 Rip CD」(下記参照) |
| iTunes XML を書き出す | ツールバー「📤 Export XML」 |

### 検索 / 再生

- `/` で検索フォーカス、タイトル/アーティスト/アルバム/ジャンル/コメントを部分一致
- プレイリスト表示中は検索ボックス横のスコープ切り替えで「このプレイリスト」(既定) /
  「ライブラリ全体」を選べる
- トラックダブルクリックで再生、`Space` で再生/一時停止
- `Ctrl/Cmd+クリック`、`Shift+クリック` で複数選択

### 検索構文

空白区切りのトークンは AND で結合される。`キー:値` はフィールド指定、それ以外は
タイトル/アーティスト/アルバム/アルバムアーティスト/ジャンル/コメントへの部分一致になる。
値に空白を含めたいときは `artist:"daft punk"` のように二重引用符で囲む。

| 書き方 | 意味 |
| --- | --- |
| `daft punk` | フリーテキスト (両方を含む) |
| `artist:daft` / `artist:"daft punk"` | アーティスト名の部分一致 |
| `album:discovery` / `albumartist:aphex` | アルバム / アルバムアーティスト |
| `genre:house` / `genre:"house techno"` | ジャンルタグの完全一致 (`DeepHouse` だけの曲は `genre:house` に一致しない。空白で並べるとすべてのタグを持つ曲) |
| `comment:classic` | コメントの部分一致 |
| `year:2018` / `year:2015-2020` | 発売年 (単一 / 範囲) |
| `rating:5` / `rating:4-5` / `rating:0` | 星 0〜5 (0 = 未評価) |
| `bpm:128` / `bpm:120-128` | BPM (単一は ±2、解析値優先) |
| `key:8A` / `key:1m` / `key:Am` | キー完全一致 (Camelot / Open Key / Classic、異名同音・大文字小文字は不問) |
| `key:compat:8A` | 8A とハーモニックに繋がるキー (8A / 8B / 7A / 9A) |
| `energy:60-100` | エネルギー (0〜1 でも 0〜100 でも可) |
| `analyzed:yes` / `analyzed:no` | 解析済み / 未解析 |
| `missing:yes` / `missing:no` | ファイルが見つからない (リンク切れ) / ある |

例: `artist:"daft punk" year:2001 key:compat:8A analyzed:yes`

### プレイリスト

- サイドバー右の `＋` / `📁＋` で新規作成
- ダブルクリックで名前変更、右クリックで削除
- トラックを右クリック → 「Add to playlist」(複数選択時はまとめて追加)
- プレイリスト表示中は右クリックメニューから「Remove from this playlist」も可

### CD リッピング (💿 Rip CD)

1. **Drive** を入力して「🔍 Detect Disc」
   - Linux: `/dev/cdrom` / `/dev/sr0`、macOS: `disk1`、Windows: `D:`
2. TOC が読まれ、自動的に MusicBrainz を引いて候補アルバムを表示
3. 必要に応じてリリースを選び直し、トラックを選択
4. **Format** を選択 (FLAC / ALAC / MP3 / WAV)
5. **Output** フォルダを指定して「▶ Start Ripping」
6. 進捗が下部にライブ表示。完了後は自動的にライブラリに追加 (`Add ripped tracks to library` ON 時)

#### WSL2 で物理 CD を使うには

WSL2 はデフォルトでは USB CD ドライブを認識しません。Windows 側で:

```powershell
# Install usbipd-win
winget install --interactive --exact dorssel.usbipd-win

# List devices and attach to WSL2
usbipd list
usbipd bind --busid <id>
usbipd attach --wsl --busid <id>
```

WSL2 側で `/dev/sr0` などが見えれば OK。

## プラグイン (AI 選曲 / Claude Code)

Crateforge は **ローカル HTTP API サーバー** を内蔵しており、Claude Code プラグイン **`dj-curator`** から
「何らかのインプット（イベントのフライヤー / テーマ・ムード / 参照曲）→ コンセプトのヒアリング → DJ 選曲の叩き台」
を生成できます。AI は **候補プールの選定に集中**し、**曲順は GUI で人間が詰める** 方針です。
選曲は **メタデータ主体**（レーティング / ジャンル / 年代）で、BPM/Key/Energy はあれば使うボーナス扱い。

### 1. API サーバーを有効化

アプリの **設定 → 「AI 連携 / API」** で API サーバーを有効化します（既定 `127.0.0.1:8787`、デフォルトは OFF）。
ループバックのみで待受するローカル API です。

### 2. プラグインを導入

このリポジトリ自体が plugin marketplace になっています。Claude Code で:

```
/plugin marketplace add tainakanchu/crateforge
/plugin install dj-curator@crateforge
```

### 3. 選曲ワークスペースで使う

選曲の方針・嗜好（レーティング基準・好み・避ける曲・DJ の色など）は、各自で運用する
「選曲ワークスペース repo」の `CLAUDE.md` / `rules/` に置きます
（ひな形: `plugins/dj-curator/skills/build-set/workspace-template/`）。
そのディレクトリで Claude Code を開き:

```
/dj-curator:build-set inputs/flyer.png
/dj-curator:build-set 夏の夕暮れの chill house、90分、ゆるめスタート
```

コンセプトをヒアリングした上で、ライブラリから候補を選んで **新規プレイリストを作成**し、
各曲の選定根拠レポート（Markdown）を返します。曲順はアプリの GUI で詰めてください。

詳細は [`plugins/dj-curator/README.md`](plugins/dj-curator/README.md) を参照。

## 構成

```
crateforge/
├── flake.nix                          # Nix dev shell (toolchain + libs + encoders)
├── package.json                       # Node deps & scripts
├── vite.config.ts
├── index.html
├── tsconfig.json
│
├── src/                               # === React frontend ===
│   ├── main.tsx / App.tsx / styles.css / env.d.ts
│   ├── types/                         # 機能別 TS 型定義
│   │   ├── index.ts (re-export)
│   │   ├── track.ts / playlist.ts / playback.ts
│   │   ├── library.ts / ripper.ts
│   ├── api/                           # Tauri command 薄ラッパ
│   │   ├── library.ts                 #   import/export/files/search/stats
│   │   ├── playlists.ts               #   CRUD + tracks
│   │   ├── playback.ts                #   play/pause/seek/recent
│   │   └── ripper.ts                  #   detect/lookup/rip + progress event
│   ├── store/useStore.ts              # zustand store
│   └── components/
│       ├── Toolbar.tsx                #   Import/Add/Rip/Export
│       ├── Sidebar.tsx                #   Library + Playlist tree (CRUD)
│       ├── SearchBar.tsx              #   debounced search
│       ├── TrackTable.tsx             #   virtualized + context menu
│       ├── PlayerBar.tsx              #   transport controls
│       └── ripper/RipDialog.tsx       #   TOC → MB → encode → progress
│
└── src-tauri/                         # === Rust backend ===
    ├── Cargo.toml / build.rs / tauri.conf.json
    ├── capabilities/default.json
    ├── icons/
    └── src/
        ├── main.rs / lib.rs           # entry + module wiring
        ├── models.rs                  # 全共有型 (Track/Playlist/DiscToc/...)
        │
        ├── db/                        # SQLite (WAL)
        │   ├── mod.rs                 #   Database::open
        │   ├── schema.rs              #   CREATE TABLE
        │   ├── tracks.rs              #   trackテーブル CRUD + import
        │   ├── playlists.rs           #   playlist + playlist_tracks CRUD
        │   └── stats.rs               #   library stats + app_state
        │
        ├── itunes_xml/                # iTunes Library.xml ⇄ DB
        │   ├── parser.rs              #   streaming SAX parser
        │   └── writer.rs              #   plist XML serializer
        │
        ├── audio/                     # rodio + position tracking
        │   └── mod.rs
        │
        ├── importer/                  # 音声ファイル → DB (lofty)
        │   └── mod.rs
        │
        ├── metadata/                  # MusicBrainz + Cover Art Archive
        │   ├── mod.rs
        │   ├── disc_id.rs             #   MB disc-id 自前計算 (テスト付き)
        │   ├── musicbrainz.rs         #   /ws/2/discid REST
        │   └── cover_art.rs           #   coverartarchive.org
        │
        ├── cd_ripper/                 # CD → ファイル + DB
        │   ├── mod.rs
        │   ├── toc.rs                 #   libdiscid 経由で TOC + MB id
        │   ├── encoder.rs             #   flac/lame/ffmpeg/wav ディスパッチ
        │   └── ripper.rs              #   cdparanoia → encode → DB → event
        │
        └── commands/                  # tauri::command 群 (機能別)
            ├── mod.rs
            ├── library.rs             #   import/export/files/tracks/stats
            ├── playlists.rs           #   CRUD
            ├── playback.rs            #   play/pause/seek/recent
            └── ripping.rs             #   detect/lookup/compute/rip
```

## アーキテクチャ

```
┌──────────────────────┐  invoke / event   ┌──────────────────────────┐
│  React (Vite, 1420)  │ ────────────────▶ │  Rust (tauri)            │
│  - zustand store     │                   │  ├ db (SQLite + WAL)     │
│  - virtualized list  │                   │  ├ itunes_xml (R/W)      │
│  - RipDialog UI      │                   │  ├ audio (rodio)         │
└──────────────────────┘                   │  ├ importer (lofty)      │
                                           │  ├ metadata (MusicBrainz)│
                                           │  └ cd_ripper             │
                                           │      ↓ subprocess        │
                                           │   cdparanoia / flac /    │
                                           │   lame / ffmpeg          │
                                           └──────────────────────────┘
```

- フロントは表示と編集 UI のみ。状態の真実は SQLite に常駐。
- リッピング進捗は Rust → React へ `rip-progress` イベントで逐次配信。
- MusicBrainz は `User-Agent` 必須・1 req/sec の rate limit に従って実装。

## 出力 XML 互換性

- `Major/Minor Version` / `Date` / `Application Version` / `Library Persistent ID` ヘッダ
- `Tracks` 辞書 (Track ID キー、全フィールド埋め)
- `Playlists` 配列 (Persistent ID / Parent Persistent ID でフォルダ階層、`Playlist Items` で trackId 参照)
- 文字列は `&` `<` `>` を数値文字参照でエスケープ
- ファイルパスは `file://` URL に percent-encode

DJ ソフトで読み取れない症状があれば issue に XML 断片を添えて報告してください。

## 制約 / 今後

- スマートプレイリストの判定条件はアプリ内の SmartPlaylistEditor で編集できます。ただし iTunes XML の `Smart Info` / `Smart Criteria` は読み込み・書き出しともに保持しません (条件は Crateforge 側で保持します)。
- ライブラリ全体の置換のみ対応 (既存 XML への差分マージは未実装)。
- ドラッグ&ドロップでのプレイリスト追加とプレイリスト内の手動並べ替えに対応しています (#162)。右クリックメニューからも同じ操作ができます。
- WSL2 では物理 CD が直接見えないため usbipd 必須。
- CD リッピング進捗の % 表示は cdparanoia の標準出力を解析していないため、現状はトラック単位の表示のみ。
- キャスト再生 (Google Cast) は現状 MP3 / AAC のみ・デスクトップからの操作のみ。今後: P1 = モバイルからのキャスト操作 / iOS の AirPlay、P2 = 対応コーデック追加・アートワーク表示・DLNA。

## ライセンス

[MIT License](LICENSE) © 2026 tainakanchu

サードパーティ: `dj-curator` プラグインに同梱の字体変換データ (`src-tauri/src/text_fold/gen/`) は [OpenCC](https://github.com/BYVoid/OpenCC) (Apache-2.0) 由来です。
