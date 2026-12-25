pub mod activity;
pub mod analysis;
#[cfg(test)]
mod analysis_cache_tests;
pub mod backup;
pub mod duplicates;
pub mod generation;
pub(crate) mod list_cache;
pub mod playback;
pub mod playlists;
pub mod schema;
#[cfg(test)]
mod search_smart_tests;
pub mod smart_eval;
pub mod stats;
pub mod sync;
pub mod tag_recheck;
pub mod tags;
pub mod tracks;
#[cfg(test)]
mod windowed_list_tests;

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, Result};

static PERSISTENT_ID_NONCE: AtomicU64 = AtomicU64::new(0);
pub(crate) const MAX_CONSTRAINT_ATTEMPTS: usize = 8;

/// このプロセス内でスキーマ作成 + マイグレーション済みの DB ファイルパス。
/// 各コマンドが都度 `Database::open` する設計なので、毎回 migrate すると
/// 全件スキャンを含む確認処理がリクエストごとに走ってしまう (#213)。
/// 1 パスにつき初回の open だけ migrate し、以降は省く。
/// ロックは migrate 中も保持し、初回 open が並行しても二重に migrate しないようにする。
static MIGRATED_PATHS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn migrated_paths() -> &'static Mutex<HashSet<String>> {
    MIGRATED_PATHS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// `app_dir` の DB を「未マイグレーション」扱いに戻す。DB ファイルを
/// 差し替えた (バックアップからの復元など) 後に呼び、次の open で
/// 古いスキーマにもマイグレーションが走るようにする。
pub fn forget_migrated(app_dir: &Path) {
    let key = app_dir.join("library.db").to_string_lossy().to_string();
    migrated_paths()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&key);
    // DB ファイルが差し替わったので、世代カウンタに基づくキャッシュ (解析ベクトル) をすべて無効にする。
    // 復元後の DB の世代値・uid が差し替え前と一致しうるため (`generation` のモジュール doc)。
    generation::bump_epoch();
}

/// ライブラリの版 ([`Database::library_version`])。中身は一覧の ID 列キャッシュと同じ判定用の値。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LibraryVersion(list_cache::Stamp);

pub struct Database {
    pub(crate) conn: Connection,
    #[allow(dead_code)]
    pub path: String,
    /// 一覧の ID 列キャッシュ ([`list_cache`])。ファイルの DB はパスごとに共有 (どのコネクションからも
    /// 同じ)、テスト用のインメモリ DB は個体ごとに別。
    lists: list_cache::Handle,
    /// パース済みの解析ベクトルのキャッシュ ([`analysis::AnalysisCache`])。ファイルの DB はパスごとに
    /// 共有 (どのコネクションからも同じ)、テスト用のインメモリ DB は個体ごとに別。
    analysis_cache: analysis::AnalysisCache,
}

impl Database {
    pub fn open(app_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(app_dir).ok();
        let db_path = app_dir.join("library.db");
        let path_str = db_path.to_string_lossy().to_string();
        let conn = Connection::open(&db_path)?;
        // busy_timeout: バックグラウンド解析ワーカと UI コマンドが別コネクションで
        // 同時アクセスしても SQLITE_BUSY で即失敗しないように待つ。
        // 下の `journal_mode=WAL` もロックを取るので、その前に設定する
        // (後ろに置くと、API の書き込みが続いている間に WAL の設定が待たずに
        // `database is locked` で失敗し、500 を返していた)。
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        // temp_store / cache_size: ソートや一時テーブルをメモリ上で行い、ページキャッシュを
        // 約 32MB (負値は KiB 指定) に広げる。いずれもコネクション単位の設定。
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; \
             PRAGMA temp_store=MEMORY; PRAGMA cache_size=-32000;",
        )?;
        let mut db = Database {
            conn,
            lists: list_cache::Handle::new(&path_str, Some(&db_path)),
            analysis_cache: analysis::analysis_cache_for(Some(&path_str)),
            path: path_str,
        };
        db.lists.watch(&mut db.conn)?;
        register_functions(&db.conn)?;
        {
            let mut done = migrated_paths().lock().unwrap_or_else(|e| e.into_inner());
            if !done.contains(&db.path) {
                schema::create_tables(&db.conn)?;
                migrate(&db.conn)?;
                // 失敗時は `?` で抜けるので記録されず、次の open で再試行される。
                done.insert(db.path.clone());
            }
        }
        Ok(db)
    }

    /// テスト用: このパスがマイグレーション済みとして記録されているか。
    #[cfg(test)]
    fn is_marked_migrated(app_dir: &Path) -> bool {
        let key = app_dir.join("library.db").to_string_lossy().to_string();
        migrated_paths()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&key)
    }

    /// エクスポート用の読み取りスナップショットトランザクションを開始する。
    /// WAL モードの DEFERRED トランザクションにより、トランザクション開始時点の
    /// スナップショット (repeatable-read) が得られる。
    pub fn read_txn(&self) -> rusqlite::Result<rusqlite::Transaction<'_>> {
        self.conn.unchecked_transaction()
    }

    /// 複数の書き込みをまとめるトランザクションを開始する (commit で確定、drop で rollback)。
    pub fn write_txn(&self) -> rusqlite::Result<rusqlite::Transaction<'_>> {
        self.conn.unchecked_transaction()
    }

    /// 入れ子にできる書き込みトランザクション。まだトランザクションの外なら新しく始め
    /// (`immediate` なら最初から書き込みロックを取る)、既に外側のトランザクションの中なら
    /// 何もしない ([`WriteTxn::Nested`]: 確定・取り消しは外側に任せる)。
    /// 内側の手順がエラーを返したら、外側はそのエラーで全体を取り消す前提 (途中まで書いた分も外側の rollback で消える)。
    pub(crate) fn nested_txn(&self, immediate: bool) -> rusqlite::Result<WriteTxn<'_>> {
        if !self.conn.is_autocommit() {
            return Ok(WriteTxn::Nested(&self.conn));
        }
        let behavior = if immediate {
            rusqlite::TransactionBehavior::Immediate
        } else {
            rusqlite::TransactionBehavior::Deferred
        };
        Ok(WriteTxn::Own(rusqlite::Transaction::new_unchecked(
            &self.conn, behavior,
        )?))
    }
}

/// [`Database::nested_txn`] のトランザクション。`Own` は drop で rollback、`Nested` は外側に任せる。
pub(crate) enum WriteTxn<'a> {
    Own(rusqlite::Transaction<'a>),
    Nested(&'a Connection),
}

impl std::ops::Deref for WriteTxn<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        match self {
            WriteTxn::Own(t) => t,
            WriteTxn::Nested(c) => c,
        }
    }
}

impl WriteTxn<'_> {
    pub(crate) fn commit(self) -> Result<()> {
        match self {
            WriteTxn::Own(t) => t.commit(),
            WriteTxn::Nested(_) => Ok(()),
        }
    }
}

/// スカラー関数の引数を文字列として読む (NULL は None、数値は文字列にする)。
fn text_arg(ctx: &rusqlite::functions::Context<'_>, idx: usize) -> Result<Option<String>> {
    use rusqlite::types::ValueRef;
    Ok(match ctx.get_raw(idx) {
        ValueRef::Null => None,
        ValueRef::Text(t) | ValueRef::Blob(t) => Some(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Integer(n) => Some(n.to_string()),
        ValueRef::Real(f) => Some(f.to_string()),
    })
}

/// SQL から呼べるアプリ定義スカラー関数・照合順序を登録する。`open` / `open_memory` の両方で使う。
/// `fold(text, level)`: CJK 字体ゆれを `level` (0=Off/1=Light/2=Standard) まで畳む。
/// NULL 列は NULL のまま返す。決定的なので SQLITE_DETERMINISTIC を付ける。
fn register_functions(conn: &Connection) -> Result<()> {
    conn.create_scalar_function(
        "fold",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let text: Option<String> = ctx.get(0)?;
            let level: i64 = ctx.get(1)?;
            Ok(text
                .map(|t| crate::text_fold::fold(&t, crate::text_fold::FoldLevel::from_i64(level))))
        },
    )?;
    // `has_genre_tag(genre, tags, level)`: 曲の genre が `tags` に書かれたタグをすべて持つか
    // (タグ単位の完全一致。docs/genre/design.md §3)。検索構文 `genre:` と API `?genre=` が使う。
    // 区切り規則と fold は Rust の `genre_has_tags` 1 か所。genre が NULL なら 0。
    conn.create_scalar_function(
        "has_genre_tag",
        3,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let genre: Option<String> = ctx.get(0)?;
            let tags: Option<String> = ctx.get(1)?;
            let level = crate::text_fold::FoldLevel::from_i64(ctx.get(2)?);
            Ok(match (genre, tags) {
                (Some(genre), Some(tags)) => tracks::genre_has_tags(&genre, &tags, level),
                _ => false,
            })
        },
    )?;
    // `album_dir_key(location_path)`: 不明なアルバムをフォルダで分けるキー (ALBUM_KEY_EXPR の `unkd:`。#281)。
    // 親フォルダを区切り・ASCII の大文字小文字をそろえて返す。NULL なら空文字。
    conn.create_scalar_function(
        "album_dir_key",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let path: Option<String> = ctx.get(0)?;
            Ok(path.map(|p| tracks::album_dir_key(&p)).unwrap_or_default())
        },
    )?;
    // `sort_key(読み, 表示値)`: 一覧の並べ替えのキー (#156)。読み (Sort Name など) があればそれ、
    // 無ければ表示値を、全角半角・カタカナ→ひらがな・大文字小文字を畳んで返す
    // (`natural_sort::sort_key`)。どちらも空なら NULL。`COLLATE NATSORT` と組み合わせて使う。
    // 列に持たず ORDER BY で計算するので、取り込み・編集・同期などどの書き込み経路でも追従が要らない。
    // ASCII だけの値は確保せずそのまま返すので、欧文のライブラリではほぼ従来どおりの負荷。
    conn.create_scalar_function(
        "sort_key",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let explicit = text_arg(ctx, 0)?;
            let display = text_arg(ctx, 1)?;
            Ok(
                crate::natural_sort::sort_key(explicit.as_deref(), display.as_deref())
                    .map(std::borrow::Cow::into_owned),
            )
        },
    )?;
    // 自然順の照合順序 (D10): "Song 2" < "Song 10"、大文字小文字は区別しない。
    // 一覧の ORDER BY 専用 (インデックス・ビューには使わない = 外部ツールで DB を開いても壊れない)。
    conn.create_collation("NATSORT", crate::natural_sort::natural_cmp)?;
    Ok(())
}

impl Database {
    /// 一覧 `list` (スコープ・検索語・並び順を表す文字列) の表示順の track_id 列。
    /// ライブラリが書き換わるまでプロセス内で使い回す ([`list_cache`])。
    pub(crate) fn cached_list_ids(
        &self,
        list: &str,
        compute: impl FnOnce() -> Result<Vec<i64>>,
    ) -> Result<std::sync::Arc<Vec<i64>>> {
        self.lists.get_or_compute(list, compute)
    }

