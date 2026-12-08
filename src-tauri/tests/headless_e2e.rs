//! サーバー常駐モード (`crateforge --server --headless`) の e2e テスト (#88 P1a)。
//!
//! 実バイナリを表示サーバー無し (`DISPLAY` / `WAYLAND_DISPLAY` を外した環境) で起動し、
//! health・ペアリング (CLI での承認)・取り込み・原本配信・SIGTERM での終了を確かめる。
//! データは一時ディレクトリ (`--data-dir`) に置き、XDG のディレクトリも一時ディレクトリへ
//! 向けるので、実際のライブラリには触らない。
//!
//! SIGTERM を `kill` コマンドで送るので Linux だけで走らせる。
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_crateforge");
/// 起動情報の行の接頭辞 (`server_mode::LISTENING_PREFIX` と同じ。形式を固定している)。
const LISTENING_PREFIX: &str = "crateforge server listening on http://127.0.0.1:";

/// 表示サーバー無し・XDG も一時ディレクトリ向けにしたコマンド。
fn command(home: &Path) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("HOME", home)
        .env("XDG_DATA_HOME", home.join("xdg-data"))
        .env("XDG_CACHE_HOME", home.join("xdg-cache"))
        .env("XDG_CONFIG_HOME", home.join("xdg-config"))
        // 127.0.0.1 への接続がプロキシに向かないように。
        .env("NO_PROXY", "*");
    cmd
}

/// 起動したサーバー。drop で必ず止める (テストが途中で失敗しても子プロセスを残さない)。
struct Server {
    child: Child,
    lines: mpsc::Receiver<String>,
    port: u16,
}

impl Server {
    fn start(home: &Path, data: &Path) -> Server {
        let mut child = command(home)
            .args(["--server", "--headless", "--port", "0", "--data-dir"])
            .arg(data)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn crateforge --server");
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                eprintln!("[server] {line}");
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut server = Server {
            child,
            lines,
            port: 0,
        };
        let line = server.wait_line(|l| l.starts_with(LISTENING_PREFIX), Duration::from_secs(60));
        let rest = &line[LISTENING_PREFIX.len()..];
        let (port, tail) = rest.split_once(' ').expect("port then details");
        server.port = port.parse().expect("port number");
        assert!(
            tail.starts_with("(mode=server, data="),
            "unexpected line: {line}"
        );
        assert!(server.port != 0);
        server
    }

    fn wait_line(&mut self, pred: impl Fn(&str) -> bool, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(l) if pred(&l) => return l,
                Ok(_) => {}
                Err(e) => {
                    let status = self.child.try_wait();
                    panic!("expected line not printed ({e}); child status: {status:?}");
                }
            }
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{}", self.port, path)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// 0.5 秒の無音 (16bit mono 44.1kHz) の WAV。
fn write_wav(path: &Path) {
    let rate: u32 = 44100;
    let samples = rate / 2;
    let data_len = samples * 2;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    // 完全な無音だと「ゼロ埋め破損の疑い」で取り込みがスキップされうるので、小さな波を入れる。
    for i in 0..samples {
        let v: i16 = if (i / 50) % 2 == 0 { 1000 } else { -1000 };
        b.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, b).unwrap();
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(60))
        .build()
        .unwrap()
}

#[tokio::test]
async fn headless_server_end_to_end() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let mut server = Server::start(home.path(), &data);
    let http = client();

    // 二重起動は「既に起動しています」で終了コード 1。
    let second = command(home.path())
        .args(["--server", "--headless", "--port", "0", "--data-dir"])
        .arg(&data)
        .output()
        .unwrap();
    assert_eq!(second.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&second.stderr).contains("already running"));

    // 1. health は mode=server、リモート再生は無い。
    let health: serde_json::Value = http
        .get(server.url("/api/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["mode"], "server");
    assert_eq!(health["capabilities"]["remotePlayback"], false);
    let remote = http
        .get(server.url("/api/remote/state"))
        .send()
        .await
        .unwrap();
    assert_eq!(remote.status().as_u16(), 503);

    // 管理用シークレットは 0600 で作られている。
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(data.join("admin-token"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // 2. ペアリング: start → CLI で承認 → poll でトークン。
    let start: serde_json::Value = http
        .post(server.url("/api/pair/start"))
        .json(&serde_json::json!({ "deviceName": "e2e phone", "platform": "test" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let code = start["code"].as_str().unwrap().to_string();
    let session = start["session"].as_str().unwrap().to_string();
    // サーバーは承認のしかたを標準出力に出す。
    server.wait_line(
        |l| l.starts_with(&format!("pairing requested: code={code} ")),
        Duration::from_secs(10),
    );

    let port = server.port.to_string();
    let list = command(home.path())
        .args(["pair", "list", "--port", &port, "--data-dir"])
        .arg(&data)
        .output()
        .unwrap();
    assert_eq!(list.status.code(), Some(0), "{list:?}");
    assert!(String::from_utf8_lossy(&list.stdout).contains(&code));

    // --port を付けなくても、サーバーが書いた実ポート (server-port) で繋がる。
    let approve = command(home.path())
        .args(["pair", "approve", &code, "--data-dir"])
        .arg(&data)
        .output()
        .unwrap();
    assert_eq!(approve.status.code(), Some(0), "{approve:?}");

    // 同じコードをもう一度承認しようとすると「見つからない」(2)。
    let again = command(home.path())
        .args(["pair", "approve", &code, "--port", &port, "--data-dir"])
        .arg(&data)
        .output()
        .unwrap();
    assert_eq!(again.status.code(), Some(2), "{again:?}");

    let poll: serde_json::Value = http
        .get(server.url(&format!("/api/pair/poll?session={session}")))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(poll["status"], "approved");
    assert!(poll["token"].as_str().is_some_and(|t| !t.is_empty()));

    // 3. 取り込み (ループバック専用の API)。
    let music = home.path().join("music");
    std::fs::create_dir_all(&music).unwrap();
    let wav = music.join("e2e tone.wav");
    write_wav(&wav);
    let import = http
        .post(server.url("/api/import"))
        .json(&serde_json::json!({ "paths": [wav.to_str().unwrap()] }))
        .send()
        .await
        .unwrap();
    assert_eq!(import.status().as_u16(), 200);
    let import: serde_json::Value = import.json().await.unwrap();
    assert_eq!(import["imported"], 1, "{import}");

    let tracks: serde_json::Value = http
        .get(server.url("/api/tracks"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = tracks[0]["trackId"].as_i64().expect("track id");

    // 4. 原本配信。
    let stream = http
        .get(server.url(&format!("/api/tracks/{id}/stream?original=true")))
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status().as_u16(), 200);
    let bytes = stream.bytes().await.unwrap();
    assert_eq!(bytes.as_ref(), std::fs::read(&wav).unwrap().as_slice());

    // 5. SIGTERM で正常終了 (終了コード 0)。
    let pid = server.child.id().to_string();
    let killed = Command::new("kill").args(["-TERM", &pid]).status().unwrap();
    assert!(killed.success());
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(s) = server.child.try_wait().unwrap() {
            break s;
        }
        assert!(
            Instant::now() < deadline,
            "server did not exit after SIGTERM"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(status.code(), Some(0));
    // 停止時に実ポートのファイルを片付ける。
    assert!(!data.join("server-port").exists());

    // サーバーが止まった後の CLI は「繋がらない」(3)。
    let down = command(home.path())
        .args(["pair", "list", "--port", &port, "--data-dir"])
        .arg(&data)
        .output()
        .unwrap();
    assert_eq!(down.status.code(), Some(3), "{down:?}");
}
