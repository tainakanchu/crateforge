//! Tiny HTTP request-head parsing for the fake Icecast server.
//!
//! Ported from the author's playing-song-viewer agent (`agent/src/httpreq.rs`, MIT).

use std::io::BufRead;

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn query_param(&self, key: &str) -> Option<String> {
        self.query.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (url_decode(k) == key).then(|| url_decode(v))
        })
    }
}

/// Read request line + headers (up to the blank line). Max 32KB.
pub fn read_head<R: BufRead>(r: &mut R) -> std::io::Result<Option<Request>> {
    // bound the header read: read_until can't run away on a line without '\n'
    let mut r = std::io::Read::take(&mut *r, 32 * 1024 + 1);
    let r = &mut r;
    let mut lines: Vec<String> = Vec::new();
    let mut total = 0usize;
    loop {
        let mut line = Vec::new();
        let n = r.read_until(b'\n', &mut line)?;
        if n == 0 {
            if total > 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "incomplete/oversized header",
                ));
            }
            return Ok(None);
        }
        total += n;
        if total > 32 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "header too large",
            ));
        }
        let s = String::from_utf8_lossy(&line)
            .trim_end_matches(['\r', '\n'])
            .to_string();
        if s.is_empty() {
            if lines.is_empty() {
                continue; // tolerate leading CRLF
            }
            break;
        }
        lines.push(s);
    }
    let mut first = lines[0].split_whitespace();
    let method = first.next().unwrap_or("").to_ascii_uppercase();
    let target = first.next().unwrap_or("/").to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target, String::new()),
    };
    let headers = lines[1..]
        .iter()
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        })
        .collect();
    Ok(Some(Request {
        method,
        path: url_decode_path(&path),
        query,
        headers,
    }))
}

fn hexval(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode(s: &str, plus_space: bool) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' if plus_space => out.push(b' '),
            b'%' if i + 2 < b.len() => match (hexval(b[i + 1]), hexval(b[i + 2])) {
                (Some(h), Some(l)) => {
                    out.push(h * 16 + l);
                    i += 2;
                }
                _ => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Query-string decoding (+ = space).
pub fn url_decode(s: &str) -> String {
    decode(s, true)
}

pub fn url_decode_path(s: &str) -> String {
    decode(s, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_head() {
        let raw = b"GET /admin/metadata?mode=updinfo&song=Karanabe+-+%E3%83%86%E3%82%B9%E3%83%88&mount=%2F HTTP/1.0\r\nAuthorization: Basic eA==\r\n\r\nBODY";
        let mut r = std::io::BufReader::new(&raw[..]);
        let req = read_head(&mut r).unwrap().unwrap();
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, "/admin/metadata");
        assert_eq!(req.query_param("song").unwrap(), "Karanabe - テスト");
        assert_eq!(req.query_param("mount").unwrap(), "/");
        assert_eq!(req.header("authorization"), Some("Basic eA=="));
        let mut rest = String::new();
        std::io::Read::read_to_string(&mut r, &mut rest).unwrap();
        assert_eq!(rest, "BODY");
        assert_eq!(url_decode("100%"), "100%");
        assert_eq!(url_decode("%4"), "%4");
    }
}