    /// ライブラリの版を読む (計算を始める前に呼ぶ)。一覧以外のプロセス内キャッシュ用 (#297)。
    /// 計算のあと [`Self::library_version_settled`] で覚えてよい値にし、使う前に
    /// [`Self::library_revalidate`] で確かめる。判定は一覧の ID 列キャッシュ ([`list_cache`]) と同じ。
    pub fn library_version(&self) -> LibraryVersion {
        LibraryVersion(self.lists.stamp())
    }

    /// `before` から今までに書き込みが入っていなければ、覚えてよい版 (入っていたら None = 覚えない)。
    pub fn library_version_settled(&self, before: LibraryVersion) -> Option<LibraryVersion> {
        self.lists.settled(before.0).map(LibraryVersion)
    }

    /// `version` の時点から、ライブラリ (一覧に関係するテーブル) が書き換わっていなければ、
    /// 今の時点に付け替えた版を返す (書き換わっていたら None)。呼び出し側は返った版で覚え直す。
    ///
    /// 確実に気づけるもの: このプロセスの、一覧に関係するテーブルへの書き込みと、DB の差し替え (復元)。
    /// 別プロセス (や見張りの無いコネクション) の書き込みは data_version の変化で気づくが、前回の確認から
    /// 今回の確認までのあいだに、このプロセスの (一覧に関係しない) コミットも入っていると、どちらの
    /// せいで変わったか区別できず見落とす。一覧のキャッシュと同じく、呼び出し側で寿命 ([`list_cache::TTL`])
    /// を設けて上限を決めること。
    pub fn library_revalidate(&self, version: &LibraryVersion) -> Option<LibraryVersion> {
        self.lists.revalidate(&version.0).map(LibraryVersion)
    }

    /// 一覧以外のプロセス内キャッシュの寿命 (一覧の ID 列キャッシュと同じ)。
    pub const LIBRARY_CACHE_TTL: std::time::Duration = list_cache::TTL;

    /// このコネクションでは一覧の ID 列キャッシュを使わない (毎回計算し、覚えない)。
    /// HTTP API の問い合わせ用: 外部クライアントの検索が、デスクトップの一覧のキャッシュを追い出さない。
    pub fn bypass_list_cache(mut self) -> Self {
        self.lists.set_bypass(true);
        self
    }

    /// テスト・計測用: 覚えた ID 列を全部捨てる。
    #[cfg(test)]
    pub(crate) fn drop_list_cache(&self) {
        self.lists.drop_all();
    }

    /// テスト用: 直前の書き込みから十分に時間がたったことにする (直後の計算も覚える)。
    #[cfg(test)]
    pub(crate) fn settle_list_cache(&self) {
        self.lists.settle();
    }
}

#[cfg(test)]
impl Database {
    /// テスト用のインメモリ DB (スキーマ + マイグレーション適用済み)。
    pub fn open_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut db = Database {
            conn,
            path: ":memory:".to_string(),
            lists: list_cache::Handle::new(&format!(":memory:{n}"), None),
            analysis_cache: analysis::analysis_cache_for(None),
        };
        db.lists.watch(&mut db.conn)?;
        register_functions(&db.conn)?;
        schema::create_tables(&db.conn)?;
        migrate(&db.conn)?;
        Ok(db)
    }
}

/// 指定テーブルに列が存在するか (PRAGMA table_info)。
fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    // table 名はコード内リテラルのみ (ユーザー入力ではない) なので format! で安全。
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `CREATE TABLE IF NOT EXISTS` では既存 DB に新カラムが追加されないため、
/// 後付けカラムは冪等な `ALTER TABLE ADD COLUMN` でここに集約する。
fn migrate(conn: &Connection) -> Result<()> {
    if !column_exists(conn, "tracks", "last_played")? {
        conn.execute_batch("ALTER TABLE tracks ADD COLUMN last_played TEXT;")?;
    }
    if !column_exists(conn, "playlists", "smart_criteria")? {
        conn.execute_batch("ALTER TABLE playlists ADD COLUMN smart_criteria TEXT;")?;
    }
    // Key の手動上書き (Camelot 表記)。解析値 (track_analysis.key_camelot) とは別に
    // tracks 側へ持つことで、再解析・解析行の作り直しで消えないようにする (#172)。
    if !column_exists(conn, "tracks", "key_camelot_user")? {
        conn.execute_batch("ALTER TABLE tracks ADD COLUMN key_camelot_user TEXT;")?;
    }
    // key_camelot_file: ファイルのタグから読んだ Key (Camelot 表記)。
    // key_tag_written: アプリがその曲のファイルへ最後に書いた Key (書いた文字のまま)。ファイルのキーがこの文字の
    // ままなら、ほかのアプリの値ではないので書き換えてよい (`organizer::KeyWrite`)。画面には出さない。
    for col in ["key_camelot_file", "key_tag_written"] {
        if !column_exists(conn, "tracks", col)? {
            // 列名はコード内リテラルのみなので format! で安全。
            conn.execute_batch(&format!("ALTER TABLE tracks ADD COLUMN {col} TEXT;"))?;
        }
    }
    // グルーピング (iTunes "Grouping" / タグの TIT1・GRP1・©grp)。スマートプレイリストの条件に使う。
    if !column_exists(conn, "tracks", "grouping")? {
        conn.execute_batch("ALTER TABLE tracks ADD COLUMN grouping TEXT;")?;
    }
    // 並べ替え用の読み (#156。iTunes の Sort Name など)。NULL = 未設定 (表示値で並べる)。
    // 並べ替えのキーは列に持たず、ORDER BY で `sort_key(読み, 表示値)` を計算する
    // (`register_functions`。どの書き込み経路でも追従の漏れが無いように)。
    for col in SORT_COLUMNS {
        if !column_exists(conn, "tracks", col)? {
            // 列名はコード内リテラルのみなので format! で安全。
            conn.execute_batch(&format!("ALTER TABLE tracks ADD COLUMN {col} TEXT;"))?;
        }
    }
    migrate_persistent_ids(conn)?;
    migrate_track_analysis(conn)?;
    migrate_search_text(conn)?;
    migrate_sync_tables(conn)?;
    migrate_tags(conn)?;
    migrate_tech_meta(conn)?;
    migrate_smart_rating_literals(conn)?;
    migrate_sync_base_key_override(conn)?;
    // 再生キュー / 再生状態の永続化 (#159)。
    playback::migrate_playback_tables(conn)?;
    // 操作履歴 (#126)。
    activity::migrate_activity_table(conn)?;
    // 以前の版が読み落としたタグの読み直し待ち。persistent ID と sync_track を見るので、それらの後に行う。
    tag_recheck::migrate_tag_recheck(conn)?;
    // キャッシュ無効化用の世代カウンタとトリガ (#213)。テーブルを作り直すマイグレーション
    // (migrate_track_analysis など) でトリガが消えるので、それらの後 = 最後に張る。
    generation::install(conn)?;
    Ok(())
}

/// 並べ替え用の読みの列 (#156)。
pub(crate) const SORT_COLUMNS: [&str; 4] = [
    "sort_name",
    "sort_artist",
    "sort_album",
    "sort_album_artist",
];

/// 技術メタデータ列 (#171)。すべて NULL 許容で、未取得の既存行は NULL のまま残し
/// 「技術情報を再読み取り」で後から埋める。
pub(crate) const TECH_META_COLUMNS: [(&str, &str); 6] = [
    ("bitrate_kbps", "INTEGER"),
    ("sample_rate_hz", "INTEGER"),
    ("bit_depth", "INTEGER"),
    ("channels", "INTEGER"),
    ("file_size_bytes", "INTEGER"),
    ("codec", "TEXT"),
];

fn migrate_tech_meta(conn: &Connection) -> Result<()> {
    for (col, ty) in TECH_META_COLUMNS {
        if !column_exists(conn, "tracks", col)? {
            // 列名・型はコード内リテラルのみなので format! で安全。
            conn.execute_batch(&format!("ALTER TABLE tracks ADD COLUMN {col} {ty};"))?;
        }
    }
    Ok(())
}

/// first-class Tags (Genre とは独立)。namespace + value の正規化モデル。
/// free tag (namespace なし) は空文字 `''` を使い UNIQUE(namespace, value) を成立させる。
fn migrate_tags(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS tags (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             namespace TEXT NOT NULL DEFAULT '',
             value TEXT NOT NULL,
             UNIQUE(namespace, value)
         );
         CREATE TABLE IF NOT EXISTS track_tags (
             track_id INTEGER NOT NULL,
             tag_id INTEGER NOT NULL,
             PRIMARY KEY (track_id, tag_id)
         );
         CREATE INDEX IF NOT EXISTS idx_track_tags_tag ON track_tags(tag_id);
         CREATE INDEX IF NOT EXISTS idx_track_tags_track ON track_tags(track_id);",
    )?;
    Ok(())
}

/// federation slave 側の同期元・選択・取得済み曲を保持する side table を作る。
fn migrate_sync_tables(conn: &Connection) -> Result<()> {
    // token は既存設計に合わせて DB 保存し、将来の hardening で keychain 移行を検討する。
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sync_source (
             id INTEGER PRIMARY KEY,
             server_id TEXT NOT NULL UNIQUE,
             name TEXT,
             base_url TEXT NOT NULL,
             token TEXT NOT NULL,
             last_sync_at TEXT
         );
         CREATE TABLE IF NOT EXISTS sync_selection (
             id INTEGER PRIMARY KEY,
             source_id INTEGER NOT NULL,
             kind TEXT NOT NULL DEFAULT 'playlist',
             remote_pid TEXT NOT NULL,
             name TEXT,
             policy TEXT NOT NULL DEFAULT 'snapshot',
             quality TEXT NOT NULL DEFAULT 'original',
             landing_root TEXT,
             base_membership TEXT,
             base_name TEXT,
             created_at TEXT,
             UNIQUE(source_id, kind, remote_pid)
         );
         CREATE TABLE IF NOT EXISTS sync_track (
             persistent_id TEXT PRIMARY KEY,
             source_id INTEGER NOT NULL,
             pulled_at TEXT NOT NULL,
             base_meta TEXT,
             landing_root TEXT,
             landed_size INTEGER,
             landed_mtime INTEGER
         );",
    )?;
    if !column_exists(conn, "sync_selection", "landing_root")? {
        conn.execute_batch("ALTER TABLE sync_selection ADD COLUMN landing_root TEXT;")?;
    }
    if !column_exists(conn, "sync_track", "landing_root")? {
        conn.execute_batch("ALTER TABLE sync_track ADD COLUMN landing_root TEXT;")?;
    }
    if !column_exists(conn, "sync_track", "landed_size")? {
        conn.execute_batch("ALTER TABLE sync_track ADD COLUMN landed_size INTEGER;")?;
    }
    // OS をまたいでも比較しやすいよう、mtime は Unix epoch 秒で保存する。
    if !column_exists(conn, "sync_track", "landed_mtime")? {
        conn.execute_batch("ALTER TABLE sync_track ADD COLUMN landed_mtime INTEGER;")?;
    }
    if !column_exists(conn, "sync_selection", "base_membership")? {
        conn.execute_batch("ALTER TABLE sync_selection ADD COLUMN base_membership TEXT;")?;
    }
    if !column_exists(conn, "sync_selection", "base_name")? {
        conn.execute_batch("ALTER TABLE sync_selection ADD COLUMN base_name TEXT;")?;
    }
    Ok(())
}

