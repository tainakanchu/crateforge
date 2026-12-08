//! デバイスペアリング レジストリ。
//!
//! TV/モバイル端末（クライアント）がトークンを知らずに LAN API へ接続できるようにするための
//! ペアリング機構。フロー:
//!   1. クライアントが POST /api/pair/start を叩く → session + code が返る。
//!   2. クライアントはコードを画面に表示し、GET /api/pair/poll?session=<id> を繰り返す。
//!   3. デスクトップ側ユーザーがコードを入力して承認 (`approve_pairing` コマンド)。
//!   4. poll が `approved` + token を返す → クライアントは以後そのトークンで LAN API を叩く。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 1 ペアリングセッションの状態。
#[derive(Clone, Debug)]
pub struct Pairing {
    /// 乱数由来の人間向け短コード（大文字 6 文字、曖昧文字除外）。
    pub code: String,
    /// デスクトップ側ユーザーが承認したか。
    pub approved: bool,
    /// 承認済みならトークンが入る。
    pub token: Option<String>,
    /// 作成日時（有効期限チェック用）。
    pub created_at: Instant,
    /// クライアントが申告した端末名（承認ダイアログ表示用、任意）。
    pub device_name: Option<String>,
    /// クライアントが申告したプラットフォーム（任意）。
    pub platform: Option<String>,
}

/// ペアリングセッション一覧を保持するレジストリ。`Arc<Mutex<...>>` でスレッド間共有。
#[derive(Clone, Debug, Default)]
pub struct PairingRegistry(pub Arc<Mutex<HashMap<String, Pairing>>>);

impl PairingRegistry {
    /// 新規セッションを作成する。
    /// `session_id` (UUID 相当のランダム文字列) と人間向けの `code` (6 文字) を返す。
    /// `device_name` / `platform` はクライアントが申告したメタ情報（任意）。
    pub fn create_session(
        &self,
        device_name: Option<String>,
        platform: Option<String>,
    ) -> (String, String) {
        let session_id = gen_session_id();
        let code = gen_code();
        let pairing = Pairing {
            code: code.clone(),
            approved: false,
            token: None,
            created_at: Instant::now(),
            device_name,
            platform,
        };
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        // 古いエントリを掃除してから追加する。
        prune(&mut map);
        map.insert(session_id.clone(), pairing);
        (session_id, code)
    }

    /// `code` に一致するセッションを承認する。
    /// 見つかれば `approved = true` + `token = Some(token)` をセットして `true` を返す。
    /// 見つからない場合・有効期限切れの場合は `false`。
    pub fn approve_by_code(&self, code: &str, token: String) -> bool {
        let code_normalized = code.trim().to_uppercase();
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        prune(&mut map);
        for pairing in map.values_mut() {
            if pairing.code == code_normalized && !pairing.approved {
                pairing.approved = true;
                pairing.token = Some(token);
                return true;
            }
        }
        false
    }

    /// `code` に一致する未承認・有効期限内のセッションの申告メタ
    /// `(device_name, platform)` を覗き見る。承認前にデバイス別トークンを
    /// 発行する際、その端末名/プラットフォームを記録するために使う。
    /// 見つからなければ `None`。
    pub fn peek_pending(&self, code: &str) -> Option<(Option<String>, Option<String>)> {
        let code_normalized = code.trim().to_uppercase();
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        prune(&mut map);
        map.values()
            .find(|p| p.code == code_normalized && !p.approved)
            .map(|p| (p.device_name.clone(), p.platform.clone()))
    }

    /// 有効期限内で未承認のセッションの数 (`POST /api/pair/start` の受け付け上限に使う)。
    pub fn pending_count(&self) -> usize {
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        prune(&mut map);
        map.values().filter(|p| !p.approved).count()
    }

    /// `session_id` でポーリングする。
    /// - `None` → セッション不明 or 有効期限切れ。
    /// - `Some((false, None))` → pending。
    /// - `Some((true, Some(token)))` → approved。
    pub fn poll(&self, session_id: &str) -> Option<(bool, Option<String>)> {
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        prune(&mut map);
        map.get(session_id).map(|p| (p.approved, p.token.clone()))
    }

    /// 未承認 + 有効期限内のセッション一覧を返す（デスクトップ UI 向け）。
    pub fn pending_list(&self) -> Vec<PairingInfo> {
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        prune(&mut map);
        map.values()
            .filter(|p| !p.approved)
            .map(|p| PairingInfo {
                code: p.code.clone(),
                age_secs: p.created_at.elapsed().as_secs(),
                device_name: p.device_name.clone(),
                platform: p.platform.clone(),
            })
            .collect()
    }
}

/// コードで指定したペアリング要求を承認する (`AppHandle` に依存しない本体)。
///
/// デスクトップの `approve_pairing` コマンドと、ヘッドレス向けの
/// `POST /api/admin/pair/approve` (#88) の両方がこれを呼ぶ。手順は従来の
/// `approve_pairing` と同じ:
/// 1. 保留中の申告メタ (端末名/プラットフォーム) を覗く。無ければトークンを発行せず `Ok(false)`。
/// 2. この端末専用のトークンを生成する。
/// 3. `approve_by_code` で承認する (poll で端末がトークンを受け取る)。
/// 4. 承認できたときだけ DB へ永続化し、稼働中サーバーの有効集合へ加える
///    (失敗時に「幽霊トークン」を残さないため)。
pub fn approve(
    app_data_dir: &std::path::Path,
    pairings: &PairingRegistry,
    valid_tokens: &crate::devices::ValidTokens,
    code: &str,
    role: crate::devices::DeviceRole,
) -> Result<bool, String> {
    let (device_name, platform) = match pairings.peek_pending(code) {
        Some(meta) => meta,
        None => return Ok(false),
    };
    let new_token = crate::devices::gen_token();
    let approved = pairings.approve_by_code(code, new_token.clone());
    if approved {
        let db = crate::db::Database::open(app_data_dir)
            .map_err(|e| format!("Failed to open database: {}", e))?;
        crate::devices::add_device_with_token(&db, device_name, platform, new_token.clone(), role)?;
        valid_tokens.insert_with_role(new_token, role);
    }
    Ok(approved)
}

