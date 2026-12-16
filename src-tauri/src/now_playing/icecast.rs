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
/// 同時に扱う接続 (スレッド) の上限。DJ ソフトは配信 1 本 + ときどきメタデータ更新だけなので
/// これで足りる。超えたぶんはすぐ閉じる。
const MAX_CONNS: usize = 16;
/// chunked のサイズ行 ("1f40;ext\r\n") の長さの上限。
const MAX_CHUNK_LINE: usize = 1024;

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

/// 接続スレッドの数を数える (drop で 1 つ減らす)。
struct ConnSlot(Arc<AtomicUsize>);

impl ConnSlot {
    /// 空きがあれば 1 つ取る。受け付けスレッドだけが呼ぶ (増やすのは 1 スレッドだけ)。
    fn take(conns: &Arc<AtomicUsize>) -> Option<ConnSlot> {
        if conns.load(Ordering::Relaxed) >= MAX_CONNS {
            return None;
        }
        conns.fetch_add(1, Ordering::Relaxed);
        Some(ConnSlot(conns.clone()))
    }
}

impl Drop for ConnSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Web ページ (ブラウザの fetch / img / form) から来たリクエストか。DJ ソフトは `Origin` も
/// `Sec-Fetch-Site` も送らない。ブラウザは 127.0.0.1 宛てに `Sec-Fetch-Site` を必ず付けるので、
/// 開いているページが「今の曲」を偽装するのを防げる (アドレスバーへの直接入力は "none")。
fn from_web_page(req: &Request) -> bool {
    req.header("origin").is_some()
        || req
            .header("sec-fetch-site")
            .is_some_and(|v| !v.eq_ignore_ascii_case("none"))
}

fn serve(
    listener: TcpListener,
    on_track: OnTrack,
    stop: Arc<AtomicBool>,
    sources: Arc<AtomicUsize>,
) {
    let conns = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, peer)) => {
                // 上限を超えた接続は閉じる (stream を drop)。
                let Some(slot) = ConnSlot::take(&conns) else {
                    continue;
                };
                // Windows では受け付けたソケットが nonblocking を引き継ぐので戻す。
                if stream.set_nonblocking(false).is_err() {
                    continue;
                }
                let (on_track, stop, sources) = (on_track.clone(), stop.clone(), sources.clone());
                let _ = std::thread::Builder::new()
                    .name("icecast-conn".into())
                    .spawn(move || {
                        let _slot = slot;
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
    let Some(req) = read_head(&mut r)? else {
        return Ok(());
    };
    if from_web_page(&req) {
        log(&format!(
            "icecast: {peer}: rejected a request from a web page ({} {})",
            req.method, req.path
        ));
        write!(
            w,
            "HTTP/1.0 403 Forbidden\r\nServer: Icecast 2.4.4\r\nContent-Length: 0\r\n\r\n"
        )?;
        return w.flush();
    }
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
        Box::new(Chunked::new(r))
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
        res.as_ref()
            .err()
            .map(|e| format!(": {e}"))
            .unwrap_or_default()
    ));
    Ok(())
}

/// Minimal HTTP chunked transfer decoder.
struct Chunked<R: BufRead> {
    r: R,
    left: usize,
    done: bool,
    /// 読みかけのサイズ行。読み取りがタイムアウトしても捨てず、次の read で続きを足す。
    line: Vec<u8>,
}

impl<R: BufRead> Chunked<R> {
    fn new(r: R) -> Self {
        Chunked {
            r,
            left: 0,
            done: false,
            line: Vec::new(),
        }
    }

