//! サーバーの識別情報 (serverId / サーバー名) の取得・設定。
//!
//! `/api/health` と mDNS 広告 (TXT `id` / `name`) が同じ値を返すよう、ロジックをここに集約する。
//! 値は `app_state` に保存する:
//!   - `server_id`   : 初回アクセス時に生成する永続 ID
//!   - `server_name` : ユーザーが設定した表示名 (未設定 / 空文字 = 既定名)

use crate::db::Database;

/// `app_state` キー: serverId。
pub const KEY_SERVER_ID: &str = "server_id";
/// `app_state` キー: ユーザー設定のサーバー名。
pub const KEY_SERVER_NAME: &str = "server_name";
/// サーバー名の最大文字数 (trim 後)。
pub const MAX_SERVER_NAME_CHARS: usize = 64;

/// serverId を返す。未生成ならここで生成して保存する (複数経路から同時に呼ばれても同じ値になる)。
pub fn ensure_server_id(db: &Database) -> Result<String, rusqlite::Error> {
    if let Some(id) = db.get_state(KEY_SERVER_ID)? {
        return Ok(id);
    }
    let track_count = db.library_stats()?.track_count as u64;
    let generated = crate::db::generate_persistent_id(track_count);
    db.get_or_create_state(KEY_SERVER_ID, &generated)
}

/// serverId をデータディレクトリごとに覚えておく（一度決まった serverId は変わらない。ただし
/// バックアップから DB を復元すると変わりうるので、復元時に [`forget_cached_server_id`] で捨てる）。
/// 認証に失敗した LAN リクエストの応答に載せるため、そのたびに DB を開かない。
static SERVER_ID_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, String>>,
> = std::sync::OnceLock::new();

/// そのデータディレクトリの serverId（初回だけ DB から読む・無ければ生成）。DB が開けなければ None。
pub fn cached_server_id(app_data_dir: &std::path::Path) -> Option<String> {
    let cache = SERVER_ID_CACHE.get_or_init(Default::default);
    if let Some(id) = cache.lock().ok()?.get(app_data_dir) {
        return Some(id.clone());
    }
    let db = Database::open(app_data_dir).ok()?;
    let id = ensure_server_id(&db).ok()?;
    cache
        .lock()
        .ok()?
        .insert(app_data_dir.to_path_buf(), id.clone());
    Some(id)
}

/// [`cached_server_id`] の覚えた値を捨てる（DB を差し替えたとき。次の呼び出しで DB から読み直す）。
pub fn forget_cached_server_id(app_data_dir: &std::path::Path) {
    if let Some(cache) = SERVER_ID_CACHE.get() {
        if let Ok(mut map) = cache.lock() {
            map.remove(app_data_dir);
        }
    }
}

/// 未設定時に使う既定名 (OS のホスト名。複数台の区別に使う)。
pub fn default_server_name() -> String {
    crate::mdns::instance_name()
}

/// ユーザーが設定した名前だけを返す (未設定・空文字は None)。
pub fn stored_server_name(db: &Database) -> Result<Option<String>, rusqlite::Error> {
    Ok(db
        .get_state(KEY_SERVER_NAME)?
        .filter(|s| !s.trim().is_empty()))
}

/// 実際に名乗る名前 (設定値、無ければ既定名)。
pub fn effective_server_name(db: &Database) -> Result<String, rusqlite::Error> {
    Ok(stored_server_name(db)?.unwrap_or_else(default_server_name))
}

/// 入力を検証・正規化する。前後空白を除去し、空なら `None` (= クリアして既定名へ)。
/// 制御文字を含む、または 64 文字を超える場合はエラー。
pub fn normalize_server_name(input: &str) -> Result<Option<String>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("サーバー名に制御文字は使えません".to_string());
    }
    if trimmed.chars().count() > MAX_SERVER_NAME_CHARS {
        return Err(format!(
            "サーバー名は {MAX_SERVER_NAME_CHARS} 文字以内にしてください"
        ));
    }
    Ok(Some(trimmed.to_string()))
}

/// サーバー名を保存する。空 / 空白のみはクリア (既定名に戻す)。保存した値 (クリア時は None) を返す。
pub fn save_server_name(db: &Database, input: &str) -> Result<Option<String>, String> {
    let normalized = normalize_server_name(input)?;
    db.set_state(KEY_SERVER_NAME, normalized.as_deref().unwrap_or(""))
        .map_err(|e| e.to_string())?;
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path()).unwrap();
        (dir, db)
    }

    #[test]
    fn normalize_trims_and_clears() {
        assert_eq!(
            normalize_server_name("  Studio  ").unwrap(),
            Some("Studio".into())
        );
        assert_eq!(normalize_server_name("").unwrap(), None);
        assert_eq!(normalize_server_name("  \u{3000} ").unwrap(), None);
    }

    #[test]
    fn normalize_validates() {
        assert!(normalize_server_name(&"あ".repeat(64)).is_ok());
        assert!(normalize_server_name(&"あ".repeat(65)).is_err());
        assert!(normalize_server_name("a\nb").is_err());
    }

    #[test]
    fn save_and_clear_server_name() {
        let (_d, db) = temp_db();
        assert_eq!(stored_server_name(&db).unwrap(), None);
        assert_eq!(effective_server_name(&db).unwrap(), default_server_name());
        assert_eq!(
            save_server_name(&db, " Studio ").unwrap(),
            Some("Studio".into())
        );
        assert_eq!(stored_server_name(&db).unwrap(), Some("Studio".into()));
        assert_eq!(effective_server_name(&db).unwrap(), "Studio");
        assert_eq!(save_server_name(&db, "   ").unwrap(), None);
        assert_eq!(stored_server_name(&db).unwrap(), None);
        assert_eq!(effective_server_name(&db).unwrap(), default_server_name());
        assert!(save_server_name(&db, &"x".repeat(65)).is_err());
    }

    #[test]
    fn server_id_is_stable() {
        let (_d, db) = temp_db();
        let a = ensure_server_id(&db).unwrap();
        assert_eq!(a.len(), 16);
        assert_eq!(ensure_server_id(&db).unwrap(), a);
    }
}
