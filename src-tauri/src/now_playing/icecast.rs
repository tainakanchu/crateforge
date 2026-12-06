//! 偽の Icecast サーバー: DJ ソフトの配信機能 (Traktor / Mixxx の Broadcasting) の
//! SOURCE / PUT 接続を受け、Ogg ストリームのコメントヘッダから artist / title を拾う。
//! 音声データは読み捨てる。`/admin/metadata?mode=updinfo` (MP3 配信などのメタデータ更新) も受ける。
//!
//! Ported from the author's playing-song-viewer agent (`agent/src/icecast.rs`, MIT).
//! 変更点: 止められるサーバー ([`IcecastServer`]) にした (設定のオン/オフ・ポート変更で
//! 作り直すため)。受け取った曲は channel ではなくコールバックで渡す。`/status-json.xsl` は
//! 最小限の応答だけにした。

use super::httpreq::{read_head, Request};
use super::ogg::{OggParser, TrackInfo};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// 受け取った曲の通知先。第 2 引数は経路 ("ogg" / "updinfo")。
pub type OnTrack = Arc<dyn Fn(TrackInfo, &'static str) + Send + Sync>;

/// 無音 (データが来ない) のまま待つ上限。Traktor は配信中ずっと送り続けるので、
/// これを超えたら接続を閉じる。
const MAX_IDLE: Duration = Duration::from_secs(20 * 60);
/// 停止フラグを確かめる間隔 (受け付け待ち・読み取り待ち)。
const POLL: Duration = Duration::from_millis(200);

fn log(msg: &str) {
    crate::logging::write_line("info", &format!("now-playing: {msg}"));
}

/// 動いている偽 Icecast サーバー。drop / [`IcecastServer::stop`] で止まる
/// (配信中の接続も [`POLL`] 以内に閉じる)。
pub struct IcecastServer {
    #[cfg_attr(not(test), allow(dead_code))]
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    sources: Arc<AtomicUsize>,
    join: Option<JoinHandle<()>>,
}

impl IcecastServer {
    /// `bind` (例 "127.0.0.1:8010"、ポート 0 なら空きポート) で待ち受けを始める。
    pub fn start(bind: &str, on_track: OnTrack) -> std::io::Result<IcecastServer> {
        let listener = TcpListener::bind(bind)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let sources = Arc::new(AtomicUsize::new(0));
        let (stop2, sources2) = (stop.clone(), sources.clone());
        let join = std::thread::Builder::new()
            .name("icecast-accept".into())
            .spawn(move || serve(listener, on_track, stop2, sources2))?;
        Ok(IcecastServer {
            addr,
            stop,
            sources,
            join: Some(join),
        })
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// いま接続中の配信元 (SOURCE / PUT) の数。
    pub fn source_count(&self) -> usize {
        self.sources.load(Ordering::Relaxed)
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for IcecastServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn serve(listener: TcpListener, on_track: OnTrack, stop: Arc<AtomicBool>, sources: Arc<AtomicUsize>) {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, peer)) => {
                // Windows では受け付けたソケットが nonblocking を引き継ぐので戻す。
                if stream.set_nonblocking(false).is_err() {
                    continue;
                }
                let (on_track, stop, sources) = (on_track.clone(), stop.clone(), sources.clone());
                let _ = std::thread::Builder::new().name("icecast-conn".into()).spawn(move || {
                    let peer = peer.to_string();
                    if let Err(e) = handle(stream, &peer, on_track, &stop, &sources) {
                        log(&format!("icecast: {peer}: {e}"));
                    }
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(POLL),
            Err(_) => std::thread::sleep(POLL),
        }
    }
}

fn handle(
    stream: TcpStream,
    peer: &str,
    on_track: OnTrack,
    stop: &AtomicBool,
    sources: &AtomicUsize,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut w = stream.try_clone()?;
    let mut r = BufReader::with_capacity(64 * 1024, stream);
    let Some(req) = read_head(&mut r)? else { return Ok(()) };
    match req.method.as_str() {
        "SOURCE" | "PUT" => {
            sources.fetch_add(1, Ordering::Relaxed);
            let res = source(req, r, w, peer, on_track, stop);
            sources.fetch_sub(1, Ordering::Relaxed);
            res
        }
        "GET" | "HEAD" => {
            match req.path.as_str() {
                "/admin/metadata" | "/admin/metadata.xsl" => {
                    if req.query_param("mode").as_deref() == Some("updinfo") {
                        let song = req.query_param("song").unwrap_or_default();
                        let mut info = TrackInfo::from_song(&song);
                        if let Some(t) = req.query_param("title") {
                            info.title = t;
                        }
                        if let Some(a) = req.query_param("artist") {
                            info.artist = a;
                        }
                        on_track(info, "updinfo");
                    }
                    let body = "<?xml version=\"1.0\"?>\n<iceresponse><message>Metadata update successful</message><return>1</return></iceresponse>\n";
                    write!(w, "HTTP/1.0 200 OK\r\nServer: Icecast 2.4.4\r\nContent-Type: text/xml\r\nContent-Length: {}\r\n\r\n{body}", body.len())?;
                }
                "/status-json.xsl" => {
                    let body = serde_json::json!({
                        "icestats": {
                            "host": "localhost",
                            "server_id": "Icecast 2.4.4 (crateforge)",
                        }
                    })
                    .to_string();
                    write!(w, "HTTP/1.0 200 OK\r\nServer: Icecast 2.4.4\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}", body.len())?;
                }
                _ => {
                    let body = "crateforge fake icecast\n";
                    write!(w, "HTTP/1.0 404 Not Found\r\nServer: Icecast 2.4.4\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}", body.len())?;
                }
            }
            w.flush()
        }
        _ => {
            write!(w, "HTTP/1.0 405 Method Not Allowed\r\nServer: Icecast 2.4.4\r\nContent-Length: 0\r\n\r\n")?;
            w.flush()
        }
    }
}

fn source(
    req: Request,
    r: BufReader<TcpStream>,
    mut w: TcpStream,
    peer: &str,
    on_track: OnTrack,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    let ua = req.header("user-agent").unwrap_or("-").to_string();
    let ct = req.header("content-type").unwrap_or("-").to_string();
    let chunked = req
        .header("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    if req
        .header("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
    {
        w.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    w.write_all(b"HTTP/1.0 200 OK\r\nServer: Icecast 2.4.4\r\n\r\n")?;
    w.flush()?;
    log(&format!(
        "icecast: source connected from {peer} ({} {} ua={ua} type={ct}{})",
        req.method,
        req.path,
        if chunked { " chunked" } else { "" }
    ));
    // 短い読み取りタイムアウトで停止フラグを見に行く。無音は MAX_IDLE まで待つ。
    r.get_ref().set_read_timeout(Some(POLL))?;
    let mut parser = OggParser::new();
    let mut buf = vec![0u8; 16 * 1024];
    let mut body: Box<dyn Read> = if chunked {
        Box::new(Chunked { r, left: 0, done: false })
    } else {
        Box::new(r)
    };
    let mut idle = Duration::ZERO;
    let res = loop {
        if stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        let n = match body.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                idle += POLL;
                if idle >= MAX_IDLE {
                    break Err(e);
                }
                continue;
            }
            Err(e) => break Err(e),
        };
        idle = Duration::ZERO;
        for tags in parser.push(&buf[..n]) {
            on_track(TrackInfo::from_tags(&tags), "ogg");
        }
    };
    log(&format!(
        "icecast: source {peer} disconnected ({} KB, {} pages, {} crc errors){}",
        parser.bytes / 1024,
        parser.pages,
        parser.crc_errors,
        res.as_ref().err().map(|e| format!(": {e}")).unwrap_or_default()
    ));
    Ok(())
}

/// Minimal HTTP chunked transfer decoder.
struct Chunked<R: BufRead> {
    r: R,
    left: usize,
    done: bool,
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.done {
            return Ok(0);
        }
        while self.left == 0 {
            let mut line = String::new();
            if self.r.read_line(&mut line)? == 0 {
                self.done = true;
                return Ok(0);
            }
            let l = line.trim();
            if l.is_empty() {
                continue; // CRLF after previous chunk
            }
            let size = usize::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16)
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad chunk size"))?;
            if size == 0 {
                self.done = true;
                return Ok(0);
            }
            self.left = size;
        }
        let n = out.len().min(self.left);
        let n = self.r.read(&mut out[..n])?;
        if n == 0 {
            self.done = true;
        }
        self.left -= n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn testdata(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/now_playing/testdata")
                .join(name),
        )
        .unwrap()
    }

    fn start() -> (IcecastServer, std::sync::mpsc::Receiver<(TrackInfo, &'static str)>) {
        let (tx, rx) = channel();
        let tx = std::sync::Mutex::new(tx);
        let srv = IcecastServer::start(
            "127.0.0.1:0",
            Arc::new(move |t, via| {
                let _ = tx.lock().unwrap().send((t, via));
            }),
        )
        .unwrap();
        (srv, rx)
    }

    #[test]
    fn chunked_decode() {
        let raw = b"4\r\nOggS\r\n3;ext\r\nabc\r\n0\r\n\r\n";
        let mut c = Chunked { r: BufReader::new(&raw[..]), left: 0, done: false };
        let mut s = Vec::new();
        c.read_to_end(&mut s).unwrap();
        assert_eq!(s, b"OggSabc");
    }

    #[test]
    fn end_to_end_source_and_updinfo() {
        let (srv, rx) = start();
        let addr = srv.local_addr();
        let data = testdata("chained.ogg");
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"SOURCE / HTTP/1.0\r\nAuthorization: Basic c291cmNlOmhhY2ttZQ==\r\nContent-Type: application/ogg\r\n\r\n").unwrap();
        let mut resp = [0u8; 12];
        s.read_exact(&mut resp).unwrap();
        assert_eq!(&resp, b"HTTP/1.0 200");
        s.write_all(&data).unwrap();
        drop(s);
        let mut titles = Vec::new();
        for _ in 0..2 {
            if let Ok((t, via)) = rx.recv_timeout(Duration::from_secs(5)) {
                assert_eq!(via, "ogg");
                titles.push(t.title);
            }
        }
        assert_eq!(titles, vec!["テスト曲 One", "Second Song"]);
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /admin/metadata?mode=updinfo&mount=/&song=A+-+B HTTP/1.0\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.0 200 OK"));
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok((t, "updinfo")) => assert_eq!((t.artist.as_str(), t.title.as_str()), ("A", "B")),
            _ => panic!("no updinfo"),
        }
        srv.stop();
    }

    /// PUT + chunked (Icecast 2.4 の新しい形式) も受ける。
    #[test]
    fn put_chunked() {
        let (srv, rx) = start();
        let mut s = TcpStream::connect(srv.local_addr()).unwrap();
        s.write_all(b"PUT /live HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nExpect: 100-continue\r\n\r\n").unwrap();
        let data = testdata("one.ogg");
        for c in data.chunks(700) {
            write!(s, "{:x}\r\n", c.len()).unwrap();
            s.write_all(c).unwrap();
            s.write_all(b"\r\n").unwrap();
        }
        s.write_all(b"0\r\n\r\n").unwrap();
        let (t, _) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(t.artist, "Karanabe");
    }

    /// 止めると、配信中の接続もすぐ閉じる (ポートを空ける)。
    #[test]
    fn stop_closes_live_sources() {
        let (srv, _rx) = start();
        let addr = srv.local_addr();
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"SOURCE / HTTP/1.0\r\n\r\n").unwrap();
        let mut resp = [0u8; 12];
        s.read_exact(&mut resp).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while srv.source_count() == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(srv.source_count(), 1);
        srv.stop();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut rest = Vec::new();
        // サーバー側が閉じれば EOF (0) かリセットで返る。タイムアウトなら閉じていない。
        let r = s.read_to_end(&mut rest);
        assert!(
            !matches!(&r, Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)),
            "source connection still open: {r:?}"
        );
        // 同じポートで再び待ち受けられる。
        let again = IcecastServer::start(&addr.to_string(), Arc::new(|_, _| {}));
        assert!(again.is_ok());
    }
}