    /// 1 行読む (前後の空白を除く)。EOF なら `None`。エラー (タイムアウトなど) で戻っても
    /// 読んだぶんは `self.line` に残る。
    fn read_line(&mut self) -> std::io::Result<Option<String>> {
        loop {
            let avail = self.r.fill_buf()?;
            if avail.is_empty() {
                return Ok(None);
            }
            let (take, complete) = match avail.iter().position(|&b| b == b'\n') {
                Some(i) => (i + 1, true),
                None => (avail.len(), false),
            };
            if self.line.len() + take > MAX_CHUNK_LINE {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "chunk size line too long",
                ));
            }
            self.line.extend_from_slice(&avail[..take]);
            self.r.consume(take);
            if complete {
                let line = String::from_utf8_lossy(&self.line).trim().to_string();
                self.line.clear();
                return Ok(Some(line));
            }
        }
    }
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.done {
            return Ok(0);
        }
        while self.left == 0 {
            let Some(line) = self.read_line()? else {
                self.done = true;
                return Ok(0);
            };
            let l = line.as_str();
            if l.is_empty() {
                continue; // CRLF after previous chunk
            }
            let size = usize::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16)
                .map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "bad chunk size")
                })?;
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

    fn start() -> (
        IcecastServer,
        std::sync::mpsc::Receiver<(TrackInfo, &'static str)>,
    ) {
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
        let mut c = Chunked::new(BufReader::new(&raw[..]));
        let mut s = Vec::new();
        c.read_to_end(&mut s).unwrap();
        assert_eq!(s, b"OggSabc");
    }

    /// 少しずつ返し、合間に「まだ来ていない」(読み取りタイムアウト) を挟む入力。
    struct Stutter(std::collections::VecDeque<Option<Vec<u8>>>);

    impl Read for Stutter {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            match self.0.pop_front() {
                None => Ok(0),
                Some(None) => Err(std::io::ErrorKind::WouldBlock.into()),
                Some(Some(d)) => {
                    out[..d.len()].copy_from_slice(&d);
                    Ok(d.len())
                }
            }
        }
    }

    /// サイズ行の途中で読み取りがタイムアウトしても、続きから読める。
    #[test]
    fn chunked_survives_timeout_inside_size_line() {
        let parts: Vec<Option<Vec<u8>>> = vec![
            Some(b"1".to_vec()),
            None,
            Some(b"0\r".to_vec()),
            None,
            Some(b"\n0123456789abcdef\r".to_vec()),
            None,
            Some(b"\n3\r\nxyz\r\n0\r\n\r\n".to_vec()),
        ];
        let mut c = Chunked::new(BufReader::new(Stutter(parts.into())));
        let mut got = Vec::new();
        let mut buf = [0u8; 64];
        let mut timeouts = 0;
        loop {
            match c.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => timeouts += 1,
                Err(e) => panic!("{e}"),
            }
        }
        assert_eq!(got, b"0123456789abcdefxyz");
        assert_eq!(timeouts, 3);
    }

    #[test]
    fn chunked_size_line_is_capped() {
        let raw = vec![b'f'; MAX_CHUNK_LINE * 4];
        let mut c = Chunked::new(BufReader::new(&raw[..]));
        let e = c.read(&mut [0u8; 16]).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
    }

    fn request(addr: SocketAddr, head: &str) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(head.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    /// Web ページからのリクエスト (Origin / Sec-Fetch-Site 付き) は 403、曲は通知しない。
    #[test]
    fn rejects_requests_from_web_pages() {
        let (srv, rx) = start();
        let addr = srv.local_addr();
        let get =
            "GET /admin/metadata?mode=updinfo&song=Evil+-+Song HTTP/1.1\r\nHost: 127.0.0.1\r\n";
        for extra in [
            "Sec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: no-cors\r\n",
            "sec-fetch-site: same-origin\r\n",
            "Origin: https://example.com\r\n",
            "Origin: null\r\n",
        ] {
            let out = request(addr, &format!("{get}{extra}\r\n"));
            assert!(out.starts_with("HTTP/1.0 403"), "{extra}: {out}");
        }
        let out = request(addr, "PUT /live HTTP/1.1\r\nOrigin: https://example.com\r\nContent-Type: application/ogg\r\n\r\n");
        assert!(out.starts_with("HTTP/1.0 403"), "{out}");
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        // アドレスバーへの直接入力 (Sec-Fetch-Site: none) と DJ ソフト (どちらも無し) は通す。
        let out = request(addr, &format!("{get}Sec-Fetch-Site: none\r\n\r\n"));
        assert!(out.starts_with("HTTP/1.0 200"), "{out}");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap().0.title,
            "Song"
        );
        srv.stop();
    }

    /// 接続の数には上限がある。空けばまた受け付ける。
    #[test]
    fn connection_count_is_capped() {
        let (srv, _rx) = start();
        let addr = srv.local_addr();
        // 何も送らない接続で枠を埋める (ヘッダ待ちで 30 秒まで居座る)。
        let mut idle: Vec<TcpStream> = (0..MAX_CONNS)
            .map(|_| TcpStream::connect(addr).unwrap())
            .collect();
        let t0 = std::time::Instant::now();
        let deadline = t0 + Duration::from_secs(10);
        let (mut refused, mut tries, mut last) = (false, 0, String::new());
        while !refused && std::time::Instant::now() < deadline {
            // 枠が埋まっていれば応答なしで閉じられる。
            last = request(addr, "GET /status-json.xsl HTTP/1.0\r\n\r\n");
            refused = last.is_empty();
            tries += 1;
            if !refused {
                // まだ空きがある (居座る接続がサーバー側で落ちた場合も含む): もう 1 本足す。
                idle.push(TcpStream::connect(addr).unwrap());
            }
        }
        assert!(
            refused,
            "connection over the cap was served: tries={tries} elapsed={:?} last={last:?}",
            t0.elapsed()
        );
        drop(idle);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut served = false;
        while !served && std::time::Instant::now() < deadline {
            served =
                request(addr, "GET /status-json.xsl HTTP/1.0\r\n\r\n").starts_with("HTTP/1.0 200");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(served, "no slot freed after idle connections closed");
        srv.stop();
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
        s.write_all(b"GET /admin/metadata?mode=updinfo&mount=/&song=A+-+B HTTP/1.0\r\n\r\n")
            .unwrap();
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