/// `list_pending_pairings` コマンドが返すエントリ。
#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PairingInfo {
    pub code: String,
    pub age_secs: u64,
    /// クライアントが申告した端末名（任意）。
    pub device_name: Option<String>,
    /// クライアントが申告したプラットフォーム（任意）。
    pub platform: Option<String>,
}

/// 有効期限 (10 分)。
const EXPIRY: Duration = Duration::from_secs(600);

/// 古いエントリをまとめて削除する。
fn prune(map: &mut HashMap<String, Pairing>) {
    map.retain(|_, p| p.created_at.elapsed() < EXPIRY);
}

/// ランダムなセッション ID (32 文字 hex)。
fn gen_session_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).unwrap_or_default();
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

/// 人間向け 6 文字コード（曖昧文字 0,O,I,L を除外したアルファベット大文字 + 数字）。
const SAFE_CHARS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

fn gen_code() -> String {
    let mut bytes = [0u8; 6];
    getrandom::getrandom(&mut bytes).unwrap_or_default();
    bytes
        .iter()
        .map(|b| {
            let idx = (*b as usize) % SAFE_CHARS.len();
            SAFE_CHARS[idx] as char
        })
        .collect()
}

// ────────────────────────────── unit tests ──────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// create → poll(pending) → approve(by code) → poll(approved + token)
    #[test]
    fn test_create_poll_approve_poll() {
        let reg = PairingRegistry::default();

        // 1. セッション作成。
        let (session, code) = reg.create_session(None, None);
        assert!(!session.is_empty());
        assert_eq!(code.len(), 6);

        // 2. poll: まだ pending。
        let result = reg.poll(&session);
        assert_eq!(result, Some((false, None)));

        // 3. approve: コードで承認。
        let tok = "my-secret-token".to_string();
        let ok = reg.approve_by_code(&code, tok.clone());
        assert!(ok);

        // 4. poll: approved + token が返る。
        let result = reg.poll(&session);
        assert_eq!(result, Some((true, Some(tok))));
    }

    /// 存在しないコードを承認しようとしても false になる。
    #[test]
    fn test_wrong_code_no_approval() {
        let reg = PairingRegistry::default();
        let (_session, _code) = reg.create_session(None, None);

        let ok = reg.approve_by_code("ZZZZZZ", "token".to_string());
        assert!(!ok);
    }

    /// 大文字小文字・前後空白は正規化されて一致する。
    #[test]
    fn test_code_case_insensitive_trim() {
        let reg = PairingRegistry::default();
        let (_session, code) = reg.create_session(None, None);
        let lower = format!(" {} ", code.to_lowercase());
        let ok = reg.approve_by_code(&lower, "tok".to_string());
        assert!(ok);
    }

    /// 不明な session ID は poll が None を返す。
    #[test]
    fn test_unknown_session_returns_none() {
        let reg = PairingRegistry::default();
        assert!(reg.poll("nonexistent-session").is_none());
    }

    /// 承認済みのコードを二重承認しようとしても false になる。
    #[test]
    fn test_double_approve_returns_false() {
        let reg = PairingRegistry::default();
        let (_session, code) = reg.create_session(None, None);

        let ok1 = reg.approve_by_code(&code, "tok1".to_string());
        assert!(ok1);
        let ok2 = reg.approve_by_code(&code, "tok2".to_string());
        assert!(!ok2);
    }

    /// pending_list は未承認セッションのみ返し、申告された端末名を含める。
    #[test]
    fn test_pending_list() {
        let reg = PairingRegistry::default();
        let (_s1, _c1) = reg.create_session(Some("Living Room TV".into()), Some("tvos".into()));
        let (_s2, c2) = reg.create_session(None, None);

        // c2 を承認。
        reg.approve_by_code(&c2, "tok".to_string());

        let pending = reg.pending_list();
        // 2 セッション中 1 つが承認済みなので 1 件のみ。
        assert_eq!(pending.len(), 1);
        // 残った未承認セッションは端末名を保持している。
        assert_eq!(pending[0].device_name.as_deref(), Some("Living Room TV"));
    }

    /// peek_pending は未承認セッションの申告メタを返し、承認済み/未知コードは None。
    #[test]
    fn test_peek_pending() {
        let reg = PairingRegistry::default();
        let (_s, code) = reg.create_session(Some("My Phone".into()), Some("android".into()));

        let meta = reg.peek_pending(&code).expect("pending should be found");
        assert_eq!(meta.0.as_deref(), Some("My Phone"));
        assert_eq!(meta.1.as_deref(), Some("android"));

        // 大小・空白は正規化される。
        assert!(reg
            .peek_pending(&format!("  {}  ", code.to_lowercase()))
            .is_some());

        // 承認後は pending ではないので None。
        reg.approve_by_code(&code, "tok".to_string());
        assert!(reg.peek_pending(&code).is_none());

        // 未知コードは None。
        assert!(reg.peek_pending("ZZZZZZ").is_none());
    }

    /// gen_code は SAFE_CHARS のみから構成される。
    #[test]
    fn test_gen_code_uses_safe_chars() {
        for _ in 0..100 {
            let code = gen_code();
            assert_eq!(code.len(), 6);
            for ch in code.chars() {
                assert!(SAFE_CHARS.contains(&(ch as u8)), "unexpected char: {ch}");
            }
        }
    }
}