/// 解析結果の主キーを、再インポートで変わり得る track_id から persistent_id へ移す。
/// 現在の tracks に結び付かない旧行は persistent_id を復元できないため破棄する。
fn migrate_track_analysis(conn: &Connection) -> Result<()> {
    if column_exists(conn, "track_analysis", "persistent_id")? {
        return Ok(());
    }

    conn.execute_batch(
        "BEGIN;
         CREATE TABLE track_analysis_new (
             persistent_id TEXT PRIMARY KEY,
             track_id INTEGER,
             version INTEGER NOT NULL,
             analyzed_at TEXT NOT NULL DEFAULT (datetime('now')),
             bpm REAL,
             key_camelot TEXT,
             key_name TEXT,
             energy REAL,
             loudness_lufs REAL,
             replaygain_db REAL,
             vector TEXT,
             peaks TEXT
         );
         INSERT INTO track_analysis_new
             (persistent_id, track_id, version, analyzed_at, bpm, key_camelot, key_name,
              energy, loudness_lufs, replaygain_db, vector, peaks)
         SELECT tracks.persistent_id, old.track_id, old.version, old.analyzed_at,
                old.bpm, old.key_camelot, old.key_name, old.energy, old.loudness_lufs,
                old.replaygain_db, old.vector, old.peaks
         FROM track_analysis AS old
         JOIN tracks ON tracks.track_id = old.track_id;
         DROP TABLE track_analysis;
         ALTER TABLE track_analysis_new RENAME TO track_analysis;
         CREATE INDEX idx_analysis_track_id ON track_analysis(track_id);
         CREATE INDEX idx_analysis_bpm ON track_analysis(bpm);
         CREATE INDEX idx_analysis_key ON track_analysis(key_camelot);
         COMMIT;",
    )?;
    Ok(())
}

/// 現在時刻・行ごとの seed・プロセス内 nonce から iTunes 互換の 16 桁 ID を生成する。
/// nonce により、時計の分解能内で連続生成しても毎回異なる候補を作る。
pub(crate) fn generate_persistent_id(seed: u64) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let nonce = PERSISTENT_ID_NONCE.fetch_add(1, Ordering::Relaxed);
    format!("{:016X}", nanos ^ seed ^ nonce.rotate_left(32))
}

fn persistent_id_exists(conn: &Connection, table: &str, persistent_id: &str) -> Result<bool> {
    // table 名はコード内リテラルのみ (ユーザー入力ではない) なので format! で安全。
    conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE persistent_id = ?1)"),
        [persistent_id],
        |r| r.get(0),
    )
}

/// `generate_unique_persistent_id` の最大試行回数。衝突が続く場合の無限ループを防ぐ。
const MAX_PERSISTENT_ID_ATTEMPTS: usize = 10_000;

/// 対象テーブル内で未使用の persistent_id 候補を返す。
/// UNIQUE index 作成前のマイグレーションでも衝突を回避できるよう、明示的に存在確認する。
/// 試行が `MAX_PERSISTENT_ID_ATTEMPTS` を超えた場合は記述的なエラーを返す。
pub(crate) fn generate_unique_persistent_id(
    conn: &Connection,
    table: &str,
    seed: u64,
) -> Result<String> {
    for _ in 0..MAX_PERSISTENT_ID_ATTEMPTS {
        let persistent_id = generate_persistent_id(seed);
        if !persistent_id_exists(conn, table, &persistent_id)? {
            return Ok(persistent_id);
        }
    }
    // 戻り値型は rusqlite::Result のまま、衝突枯渇を明示するメッセージ付きで返す。
    Err(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error {
            code: rusqlite::ErrorCode::Unknown,
            extended_code: 0,
        },
        Some(format!(
            "failed to generate unique persistent_id for table '{table}' after {MAX_PERSISTENT_ID_ATTEMPTS} attempts"
        )),
    ))
}

/// XML 由来 ID は空文字を欠損扱いにし、同一インポート内で既出なら新規生成する。
pub(crate) fn persistent_id_for_insert(
    conn: &Connection,
    table: &str,
    supplied: Option<&str>,
    seed: u64,
) -> Result<String> {
    if let Some(persistent_id) = supplied.filter(|id| !id.is_empty()) {
        if !persistent_id_exists(conn, table, persistent_id)? {
            return Ok(persistent_id.to_string());
        }
    }
    generate_unique_persistent_id(conn, table, seed)
}

fn is_constraint_violation(err: &rusqlite::Error) -> bool {
    err.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation)
}

pub(crate) fn should_retry_constraint(err: &rusqlite::Error, attempt: usize) -> bool {
    attempt + 1 < MAX_CONSTRAINT_ATTEMPTS && is_constraint_violation(err)
}

/// NULL・空文字・重複 ID (rowid が後の行) を再採番した後、UNIQUE index を作成する。
///
/// 起動時メインスレッドで走るため、インデックス未整備での相関 EXISTS (O(N^2)) は避ける。
/// 完了済み (両 UNIQUE インデックス存在) なら即 return し、未完了時のみ補助インデックスを
/// 張ってから検出・再採番し、最後に補助インデックスを落とす。全体は単一トランザクション。
fn migrate_persistent_ids(conn: &Connection) -> Result<()> {
    // (a) マイグレーション完了済みなら以降をスキップ (2 回目以降の起動を高速化)。
    let both_unique_indexes_exist: bool = conn.query_row(
        "SELECT
            EXISTS(
                SELECT 1 FROM sqlite_master
                WHERE type = 'index' AND name = 'idx_tracks_persistent_id_unique'
            )
            AND EXISTS(
                SELECT 1 FROM sqlite_master
                WHERE type = 'index' AND name = 'idx_playlists_persistent_id_unique'
            )",
        [],
        |r| r.get(0),
    )?;
    if both_unique_indexes_exist {
        return Ok(());
    }

    let mut table_stats: Vec<(&str, i64, usize)> = Vec::with_capacity(2);
    crate::logging::write_line("info", "migrate_persistent_ids: start");

    let tx = conn.unchecked_transaction()?;

    for table in ["tracks", "playlists"] {
        // (b) 検出・存在確認を index seek にするため、再採番前に非 UNIQUE 補助インデックスを張る。
        tx.execute(
            &format!(
                "CREATE INDEX IF NOT EXISTS idx_{table}_persistent_id_migration
                 ON {table}(persistent_id)"
            ),
            [],
        )?;

        let table_rows: i64 =
            tx.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?;

        // (c) NULL/空の検出 + GROUP BY ... HAVING COUNT(*) > 1 による重複検出。
        // 重複グループは rowid 最小の 1 行を残し、2 行目以降 (rowid > keep_rowid) を対象にする。
        // 相関 EXISTS を避け、インデックス未整備でも O(N log N) 相当に抑える。
        let rowids = {
            let mut stmt = tx.prepare(&format!(
                "SELECT rowid FROM {table}
                 WHERE persistent_id IS NULL OR persistent_id = ''
                 UNION
                 SELECT t.rowid
                 FROM {table} AS t
                 INNER JOIN (
                     SELECT persistent_id, MIN(rowid) AS keep_rowid
                     FROM {table}
                     WHERE persistent_id IS NOT NULL AND persistent_id != ''
                     GROUP BY persistent_id
                     HAVING COUNT(*) > 1
                 ) AS d
                   ON t.persistent_id = d.persistent_id
                  AND t.rowid > d.keep_rowid
                 ORDER BY 1"
            ))?;
            let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
            rows.collect::<Result<Vec<_>>>()?
        };

        let renumbered = rowids.len();
        table_stats.push((table, table_rows, renumbered));

        for rowid in rowids {
            let mut attempt = 0;
            loop {
                let persistent_id = generate_unique_persistent_id(&tx, table, rowid as u64)?;
                match tx.execute(
                    &format!("UPDATE {table} SET persistent_id = ?1 WHERE rowid = ?2"),
                    rusqlite::params![persistent_id, rowid],
                ) {
                    Ok(_) => break,
                    Err(err) if should_retry_constraint(&err, attempt) => {
                        attempt += 1;
                        continue;
                    }
                    Err(err) => return Err(err),
                }
            }
        }
    }

    // (e) 再採番後に UNIQUE インデックスを張り、意味論を維持したまま単一トランザクションで確定する。
    tx.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_tracks_persistent_id_unique
             ON tracks(persistent_id);
         CREATE UNIQUE INDEX IF NOT EXISTS idx_playlists_persistent_id_unique
             ON playlists(persistent_id);",
    )?;

    // (d) UNIQUE が同じカラムをカバーするため、補助インデックスは冗長 → 削除する。
    tx.execute_batch(
        "DROP INDEX IF EXISTS idx_tracks_persistent_id_migration;
         DROP INDEX IF EXISTS idx_playlists_persistent_id_migration;",
    )?;
    tx.commit()?;

    let summary = table_stats
        .iter()
        .map(|(table, rows, renumbered)| format!("{table}: rows={rows}, renumbered={renumbered}"))
        .collect::<Vec<_>>()
        .join("; ");
    crate::logging::write_line("info", &format!("migrate_persistent_ids: done ({summary})"));
    Ok(())
}

/// [`migrate_smart_rating_literals`] の実施済みフラグ (`app_state` のキー)。
pub(crate) const SMART_RATING_LITERALS_KEY: &str = "migration.smart_rating_literals_199";

/// #199: 保存済みスマート条件の rating を、以前 (v0.21〜v0.24) と同じ一致結果になる新しい書き方に
/// 書き換える ([`crate::smart::migrate_legacy_rating_literals`])。`app_state` のフラグで **1 回だけ** 行う
/// (アップグレード後にユーザーが新しい意味で書いた `> 3` を、次の起動で書き換えないため)。
/// 書き換えた行だけ、アプリが保存するときと同じ形 (`SmartCriteria` の JSON) で書き戻す。
/// 読めない JSON の行は触らない。
fn migrate_smart_rating_literals(conn: &Connection) -> Result<()> {
    use rusqlite::OptionalExtension;
    let done: Option<String> = conn
        .query_row(
            "SELECT value FROM app_state WHERE key = ?1",
            [SMART_RATING_LITERALS_KEY],
            |r| r.get(0),
        )
        .optional()?;
    if done.is_some() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare(
            "SELECT playlist_id, smart_criteria FROM playlists WHERE smart_criteria IS NOT NULL",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows
    };
    for (playlist_id, json) in rows {
        let Ok(mut criteria) = serde_json::from_str::<crate::models::SmartCriteria>(&json) else {
            continue;
        };
        if crate::smart::migrate_legacy_rating_literals(&mut criteria) {
            tx.execute(
                "UPDATE playlists SET smart_criteria = ?1 WHERE playlist_id = ?2",
                rusqlite::params![
                    serde_json::to_string(&criteria)
                        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?,
                    playlist_id
                ],
            )?;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO app_state (key, value) VALUES (?1, '1')",
        [SMART_RATING_LITERALS_KEY],
    )?;
    tx.commit()?;
    Ok(())
}

/// [`migrate_sync_base_key_override`] の実施済みフラグ (`app_state` のキー)。
pub(crate) const SYNC_BASE_KEY_OVERRIDE_KEY: &str = "migration.sync_base_key_override_195";

/// #195: 同期の三者マージの基準 (`sync_track.base_meta`) から `keyCamelotUser` を外す。
///
/// v0.13.0 (#172) 以降の base_meta は母艦の Track JSON をそのまま保存しているため母艦の Key 上書きを含むが、
/// #195 より前は取り寄せでその値を手元へ書いていなかった。そのまま三者マージに Key 上書きを
/// 加えると「基準 = 母艦の上書き・手元 = なし」が「手元で解除した」と読まれ、母艦の上書きを
/// 消しに行ってしまう。手元に届いたことの無い値は基準にならないので、既存行の基準から外して
/// 「上書きなし」から比べ直す (母艦だけの上書きは手元へ取り込まれ、両側で違う値なら衝突になる)。
/// `app_state` のフラグで **1 回だけ** 行う (以後の base_meta はこの項目を正しく持つ)。
/// JSON として読めない行は触らない。
fn migrate_sync_base_key_override(conn: &Connection) -> Result<()> {
    use rusqlite::OptionalExtension;
    let done: Option<String> = conn
        .query_row(
            "SELECT value FROM app_state WHERE key = ?1",
            [SYNC_BASE_KEY_OVERRIDE_KEY],
            |r| r.get(0),
        )
        .optional()?;
    if done.is_some() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    let rows: Vec<(String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT persistent_id, base_meta FROM sync_track
             WHERE base_meta LIKE '%\"keyCamelotUser\"%'",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows
    };
    for (persistent_id, json) in rows {
        let Ok(mut base) = serde_json::from_str::<serde_json::Value>(&json) else {
            continue;
        };
        let Some(object) = base.as_object_mut() else {
            continue;
        };
        if object.remove("keyCamelotUser").is_none() {
            continue;
        }
        tx.execute(
            "UPDATE sync_track SET base_meta = ?1 WHERE persistent_id = ?2",
            rusqlite::params![
                serde_json::to_string(&base)
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?,
                persistent_id
            ],
        )?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO app_state (key, value) VALUES (?1, '1')",
        [SYNC_BASE_KEY_OVERRIDE_KEY],
    )?;
    tx.commit()?;
    Ok(())
}

/// 検索高速化用の正規化済みカラム `search_text` を追加し、未計算行を一括バックフィルする。
/// `search_text` は name/artist/album/album_artist/genre/comments を Standard で fold して
/// 連結したもの (`tracks::SEARCH_TEXT_EXPR` が単一の真実の源)。検索の高速パスはこの 1 列のみを
/// `LIKE` で見るため、クエリ時の per-row fold() 呼び出しを排除できる。
fn migrate_search_text(conn: &Connection) -> Result<()> {
    let fresh = !column_exists(conn, "tracks", "search_text")?;
    if fresh {
        conn.execute_batch("ALTER TABLE tracks ADD COLUMN search_text TEXT;")?;
    }
    // 既存 DB のバックフィル: search_text が NULL の行を計算して埋める。
    // 新規 ALTER 直後は全行 NULL なので全件、再起動時は NULL 行のみ (冪等)。
    // トランザクション一括で、失敗時は自動ロールバック (execute_batch 内の BEGIN/COMMIT)。
    let pending: i64 = conn.query_row(
        "SELECT COUNT(*) FROM tracks WHERE search_text IS NULL",
        [],
        |r| r.get(0),
    )?;
    if pending > 0 {
        conn.execute_batch(&format!(
            "BEGIN;
             UPDATE tracks SET search_text = {expr} WHERE search_text IS NULL;
             COMMIT;",
            expr = crate::db::tracks::SEARCH_TEXT_EXPR,
        ))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::analysis::ANALYSIS_VERSION;
    use crate::itunes_xml::parser::{PlistValue, RawPlaylist, RawTrack};
    use crate::models::TrackAnalysis;
    use std::collections::{HashMap, HashSet};

    fn legacy_connection() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        register_functions(&conn).unwrap();
        schema::create_tables(&conn).unwrap();
        conn
    }

    fn legacy_analysis_connection() -> Connection {
        let conn = legacy_connection();
        conn.execute_batch(
            "DROP TABLE track_analysis;
             CREATE TABLE track_analysis (
                 track_id INTEGER PRIMARY KEY,
                 version INTEGER NOT NULL,
                 analyzed_at TEXT NOT NULL DEFAULT (datetime('now')),
                 bpm REAL,
                 key_camelot TEXT,
                 key_name TEXT,
                 energy REAL,
                 loudness_lufs REAL,
                 replaygain_db REAL,
                 vector TEXT,
                 peaks TEXT
             );
             CREATE INDEX idx_analysis_bpm ON track_analysis(bpm);
             CREATE INDEX idx_analysis_key ON track_analysis(key_camelot);",
        )
        .unwrap();
        conn
    }

    fn raw_track(track_id: i64, persistent_id: &str) -> RawTrack {
        let mut raw = RawTrack::default();
        raw.fields
            .insert("Track ID".to_string(), PlistValue::Int(track_id));
        raw.fields.insert(
            "Persistent ID".to_string(),
            PlistValue::Str(persistent_id.to_string()),
        );
        raw
    }

    fn named_track(
        track_id: i64,
        persistent_id: &str,
        name: &str,
        date_modified: &str,
    ) -> RawTrack {
        let mut raw = raw_track(track_id, persistent_id);
        raw.fields
            .insert("Name".to_string(), PlistValue::Str(name.to_string()));
        raw.fields.insert(
            "Date Modified".to_string(),
            PlistValue::Date(date_modified.to_string()),
        );
        raw
    }

    fn raw_playlist(
        playlist_id: i64,
        persistent_id: &str,
        name: &str,
        track_ids: Vec<i64>,
    ) -> RawPlaylist {
        let mut raw = RawPlaylist::default();
        raw.fields
            .insert("Playlist ID".to_string(), PlistValue::Int(playlist_id));
        raw.fields.insert(
            "Playlist Persistent ID".to_string(),
            PlistValue::Str(persistent_id.to_string()),
        );
        raw.fields
            .insert("Name".to_string(), PlistValue::Str(name.to_string()));
        raw.track_ids = track_ids;
        raw
    }

    fn merge_tracks(db: &Database, tracks: &[RawTrack]) -> HashMap<i64, i64> {
        let mut track_id_map = HashMap::new();
        let mut imported_persistent_ids = HashSet::new();
        let mut imported_track_ids = HashSet::new();
        for raw in tracks {
            let db_track_id = db
                .insert_track(
                    raw,
                    "",
                    true,
                    &mut imported_persistent_ids,
                    &mut imported_track_ids,
                )
                .unwrap();
            track_id_map.insert(raw.get_int("Track ID").unwrap_or(0), db_track_id);
        }
        track_id_map
    }

    fn analysis(track_id: i64, bpm: f64) -> TrackAnalysis {
        TrackAnalysis {
            track_id,
            version: ANALYSIS_VERSION,
            analyzed_at: "2026-07-22T00:00:00Z".to_string(),
            bpm: Some(bpm),
            key_camelot: Some("8A".to_string()),
            key_name: Some("A minor".to_string()),
            key_camelot_user: None,
            key_camelot_file: None,
            energy: Some(0.75),
            loudness_lufs: Some(-9.5),
            replaygain_db: Some(-4.5),
            vector: vec![0.1, 0.2],
            peaks: vec![0.25, 0.5],
        }
    }

    fn assert_non_empty_unique_ids(conn: &Connection, table: &str, expected: usize) {
        let mut stmt = conn
            .prepare(&format!("SELECT persistent_id FROM {table} ORDER BY rowid"))
            .unwrap();
        let ids: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(ids.len(), expected);
        assert!(ids.iter().all(|id| !id.is_empty()));
        assert!(ids.iter().all(|id| {
            id.len() == 16
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte))
        }));
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), expected);
    }

    #[test]
    fn migration_backfills_persistent_ids_and_is_idempotent() {
        let conn = legacy_connection();
        conn.execute_batch(
            "INSERT INTO tracks (track_id, persistent_id) VALUES
                (1, NULL), (2, ''), (3, 'ABCDEF0123456789'), (4, 'ABCDEF0123456789');
             INSERT INTO playlists
                (playlist_id, persistent_id, parent_persistent_id, name) VALUES
                (10, NULL, NULL, 'missing'),
                (11, '', NULL, 'empty'),
                (12, '1234567890ABCDEF', NULL, 'retained'),
                (13, '1234567890ABCDEF', NULL, 'duplicate'),
                (14, 'FEDCBA0987654321', '1234567890ABCDEF', 'child');",
        )
        .unwrap();

        migrate(&conn).unwrap();
        assert_non_empty_unique_ids(&conn, "tracks", 4);
        assert_non_empty_unique_ids(&conn, "playlists", 5);

        let retained_track: String = conn
            .query_row(
                "SELECT persistent_id FROM tracks WHERE track_id = 3",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(retained_track, "ABCDEF0123456789");
        let retained_playlist: String = conn
            .query_row(
                "SELECT persistent_id FROM playlists WHERE playlist_id = 12",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(retained_playlist, "1234567890ABCDEF");
        let child_parent: String = conn
            .query_row(
                "SELECT parent_persistent_id FROM playlists WHERE playlist_id = 14",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(child_parent, "1234567890ABCDEF");

        assert!(conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id) VALUES (5, 'ABCDEF0123456789')",
                [],
            )
            .is_err());
        assert!(conn
            .execute(
                "INSERT INTO playlists (playlist_id, persistent_id, name)
                 VALUES (15, '1234567890ABCDEF', 'duplicate rejected')",
                [],
            )
            .is_err());

        let before: Vec<(String, String)> = ["tracks", "playlists"]
            .into_iter()
            .flat_map(|table| {
                let mut stmt = conn
                    .prepare(&format!(
                        "SELECT CAST(rowid AS TEXT), persistent_id FROM {table} ORDER BY rowid"
                    ))
                    .unwrap();
                stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                    .unwrap()
                    .collect::<Result<Vec<_>>>()
                    .unwrap()
            })
            .collect();
        migrate(&conn).unwrap();
        let after: Vec<(String, String)> = ["tracks", "playlists"]
            .into_iter()
            .flat_map(|table| {
                let mut stmt = conn
                    .prepare(&format!(
                        "SELECT CAST(rowid AS TEXT), persistent_id FROM {table} ORDER BY rowid"
                    ))
                    .unwrap();
                stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                    .unwrap()
                    .collect::<Result<Vec<_>>>()
                    .unwrap()
            })
            .collect();
        assert_eq!(before, after);
    }

    /// NULL / 空文字の persistent_id が再採番され、16 桁 hex の非空 ID になること。
    #[test]
    fn migrate_persistent_ids_renumbers_null_and_empty() {
        let conn = legacy_connection();
        conn.execute_batch(
            "INSERT INTO tracks (track_id, persistent_id) VALUES
                (1, NULL), (2, ''), (3, 'ABCDEF0123456789');
             INSERT INTO playlists (playlist_id, persistent_id, name) VALUES
                (10, NULL, 'missing'),
                (11, '', 'empty'),
                (12, 'FEDCBA9876543210', 'retained');",
        )
        .unwrap();

        migrate_persistent_ids(&conn).unwrap();

        let track_ids: Vec<Option<String>> = {
            let mut stmt = conn
                .prepare("SELECT persistent_id FROM tracks ORDER BY track_id")
                .unwrap();
            stmt.query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_>>()
                .unwrap()
        };
        assert_eq!(track_ids.len(), 3);
        assert_eq!(track_ids[2].as_deref(), Some("ABCDEF0123456789"));
        for id in &track_ids[..2] {
            let id = id.as_ref().expect("null/empty must be renumbered");
            assert_eq!(id.len(), 16);
            assert!(id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)));
            assert_ne!(id, "ABCDEF0123456789");
        }
        assert_ne!(track_ids[0], track_ids[1]);

        let playlist_ids: Vec<Option<String>> = {
            let mut stmt = conn
                .prepare("SELECT persistent_id FROM playlists ORDER BY playlist_id")
                .unwrap();
            stmt.query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_>>()
                .unwrap()
        };
        assert_eq!(playlist_ids.len(), 3);
        assert_eq!(playlist_ids[2].as_deref(), Some("FEDCBA9876543210"));
        for id in &playlist_ids[..2] {
            let id = id.as_ref().expect("null/empty must be renumbered");
            assert_eq!(id.len(), 16);
            assert_ne!(id.as_str(), "FEDCBA9876543210");
        }
        assert_non_empty_unique_ids(&conn, "tracks", 3);
        assert_non_empty_unique_ids(&conn, "playlists", 3);
    }

    /// 重複 persistent_id は rowid 最小行を温存し、2 行目以降だけ再採番する。
    #[test]
    fn migrate_persistent_ids_keeps_min_rowid_on_duplicates() {
        let conn = legacy_connection();
        conn.execute_batch(
            "INSERT INTO tracks (track_id, persistent_id) VALUES
                (1, 'AAAABBBBCCCC0001'),
                (2, 'AAAABBBBCCCC0001'),
                (3, 'AAAABBBBCCCC0001'),
                (4, 'DDDDEEEEFFFF0002');
             INSERT INTO playlists (playlist_id, persistent_id, name) VALUES
                (10, '1111222233330001', 'first'),
                (11, '1111222233330001', 'second'),
                (12, '4444555566660002', 'unique');",
        )
        .unwrap();

        // 挿入順 = rowid 順を前提に、最小 rowid の track_id / playlist_id を確認する。
        let keep_track_rowid: i64 = conn
            .query_row("SELECT rowid FROM tracks WHERE track_id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let later_track_rowids: Vec<i64> = {
            let mut stmt = conn
                .prepare("SELECT rowid FROM tracks WHERE track_id IN (2, 3) ORDER BY track_id")
                .unwrap();
            stmt.query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_>>()
                .unwrap()
        };
        assert!(later_track_rowids.iter().all(|r| *r > keep_track_rowid));

        migrate_persistent_ids(&conn).unwrap();

        let kept: String = conn
            .query_row(
                "SELECT persistent_id FROM tracks WHERE track_id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, "AAAABBBBCCCC0001");

        let renumbered: Vec<String> = {
            let mut stmt = conn
                .prepare(
                    "SELECT persistent_id FROM tracks WHERE track_id IN (2, 3) ORDER BY track_id",
                )
                .unwrap();
            stmt.query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_>>()
                .unwrap()
        };
        assert_eq!(renumbered.len(), 2);
        for id in &renumbered {
            assert_ne!(id, "AAAABBBBCCCC0001");
            assert_eq!(id.len(), 16);
        }
        assert_ne!(renumbered[0], renumbered[1]);

        let unique: String = conn
            .query_row(
                "SELECT persistent_id FROM tracks WHERE track_id = 4",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unique, "DDDDEEEEFFFF0002");

        let pl_kept: String = conn
            .query_row(
                "SELECT persistent_id FROM playlists WHERE playlist_id = 10",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pl_kept, "1111222233330001");
        let pl_renumbered: String = conn
            .query_row(
                "SELECT persistent_id FROM playlists WHERE playlist_id = 11",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_ne!(pl_renumbered, "1111222233330001");

        assert_non_empty_unique_ids(&conn, "tracks", 4);
        assert_non_empty_unique_ids(&conn, "playlists", 3);
    }

    /// 完了後の再呼び出しは冪等 (早期 return) で、既存値・UNIQUE インデックスを変えない。
    #[test]
    fn migrate_persistent_ids_is_idempotent_with_early_return() {
        let conn = legacy_connection();
        conn.execute_batch(
            "INSERT INTO tracks (track_id, persistent_id) VALUES
                (1, NULL), (2, 'AAAABBBBCCCCDDDD'), (3, 'AAAABBBBCCCCDDDD');
             INSERT INTO playlists (playlist_id, persistent_id, name) VALUES
                (10, '', 'empty'),
                (11, '1111222233334444', 'a'),
                (12, '1111222233334444', 'b');",
        )
        .unwrap();

        migrate_persistent_ids(&conn).unwrap();

        let before: Vec<(i64, String, String)> = {
            let mut out = Vec::new();
            for table in ["tracks", "playlists"] {
                let mut stmt = conn
                    .prepare(&format!(
                        "SELECT rowid, persistent_id FROM {table} ORDER BY rowid"
                    ))
                    .unwrap();
                for row in stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                    })
                    .unwrap()
                {
                    let (rowid, pid) = row.unwrap();
                    out.push((rowid, table.to_string(), pid));
                }
            }
            out
        };
        assert!(before.iter().all(|(_, _, pid)| !pid.is_empty()));

        // 早期 return パス: 両 UNIQUE インデックスが既にあるので再実行しても値が変わらない。
        migrate_persistent_ids(&conn).unwrap();
        let after: Vec<(i64, String, String)> = {
            let mut out = Vec::new();
            for table in ["tracks", "playlists"] {
                let mut stmt = conn
                    .prepare(&format!(
                        "SELECT rowid, persistent_id FROM {table} ORDER BY rowid"
                    ))
                    .unwrap();
                for row in stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                    })
                    .unwrap()
                {
                    let (rowid, pid) = row.unwrap();
                    out.push((rowid, table.to_string(), pid));
                }
            }
            out
        };
        assert_eq!(before, after);

        let unique_indexes: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'index'
                   AND name IN (
                       'idx_tracks_persistent_id_unique',
                       'idx_playlists_persistent_id_unique'
                   )",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unique_indexes, 2);
    }

    /// 補助インデックス (idx_*_persistent_id_migration) はマイグレーション後に残らない。
    #[test]
    fn migrate_persistent_ids_drops_helper_indexes() {
        let conn = legacy_connection();
        conn.execute_batch(
            "INSERT INTO tracks (track_id, persistent_id) VALUES
                (1, NULL), (2, 'AAAABBBBCCCC0001'), (3, 'AAAABBBBCCCC0001');
             INSERT INTO playlists (playlist_id, persistent_id, name) VALUES
                (10, '', 'x');",
        )
        .unwrap();

        migrate_persistent_ids(&conn).unwrap();

        let helper_left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'index'
                   AND name IN (
                       'idx_tracks_persistent_id_migration',
                       'idx_playlists_persistent_id_migration'
                   )",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            helper_left, 0,
            "helper migration indexes must be dropped after UNIQUE indexes are created"
        );

        // UNIQUE は残っていること。
        let unique_left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'index'
                   AND name IN (
                       'idx_tracks_persistent_id_unique',
                       'idx_playlists_persistent_id_unique'
                   )",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unique_left, 2);
    }

    #[test]
    fn constraint_retry_is_bounded() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id) VALUES (1, 'RETRYBOUND000001')",
                [],
            )
            .unwrap();
        let err = db
            .conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id) VALUES (1, 'RETRYBOUND000002')",
                [],
            )
            .unwrap_err();

        assert!(should_retry_constraint(&err, 0));
        assert!(!should_retry_constraint(&err, MAX_CONSTRAINT_ATTEMPTS - 1));
    }

    #[test]
    fn track_analysis_migration_keeps_linked_rows_and_drops_orphans() {
        let conn = legacy_analysis_connection();
        conn.execute_batch(
            "INSERT INTO tracks (track_id, persistent_id) VALUES
                 (5, 'AAAAAAAAAAAAAAAA');
             INSERT INTO track_analysis
                 (track_id, version, analyzed_at, bpm, key_camelot, key_name, energy,
                  loudness_lufs, replaygain_db, vector, peaks)
             VALUES
                 (5, 2, '2026-01-02T03:04:05Z', 128.5, '8A', 'A minor', 0.75,
                  -9.5, -4.5, '[0.1,0.2]', '[0.25,0.5]'),
                 (99, 2, '2026-01-01T00:00:00Z', 90.0, '1A', 'A-flat minor', 0.2,
                  -12.0, -1.0, '[0.9]', '[0.8]');",
        )
        .unwrap();

        migrate(&conn).unwrap();

        let migrated: (String, i64, i64, String, f64, String, String) = conn
            .query_row(
                "SELECT persistent_id, track_id, version, analyzed_at, bpm, vector, peaks
                 FROM track_analysis",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            migrated,
            (
                "AAAAAAAAAAAAAAAA".to_string(),
                5,
                2,
                "2026-01-02T03:04:05Z".to_string(),
                128.5,
                "[0.1,0.2]".to_string(),
                "[0.25,0.5]".to_string(),
            )
        );
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM track_analysis", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn track_analysis_migration_is_idempotent() {
        let conn = legacy_analysis_connection();
        conn.execute_batch(
            "INSERT INTO tracks (track_id, persistent_id) VALUES (5, 'AAAAAAAAAAAAAAAA');
             INSERT INTO track_analysis (track_id, version, analyzed_at, bpm)
             VALUES (5, 2, '2026-01-02T03:04:05Z', 128.5);",
        )
        .unwrap();

        migrate(&conn).unwrap();
        migrate(&conn).unwrap();

        assert!(column_exists(&conn, "track_analysis", "persistent_id").unwrap());
        let row: (String, i64, f64) = conn
            .query_row(
                "SELECT persistent_id, track_id, bpm FROM track_analysis",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, ("AAAAAAAAAAAAAAAA".to_string(), 5, 128.5));
    }

    /// 旧スキーマから migrate した後も、解析キャッシュの世代を進めるトリガが張られていて、
    /// track_analysis への書き込みで世代が進む (migrate_track_analysis がテーブルを作り直しても消えない)。
    #[test]
    fn generation_triggers_exist_after_legacy_migration() {
        let conn = legacy_analysis_connection();
        conn.execute_batch(
            "INSERT INTO tracks (track_id, persistent_id) VALUES (5, 'AAAAAAAAAAAAAAAA');
             INSERT INTO track_analysis (track_id, version, analyzed_at, bpm)
             VALUES (5, 2, '2026-01-02T03:04:05Z', 128.5);",
        )
        .unwrap();

        migrate(&conn).unwrap();

        let triggers: HashSet<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'cg\\_%' ESCAPE '\\'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        for name in [
            "cg_analysis_insert",
            "cg_analysis_update_v2",
            "cg_analysis_delete",
            "cg_tracks_insert",
            "cg_tracks_delete",
            "cg_tracks_update_analysis_v3",
        ] {
            assert!(
                triggers.contains(name),
                "trigger {name} missing: {triggers:?}"
            );
        }

        let gen = |conn: &Connection| generation::current(conn, "analysis").unwrap().value;
        let g0 = gen(&conn);
        conn.execute(
            "UPDATE track_analysis SET bpm = 130.0 WHERE persistent_id = 'AAAAAAAAAAAAAAAA'",
            [],
        )
        .unwrap();
        let g1 = gen(&conn);
        assert!(g1 > g0, "analysis update");
        conn.execute(
            "INSERT INTO tracks (track_id, persistent_id) VALUES (6, 'BBBBBBBBBBBBBBBB')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO track_analysis (persistent_id, track_id, version) VALUES ('BBBBBBBBBBBBBBBB', 6, 2)",
            [],
        )
        .unwrap();
        let g2 = gen(&conn);
        assert!(g2 > g1, "tracks / analysis insert");
        conn.execute("DELETE FROM track_analysis WHERE track_id = 6", [])
            .unwrap();
        assert!(gen(&conn) > g2, "analysis delete");
    }

    #[test]
    fn merge_preserves_app_owned_track_fields() {
        let db = Database::open_memory().unwrap();
        let mut initial = named_track(1, "AAAAAAAAAAAAAAAA", "Initial", "2026-01-01T00:00:00Z");
        initial
            .fields
            .insert("Rating".to_string(), PlistValue::Int(20));
        initial
            .fields
            .insert("Play Count".to_string(), PlistValue::Int(3));
        db.begin_import().unwrap();
        merge_tracks(&db, &[initial]);
        db.finish_import().unwrap();
        db.conn
            .execute(
                "UPDATE tracks SET rating = 80, play_count = 99, skip_count = 7,
                 last_played = '2026-03-01T00:00:00Z', disabled = 1
                 WHERE persistent_id = 'AAAAAAAAAAAAAAAA'",
                [],
            )
            .unwrap();

        let mut incoming = named_track(1, "AAAAAAAAAAAAAAAA", "XML rename", "2026-04-01T00:00:00Z");
        incoming
            .fields
            .insert("Rating".to_string(), PlistValue::Int(10));
        incoming
            .fields
            .insert("Play Count".to_string(), PlistValue::Int(1));
        incoming
            .fields
            .insert("Skip Count".to_string(), PlistValue::Int(0));
        db.begin_import().unwrap();
        merge_tracks(&db, &[incoming]);
        db.finish_import().unwrap();

        let protected: (i64, i64, i64, String, i64) = db
            .conn
            .query_row(
                "SELECT rating, play_count, skip_count, last_played, disabled
                 FROM tracks WHERE persistent_id = 'AAAAAAAAAAAAAAAA'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            protected,
            (80, 99, 7, "2026-03-01T00:00:00Z".to_string(), 1)
        );
    }

    #[test]
    fn merge_uses_date_modified_for_xml_metadata() {
        let db = Database::open_memory().unwrap();
        db.begin_import().unwrap();
        merge_tracks(
            &db,
            &[named_track(
                1,
                "AAAAAAAAAAAAAAAA",
                "Original",
                "2026-01-01T00:00:00Z",
            )],
        );
        db.finish_import().unwrap();

        db.begin_import().unwrap();
        merge_tracks(
            &db,
            &[named_track(
                99,
                "AAAAAAAAAAAAAAAA",
                "New XML name",
                "2026-02-01T00:00:00Z",
            )],
        );
        db.finish_import().unwrap();
        let renamed: (i64, String) = db
            .conn
            .query_row(
                "SELECT track_id, name FROM tracks WHERE persistent_id = 'AAAAAAAAAAAAAAAA'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(renamed, (1, "New XML name".to_string()));

        db.conn
            .execute(
                "UPDATE tracks SET name = 'Local edit', date_modified = '2026-03-01T00:00:00Z'
                 WHERE persistent_id = 'AAAAAAAAAAAAAAAA'",
                [],
            )
            .unwrap();
        db.begin_import().unwrap();
        merge_tracks(
            &db,
            &[named_track(
                1,
                "AAAAAAAAAAAAAAAA",
                "Older XML name",
                "2026-02-15T00:00:00Z",
            )],
        );
        db.finish_import().unwrap();
        let name: String = db
            .conn
            .query_row(
                "SELECT name FROM tracks WHERE persistent_id = 'AAAAAAAAAAAAAAAA'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(name, "Local edit");
    }

    #[test]
    fn rating_edit_does_not_block_newer_xml_metadata() {
        let db = Database::open_memory().unwrap();
        let mut initial = named_track(1, "RATINGCLOCK00001", "Original", "2026-01-01T00:00:00Z");
        initial
            .fields
            .insert("Rating".to_string(), PlistValue::Int(20));
        db.begin_import().unwrap();
        merge_tracks(&db, &[initial]);
        db.finish_import().unwrap();

        db.set_rating(1, 80).unwrap();
        let modified_after_rating: String = db
            .conn
            .query_row(
                "SELECT date_modified FROM tracks WHERE track_id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(modified_after_rating, "2026-01-01T00:00:00Z");

        db.begin_import().unwrap();
        merge_tracks(
            &db,
            &[named_track(
                99,
                "RATINGCLOCK00001",
                "New XML name",
                "2026-02-01T00:00:00Z",
            )],
        );
        db.finish_import().unwrap();

        let merged: (String, i64) = db
            .conn
            .query_row(
                "SELECT name, rating FROM tracks WHERE persistent_id = 'RATINGCLOCK00001'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(merged, ("New XML name".to_string(), 80));
    }

    #[test]
    fn merge_leaves_tracks_absent_from_xml_untouched() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks
                 (track_id, persistent_id, name, rating, location_path, file_exists)
                 VALUES (7, 'ABSENT0000000000', 'Local only', 100, '/music/local.mp3', 1)",
                [],
            )
            .unwrap();
        db.begin_import().unwrap();
        merge_tracks(&db, &[raw_track(1, "PRESENT000000000")]);
        db.finish_import().unwrap();

        let untouched: (String, i64, String, i64) = db
            .conn
            .query_row(
                "SELECT name, rating, location_path, file_exists
                 FROM tracks WHERE persistent_id = 'ABSENT0000000000'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            untouched,
            (
                "Local only".to_string(),
                100,
                "/music/local.mp3".to_string(),
                1
            )
        );
    }

    #[test]
    fn colliding_xml_track_is_remapped_and_playlist_uses_remapped_id() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, file_exists)
                 VALUES (5, 'LOCAL00000000000', 'App track', 1)",
                [],
            )
            .unwrap();
        db.begin_import().unwrap();
        let track_id_map = merge_tracks(&db, &[raw_track(5, "XML0000000000000")]);
        let mut playlist_ids = HashSet::new();
        let mut claimed_playlist_ids = HashSet::new();
        db.insert_playlist(
            &raw_playlist(10, "PLAYLIST00000001", "XML playlist", vec![5]),
            0,
            &track_id_map,
            &mut playlist_ids,
            &mut claimed_playlist_ids,
        )
        .unwrap();
        db.finish_import().unwrap();

        let xml_track_id: i64 = db
            .conn
            .query_row(
                "SELECT track_id FROM tracks WHERE persistent_id = 'XML0000000000000'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(xml_track_id, 6);
        assert_eq!(db.get_playlist_track_ids(10).unwrap(), vec![6]);
        let local_count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM tracks WHERE track_id = 5",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(local_count, 1);
    }

    /// #195: 既存の同期の基準 (base_meta) から keyCamelotUser を 1 回だけ外す。ほかの項目・
    /// 読めない行は触らず、実施後に保存された基準 (正しく Key 上書きを持つ) は次の起動でも残す。
    #[test]
    fn sync_base_key_override_migration_runs_once() {
        let conn = legacy_connection();
        migrate_sync_tables(&conn).unwrap();
        let with_key = r#"{"name":"Song","rating":60,"keyCamelotUser":"8A"}"#;
        let null_key = r#"{"name":"Null","keyCamelotUser":null}"#;
        let without = r#"{"name":"Old","rating":20}"#;
        let broken = r#"{"keyCamelotUser":"8A""#;
        conn.execute(
            "INSERT INTO sync_track (persistent_id, source_id, pulled_at, base_meta) VALUES
                 ('P1', 1, 't', ?1), ('P2', 1, 't', ?2), ('P3', 1, 't', ?3),
                 ('P4', 1, 't', ?4), ('P5', 1, 't', NULL)",
            rusqlite::params![with_key, null_key, without, broken],
        )
        .unwrap();
        let read = |pid: &str| -> Option<String> {
            conn.query_row(
                "SELECT base_meta FROM sync_track WHERE persistent_id = ?1",
                [pid],
                |r| r.get(0),
            )
            .unwrap()
        };
        migrate(&conn).unwrap();

        let p1: serde_json::Value = serde_json::from_str(&read("P1").unwrap()).unwrap();
        assert_eq!(p1, serde_json::json!({ "name": "Song", "rating": 60 }));
        let p2: serde_json::Value = serde_json::from_str(&read("P2").unwrap()).unwrap();
        assert_eq!(p2, serde_json::json!({ "name": "Null" }));
        assert_eq!(read("P3").as_deref(), Some(without));
        assert_eq!(read("P4").as_deref(), Some(broken));
        assert_eq!(read("P5"), None);

        // 2 回目: 実施後に保存された基準は Key 上書きを持ったまま。
        conn.execute(
            "UPDATE sync_track SET base_meta = ?1 WHERE persistent_id = 'P1'",
            [with_key],
        )
        .unwrap();
        migrate(&conn).unwrap();
        assert_eq!(read("P1").as_deref(), Some(with_key));
    }

    /// #199: 保存済みスマート条件の rating を 1 回だけ書き換える。ほかの行・読めない行は触らず、
    /// 実施後にユーザーが新しい意味で書いた条件は次の起動でも書き換えない。
    #[test]
    fn smart_rating_literals_migration_runs_once() {
        let conn = legacy_connection();
        let legacy = r#"{"matchAll":true,"rules":[{"field":"rating","op":"gt","value":"3"},{"field":"rating","op":"lte","value":"4"},{"field":"rating","op":"gte","value":"3"}],"groups":[{"matchAll":false,"rules":[{"field":"rating","op":"is","value":"3.5"},{"field":"genre","op":"is","value":"House"}],"groups":[]}],"limit":null,"sortBy":null,"sortDesc":false}"#;
        let untouched = r#"{"matchAll":true,"rules":[{"field":"genre","op":"is","value":"3"}],"limit":null,"sortBy":null,"sortDesc":false}"#;
        let broken = r#"{"matchAll":tru"#;
        conn.execute(
            "INSERT INTO playlists (playlist_id, persistent_id, name, is_smart, smart_criteria) VALUES
                 (1, 'P1', 'legacy', 1, ?1), (2, 'P2', 'genre', 1, ?2), (3, 'P3', 'broken', 1, ?3),
                 (4, 'P4', 'plain', 0, NULL)",
            rusqlite::params![legacy, untouched, broken],
        )
        .unwrap();
        let read = |id: i64| -> Option<String> {
            conn.query_row(
                "SELECT smart_criteria FROM playlists WHERE playlist_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        migrate(&conn).unwrap();

        let c: crate::models::SmartCriteria = serde_json::from_str(&read(1).unwrap()).unwrap();
        let values: Vec<(&str, &str)> = c
            .rules
            .iter()
            .map(|r| (r.field.as_str(), r.value.as_str()))
            .collect();
        assert_eq!(
            values,
            vec![("rating", "3.0"), ("rating", "4.0"), ("rating", "3")]
        );
        let inner: Vec<String> = c.groups[0]
            .rules
            .iter()
            .chain(c.groups[0].groups.iter().flat_map(|g| g.rules.iter()))
            .map(|r| format!("{:?} {}", r.op, r.value))
            .collect();
        assert_eq!(inner, vec!["Is House", "Gte 3.5", "Lt 4"]);
        assert_eq!(read(2).as_deref(), Some(untouched));
        assert_eq!(read(3).as_deref(), Some(broken));
        assert_eq!(read(4), None);
        let flag: String = conn
            .query_row(
                "SELECT value FROM app_state WHERE key = ?1",
                [SMART_RATING_LITERALS_KEY],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(flag, "1");

        // 2 回目: 何も変えない (アップグレード後に書いた `> 3` は新しい意味のまま)。
        let after_first = read(1);
        let user_new = r#"{"matchAll":true,"rules":[{"field":"rating","op":"gt","value":"3"}],"limit":null,"sortBy":null,"sortDesc":false}"#;
        conn.execute(
            "UPDATE playlists SET smart_criteria = ?1 WHERE playlist_id = 2",
            [user_new],
        )
        .unwrap();
        migrate(&conn).unwrap();
        assert_eq!(read(1), after_first);
        assert_eq!(read(2).as_deref(), Some(user_new));
    }

    #[test]
    fn matched_playlist_replaces_membership_and_local_playlist_is_untouched() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, persistent_id, name, file_exists) VALUES
                     (1, 'TRACK000000000001', 'One', 1),
                     (2, 'TRACK000000000002', 'Two', 1);
                 INSERT INTO playlists
                     (playlist_id, persistent_id, name, is_smart, is_user_created, smart_criteria)
                 VALUES
                     (10, 'PLAYLIST00000001', 'Old XML name', 1, 0, '{\"match\":\"all\"}'),
                     (20, 'LOCALPLAYLIST001', 'Local playlist', 0, 1, NULL);
                 INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES
                     (10, 1, 0), (20, 1, 0);",
            )
            .unwrap();

        db.begin_import().unwrap();
        let track_id_map = merge_tracks(
            &db,
            &[
                raw_track(1, "TRACK000000000001"),
                raw_track(2, "TRACK000000000002"),
            ],
        );
        let mut playlist_ids = HashSet::new();
        let mut claimed_playlist_ids = HashSet::new();
        db.insert_playlist(
            &raw_playlist(999, "PLAYLIST00000001", "Updated XML name", vec![2]),
            4,
            &track_id_map,
            &mut playlist_ids,
            &mut claimed_playlist_ids,
        )
        .unwrap();
        db.finish_import().unwrap();

        assert_eq!(db.get_playlist_track_ids(10).unwrap(), vec![2]);
        assert_eq!(db.get_playlist_track_ids(20).unwrap(), vec![1]);
        let matched: (String, i64, String) = db
            .conn
            .query_row(
                "SELECT name, is_smart, smart_criteria FROM playlists WHERE playlist_id = 10",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            matched,
            (
                "Updated XML name".to_string(),
                1,
                "{\"match\":\"all\"}".to_string()
            )
        );
    }

    #[test]
    fn finish_import_relinks_orphan_analysis_to_remapped_track() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, file_exists)
                 VALUES (5, 'LOCAL00000000000', 'App track', 1)",
                [],
            )
            .unwrap();
        db.upsert_analysis("XML0000000000000", &analysis(99, 128.5))
            .unwrap();

        db.begin_import().unwrap();
        let track_id_map = merge_tracks(&db, &[raw_track(5, "XML0000000000000")]);
        db.finish_import().unwrap();

        assert_eq!(track_id_map.get(&5), Some(&6));
        let analysis_track_id: i64 = db
            .conn
            .query_row(
                "SELECT track_id FROM track_analysis WHERE persistent_id = 'XML0000000000000'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(analysis_track_id, 6);
        assert_eq!(db.get_analysis(6).unwrap().unwrap().bpm, Some(128.5));
    }

    #[test]
    fn empty_database_imports_xml_owned_and_app_owned_fields() {
        let db = Database::open_memory().unwrap();
        let mut raw = named_track(4, "INITIAL000000000", "Initial", "2026-01-01T00:00:00Z");
        raw.fields.insert("Rating".to_string(), PlistValue::Int(60));
        raw.fields
            .insert("Play Count".to_string(), PlistValue::Int(12));
        raw.fields
            .insert("Skip Count".to_string(), PlistValue::Int(2));
        raw.fields
            .insert("Disabled".to_string(), PlistValue::Bool(true));
        raw.fields.insert(
            "Play Date UTC".to_string(),
            PlistValue::Date("2026-01-02T00:00:00Z".to_string()),
        );

        db.begin_import().unwrap();
        merge_tracks(&db, &[raw]);
        db.finish_import().unwrap();

        let imported: (i64, i64, i64, i64, String) = db
            .conn
            .query_row(
                "SELECT rating, play_count, skip_count, disabled, last_played
                 FROM tracks WHERE track_id = 4",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(imported, (60, 12, 2, 1, "2026-01-02T00:00:00Z".to_string()));
    }

    #[test]
    fn merge_keeps_organized_local_location() {
        let db = Database::open_memory().unwrap();
        let temp_dir = tempfile::tempdir().unwrap();
        let local_path = temp_dir.path().join("organized-song.mp3");
        std::fs::write(&local_path, b"test").unwrap();
        let local_path = local_path.to_string_lossy().to_string();
        let local_url = format!("file://{local_path}");
        db.conn
            .execute(
                "INSERT INTO tracks
                 (track_id, persistent_id, name, date_modified, location_raw, location_path, file_exists)
                 VALUES (1, 'LOCATION00000001', 'Track', '2026-01-01T00:00:00Z', ?1, ?2, 0)",
                rusqlite::params![local_url, local_path],
            )
            .unwrap();
        let mut incoming = named_track(1, "LOCATION00000001", "Track", "2026-02-01T00:00:00Z");
        incoming.fields.insert(
            "Location".to_string(),
            PlistValue::Str("file:///xml/song.mp3".to_string()),
        );
        db.begin_import().unwrap();
        let mut seen = HashSet::new();
        let mut claimed = HashSet::new();
        db.insert_track(&incoming, "/xml/song.mp3", false, &mut seen, &mut claimed)
            .unwrap();
        db.finish_import().unwrap();

        let location: (String, String, i64) = db
            .conn
            .query_row(
                "SELECT location_raw, location_path, file_exists
                 FROM tracks WHERE persistent_id = 'LOCATION00000001'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(location, (local_url, local_path, 1));
    }

    #[test]
    fn merge_adopts_xml_location_when_local_file_is_gone() {
        let db = Database::open_memory().unwrap();
        let temp_dir = tempfile::tempdir().unwrap();
        let missing_path = temp_dir.path().join("gone.mp3");
        db.conn
            .execute(
                "INSERT INTO tracks
                 (track_id, persistent_id, name, date_modified, location_raw, location_path, file_exists)
                 VALUES (1, 'LOCATION00000002', 'Track', '2026-01-01T00:00:00Z',
                         'file:///old/gone.mp3', ?1, 1)",
                [missing_path.to_string_lossy().as_ref()],
            )
            .unwrap();
        let mut incoming = named_track(1, "LOCATION00000002", "Track", "2026-02-01T00:00:00Z");
        incoming.fields.insert(
            "Location".to_string(),
            PlistValue::Str("file:///xml/new-song.mp3".to_string()),
        );
        db.begin_import().unwrap();
        let mut seen = HashSet::new();
        let mut claimed = HashSet::new();
        db.insert_track(
            &incoming,
            "/xml/new-song.mp3",
            false,
            &mut seen,
            &mut claimed,
        )
        .unwrap();
        db.finish_import().unwrap();

        let location: (String, String, i64) = db
            .conn
            .query_row(
                "SELECT location_raw, location_path, file_exists
                 FROM tracks WHERE persistent_id = 'LOCATION00000002'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            location,
            (
                "file:///xml/new-song.mp3".to_string(),
                "/xml/new-song.mp3".to_string(),
                0,
            )
        );
    }

    #[test]
    fn reimport_missing_pid_track_uses_location_without_growing() {
        let db = Database::open_memory().unwrap();
        for _ in 0..2 {
            let mut raw = RawTrack::default();
            raw.fields
                .insert("Track ID".to_string(), PlistValue::Int(1));
            raw.fields.insert(
                "Location".to_string(),
                PlistValue::Str("file:///music/no-pid.mp3".to_string()),
            );
            db.begin_import().unwrap();
            let mut persistent_ids = HashSet::new();
            let mut claimed_ids = HashSet::new();
            db.insert_track(
                &raw,
                "/music/no-pid.mp3",
                false,
                &mut persistent_ids,
                &mut claimed_ids,
            )
            .unwrap();
            db.finish_import().unwrap();
        }

        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn reimport_duplicate_pid_tracks_claim_distinct_locations_without_growing() {
        let db = Database::open_memory().unwrap();
        for _ in 0..2 {
            db.begin_import().unwrap();
            let mut persistent_ids = HashSet::new();
            let mut claimed_ids = HashSet::new();
            for (track_id, location) in [
                (1, "file:///music/duplicate-a.mp3"),
                (2, "file:///music/duplicate-b.mp3"),
            ] {
                let mut raw = raw_track(track_id, "DUPLICATEPID0001");
                raw.fields.insert(
                    "Location".to_string(),
                    PlistValue::Str(location.to_string()),
                );
                db.insert_track(
                    &raw,
                    &location["file://".len()..],
                    false,
                    &mut persistent_ids,
                    &mut claimed_ids,
                )
                .unwrap();
            }
            db.finish_import().unwrap();
        }

        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn reimport_degenerate_playlists_uses_name_and_parent_without_growing() {
        let db = Database::open_memory().unwrap();
        for _ in 0..2 {
            db.begin_import().unwrap();
            let mut persistent_ids = HashSet::new();
            let mut claimed_ids = HashSet::new();
            let track_id_map = HashMap::new();

            let mut missing_pid = RawPlaylist::default();
            missing_pid
                .fields
                .insert("Playlist ID".to_string(), PlistValue::Int(10));
            missing_pid
                .fields
                .insert("Name".to_string(), PlistValue::Str("No PID".to_string()));
            db.insert_playlist(
                &missing_pid,
                0,
                &track_id_map,
                &mut persistent_ids,
                &mut claimed_ids,
            )
            .unwrap();

            for (playlist_id, name) in [(11, "Duplicate A"), (12, "Duplicate B")] {
                let raw = raw_playlist(playlist_id, "DUPPLAYLIST00001", name, vec![]);
                db.insert_playlist(
                    &raw,
                    playlist_id,
                    &track_id_map,
                    &mut persistent_ids,
                    &mut claimed_ids,
                )
                .unwrap();
            }
            db.finish_import().unwrap();
        }

        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM playlists", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 3);
    }

    #[test]
    fn import_generates_missing_and_duplicate_persistent_ids() {
        let db = Database::open_memory().unwrap();
        db.begin_import().unwrap();
        let mut imported_track_ids = HashSet::new();
        let mut claimed_track_ids = HashSet::new();

        for (track_id, persistent_id) in [
            (1, Some("ABCDEF0123456789")),
            (2, Some("ABCDEF0123456789")),
            (3, Some("")),
            (4, None),
        ] {
            let mut raw = RawTrack::default();
            raw.fields
                .insert("Track ID".to_string(), PlistValue::Int(track_id));
            if let Some(persistent_id) = persistent_id {
                raw.fields.insert(
                    "Persistent ID".to_string(),
                    PlistValue::Str(persistent_id.to_string()),
                );
            }
            db.insert_track(
                &raw,
                "",
                true,
                &mut imported_track_ids,
                &mut claimed_track_ids,
            )
            .unwrap();
        }

        let track_id_map = HashMap::new();
        let mut imported_playlist_ids = HashSet::new();
        let mut claimed_playlist_ids = HashSet::new();
        for (playlist_id, persistent_id) in [
            (10, Some("1234567890ABCDEF")),
            (11, Some("1234567890ABCDEF")),
            (12, Some("")),
            (13, None),
        ] {
            let mut raw = RawPlaylist::default();
            raw.fields
                .insert("Playlist ID".to_string(), PlistValue::Int(playlist_id));
            raw.fields.insert(
                "Name".to_string(),
                PlistValue::Str(format!("playlist {playlist_id}")),
            );
            if let Some(persistent_id) = persistent_id {
                raw.fields.insert(
                    "Playlist Persistent ID".to_string(),
                    PlistValue::Str(persistent_id.to_string()),
                );
            }
            db.insert_playlist(
                &raw,
                playlist_id,
                &track_id_map,
                &mut imported_playlist_ids,
                &mut claimed_playlist_ids,
            )
            .unwrap();
        }
        db.finish_import().unwrap();

        assert_non_empty_unique_ids(&db.conn, "tracks", 4);
        assert_non_empty_unique_ids(&db.conn, "playlists", 4);
        let first_track: String = db
            .conn
            .query_row(
                "SELECT persistent_id FROM tracks WHERE track_id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(first_track, "ABCDEF0123456789");
        let first_playlist: String = db
            .conn
            .query_row(
                "SELECT persistent_id FROM playlists WHERE playlist_id = 10",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(first_playlist, "1234567890ABCDEF");
    }

    /// #171: 技術メタデータ列が無い旧 DB に冪等に列を足し、既存行は NULL のまま残すこと。
    #[test]
    fn sort_columns_migration_adds_nullable_columns_idempotently() {
        // create_tables だけの旧 DB には読みの列 (#156) が無い。
        let conn = legacy_connection();
        for col in SORT_COLUMNS {
            assert!(!column_exists(&conn, "tracks", col).unwrap());
        }
        conn.execute(
            "INSERT INTO tracks (track_id, persistent_id, name) VALUES (1, 'AAAABBBBCCCCDDDD', 'Old')",
            [],
        )
        .unwrap();
        migrate(&conn).unwrap();
        migrate(&conn).unwrap(); // 2 回目も失敗しない
        for col in SORT_COLUMNS {
            assert!(
                column_exists(&conn, "tracks", col).unwrap(),
                "{col} missing"
            );
            let v: Option<String> = conn
                .query_row(
                    &format!("SELECT {col} FROM tracks WHERE track_id = 1"),
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(v, None);
        }
    }

    /// `sort_key(読み, 表示値)` は読み優先・畳み込み済み・どちらも空なら NULL (#156)。
    #[test]
    fn sort_key_sql_function() {
        let db = Database::open_memory().unwrap();
        let q = |sql: &str| -> Option<String> { db.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(q("SELECT sort_key('うみ', '海')").as_deref(), Some("うみ"));
        assert_eq!(
            q("SELECT sort_key(NULL, 'サクラ')").as_deref(),
            Some("さくら")
        );
        assert_eq!(q("SELECT sort_key(' ', 'ｻｸﾗ')").as_deref(), Some("さくら"));
        assert_eq!(q("SELECT sort_key(NULL, 'Song')").as_deref(), Some("Song"));
        assert_eq!(q("SELECT sort_key(NULL, '  ')"), None);
        assert_eq!(q("SELECT sort_key(NULL, NULL)"), None);
        assert_eq!(q("SELECT sort_key(NULL, 12)").as_deref(), Some("12"));
    }

    #[test]
    fn tech_meta_migration_adds_nullable_columns_idempotently() {
        let conn = legacy_connection();
        // 列追加前の旧 DB を模すため、現行スキーマから技術列を落とす。
        for (col, _) in TECH_META_COLUMNS {
            conn.execute_batch(&format!("ALTER TABLE tracks DROP COLUMN {col};"))
                .unwrap();
            assert!(!column_exists(&conn, "tracks", col).unwrap());
        }
        conn.execute(
            "INSERT INTO tracks (track_id, persistent_id, name) VALUES (1, 'AAAABBBBCCCCDDDD', 'Old')",
            [],
        )
        .unwrap();
        migrate(&conn).unwrap();
        migrate(&conn).unwrap(); // 2 回目も失敗しない
        for (col, _) in TECH_META_COLUMNS {
            assert!(
                column_exists(&conn, "tracks", col).unwrap(),
                "{col} missing"
            );
        }
        let (bitrate, codec): (Option<i64>, Option<String>) = conn
            .query_row(
                "SELECT bitrate_kbps, codec FROM tracks WHERE track_id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(bitrate, None);
        assert_eq!(codec, None);
    }

    /// #171: iTunes XML の Bit Rate / Sample Rate / Size / Kind を新規行に取り込み、
    /// 既存行では NULL の列だけを埋める (ファイル由来の値は上書きしない)。
    #[test]
    fn xml_import_populates_tech_meta() {
        let db = Database::open_memory().unwrap();
        let mut raw = named_track(1, "1111222233334444", "Song", "2026-01-01T00:00:00Z");
        raw.fields
            .insert("Bit Rate".to_string(), PlistValue::Int(320));
        raw.fields
            .insert("Sample Rate".to_string(), PlistValue::Int(44_100));
        raw.fields
            .insert("Size".to_string(), PlistValue::Int(9_876_543));
        raw.fields.insert(
            "Kind".to_string(),
            PlistValue::Str("MPEG audio file".to_string()),
        );
        merge_tracks(&db, std::slice::from_ref(&raw));

        let t = db.get_track_by_track_id(1).unwrap().unwrap();
        assert_eq!(t.bitrate_kbps, Some(320));
        assert_eq!(t.sample_rate_hz, Some(44_100));
        assert_eq!(t.file_size_bytes, Some(9_876_543));
        assert_eq!(t.codec.as_deref(), Some("MP3"));
        assert_eq!(t.bit_depth, None);

        // 既存行: ファイル由来で bitrate が入っている状態で再インポートしても上書きしない。
        db.conn
            .execute(
                "UPDATE tracks SET bitrate_kbps = 256, sample_rate_hz = NULL WHERE track_id = 1",
                [],
            )
            .unwrap();
        merge_tracks(&db, std::slice::from_ref(&raw));
        let t = db.get_track_by_track_id(1).unwrap().unwrap();
        assert_eq!(t.bitrate_kbps, Some(256));
        assert_eq!(t.sample_rate_hz, Some(44_100));
    }

    fn table_exists(db: &Database, name: &str) -> bool {
        let count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [name],
                |row| row.get(0),
            )
            .unwrap();
        count > 0
    }

    #[test]
    fn open_migrates_once_per_path_until_forgotten() {
        let dir = tempfile::tempdir().unwrap();

        // 初回 open でスキーマ作成 + マイグレーションされ、記録される。
        let db = Database::open(dir.path()).unwrap();
        assert!(Database::is_marked_migrated(dir.path()));
        assert!(table_exists(&db, "recent_tracks"));

        // 2 回目以降の open では create_tables / migrate を省くので、
        // 外から消したテーブルは再作成されない。
        db.conn.execute_batch("DROP TABLE recent_tracks;").unwrap();
        drop(db);
        let db = Database::open(dir.path()).unwrap();
        assert!(!table_exists(&db, "recent_tracks"));
        drop(db);

        // 復元などで forget_migrated した後の open では再びマイグレーションが走る。
        forget_migrated(dir.path());
        assert!(!Database::is_marked_migrated(dir.path()));
        let db = Database::open(dir.path()).unwrap();
        assert!(Database::is_marked_migrated(dir.path()));
        assert!(table_exists(&db, "recent_tracks"));
    }
}
