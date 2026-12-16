//! Minimal streaming Ogg page parser + packet reassembly that extracts
//! Vorbis / Opus comment headers. Audio packets are dropped immediately.
//!
//! Ported from the author's playing-song-viewer agent (`agent/src/ogg.rs`, MIT).
//! 変更点: ログ出力を crateforge の `logging::write_line` に差し替え、テストデータの場所を変えた。

use std::collections::HashMap;

const MAX_PACKET: usize = 16 * 1024 * 1024;
const MAX_BUF: usize = 1024 * 1024; // un-synced garbage limit
/// Logical streams tracked at once. Real broadcasts carry one (chained) stream;
/// the cap keeps a hostile sender from growing the map (each entry can buffer a packet).
const MAX_STREAMS: usize = 8;
/// Longest artist / title / album / genre kept (characters).
pub const MAX_FIELD_CHARS: usize = 512;

fn clamp_chars(s: &mut String) {
    if let Some((i, _)) = s.char_indices().nth(MAX_FIELD_CHARS) {
        s.truncate(i);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
}

impl TrackInfo {
    /// Build from comment tags (keys already lowercase).
    pub fn from_tags(tags: &[(String, String)]) -> TrackInfo {
        let get = |k: &str| {
            tags.iter()
                .filter(|(key, _)| key == k)
                .map(|(_, v)| v.trim())
                .find(|v| !v.is_empty())
                .unwrap_or("")
                .to_string()
        };
        let mut t = TrackInfo {
            title: get("title"),
            artist: get("artist"),
            album: get("album"),
            genre: get("genre"),
        };
        if t.artist.is_empty() {
            let alt = get("albumartist");
            if !alt.is_empty() {
                t.artist = alt;
            }
        }
        t.split_combined();
        t
    }

    /// "Artist - Title" (as used by updinfo song=) when artist is empty.
    pub fn from_song(song: &str) -> TrackInfo {
        let mut t = TrackInfo {
            title: song.trim().to_string(),
            ..Default::default()
        };
        t.split_combined();
        t
    }

    fn split_combined(&mut self) {
        if self.artist.is_empty() {
            if let Some((a, b)) = self.title.split_once(" - ") {
                let (a, b) = (a.trim().to_string(), b.trim().to_string());
                if !a.is_empty() && !b.is_empty() {
                    self.artist = a;
                    self.title = b;
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.title.is_empty() && self.artist.is_empty()
    }

    /// Truncate every field to [`MAX_FIELD_CHARS`] (the values come from the network).
    pub fn clamp(&mut self) {
        clamp_chars(&mut self.title);
        clamp_chars(&mut self.artist);
        clamp_chars(&mut self.album);
        clamp_chars(&mut self.genre);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Codec {
    Unknown,
    Vorbis,
    Opus,
}

struct StreamState {
    codec: Codec,
    packet: Vec<u8>,
    packet_no: u32,
    done: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageHeader {
    pub header_type: u8,
    pub granule: u64,
    pub serial: u32,
    pub page_seq: u32,
    pub crc: u32,
}

pub struct OggParser {
    buf: Vec<u8>,
    streams: HashMap<u32, StreamState>,
    pub pages: u64,
    pub crc_errors: u64,
    pub bytes: u64,
}

impl Default for OggParser {
    fn default() -> Self {
        Self::new()
    }
}

impl OggParser {
    pub fn new() -> Self {
        OggParser {
            buf: Vec::with_capacity(64 * 1024),
            streams: HashMap::new(),
            pages: 0,
            crc_errors: 0,
            bytes: 0,
        }
    }

    /// Feed bytes. Returns comment tag lists (lowercase keys) for every comment
    /// header completed in this chunk, in order.
    pub fn push(&mut self, data: &[u8]) -> Vec<Vec<(String, String)>> {
        self.bytes += data.len() as u64;
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        let mut pos = 0usize;
        loop {
            // sync to "OggS"
            let rest = &self.buf[pos..];
            let Some(off) = find(rest, b"OggS") else {
                // keep last 3 bytes (partial capture pattern)
                let keep = rest.len().min(3);
                pos = self.buf.len() - keep;
                break;
            };
            pos += off;
            let rest = &self.buf[pos..];
            if rest.len() < 27 {
                break;
            }
            if rest[4] != 0 {
                pos += 1; // false sync
                continue;
            }
            let nseg = rest[26] as usize;
            if rest.len() < 27 + nseg {
                break;
            }
            let seg_table = &rest[27..27 + nseg];
            let body_len: usize = seg_table.iter().map(|&b| b as usize).sum();
            let total = 27 + nseg + body_len;
            if rest.len() < total {
                break;
            }
            let page = &rest[..total];
            let hdr = PageHeader {
                header_type: page[5],
                granule: u64::from_le_bytes(page[6..14].try_into().unwrap()),
                serial: u32::from_le_bytes(page[14..18].try_into().unwrap()),
                page_seq: u32::from_le_bytes(page[18..22].try_into().unwrap()),
                crc: u32::from_le_bytes(page[22..26].try_into().unwrap()),
            };
            if page_crc(page) != hdr.crc {
                // Likely a false sync (or truncated page) if another capture
                // pattern lies inside the claimed page: resync one byte later.
                // Otherwise accept the page (CRC is not validated strictly).
                if find(&page[4..], b"OggS").is_some() {
                    self.crc_errors += 1;
                    pos += 1;
                    continue;
                }
                self.crc_errors += 1;
                if self.crc_errors <= 5 || self.crc_errors.is_multiple_of(1000) {
                    crate::logging::write_line(
                        "warn",
                        &format!(
                            "ogg: CRC mismatch serial={:08x} page={} (total {})",
                            hdr.serial, hdr.page_seq, self.crc_errors
                        ),
                    );
                }
            }
            self.pages += 1;
            let seg_table = seg_table.to_vec();
            let body_start = pos + 27 + nseg;
            let body = self.buf[body_start..body_start + body_len].to_vec();
            self.handle_page(&hdr, &seg_table, &body, &mut out);
            pos += total;
        }
        if pos > 0 {
            self.buf.drain(..pos);
        }
        if self.buf.len() > MAX_BUF + 65307 {
            // should never happen (max page ~65KB); protect memory anyway
            self.buf.clear();
        }
        out
    }

    fn handle_page(
        &mut self,
        hdr: &PageHeader,
        segs: &[u8],
        body: &[u8],
        out: &mut Vec<Vec<(String, String)>>,
    ) {
        let bos = hdr.header_type & 0x02 != 0;
        let eos = hdr.header_type & 0x04 != 0;
        let cont = hdr.header_type & 0x01 != 0;
        if bos {
            if !self.streams.contains_key(&hdr.serial) && self.streams.len() >= MAX_STREAMS {
                // too many streams: forget the finished ones, or all of them
                self.streams.retain(|_, s| !s.done);
                if self.streams.len() >= MAX_STREAMS {
                    self.streams.clear();
                }
            }
            self.streams.insert(
                hdr.serial,
                StreamState {
                    codec: Codec::Unknown,
                    packet: Vec::new(),
                    packet_no: 0,
                    done: false,
                },
            );
        }
        // No BOS seen for this serial (joined mid-stream, or evicted): we can't know the
        // packet numbering, so the page is ignored (and not tracked).
        let Some(st) = self.streams.get_mut(&hdr.serial) else {
            return;
        };
        if !st.done {
            if !cont && !st.packet.is_empty() {
                // lost continuation; drop partial packet
                st.packet.clear();
            }
            let mut off = 0usize;
            for &lace in segs {
                let l = lace as usize;
                st.packet.extend_from_slice(&body[off..off + l]);
                off += l;
                if st.packet.len() > MAX_PACKET {
                    st.done = true;
                    st.packet = Vec::new();
                    break;
                }
                if lace < 255 {
                    let pkt = std::mem::take(&mut st.packet);
                    match st.packet_no {
                        0 => {
                            st.codec = if pkt.starts_with(b"\x01vorbis") {
                                Codec::Vorbis
                            } else if pkt.starts_with(b"OpusHead") {
                                Codec::Opus
                            } else {
                                Codec::Unknown
                            };
                            if st.codec == Codec::Unknown {
                                st.done = true;
                            }
                        }
                        1 => {
                            let tags = match st.codec {
                                Codec::Vorbis if pkt.starts_with(b"\x03vorbis") => {
                                    parse_comments(&pkt[7..])
                                }
                                Codec::Opus if pkt.starts_with(b"OpusTags") => {
                                    parse_comments(&pkt[8..])
                                }
                                _ => None,
                            };
                            if let Some(t) = tags {
                                out.push(t);
                            }
                            st.done = true;
                        }
                        _ => st.done = true,
                    }
                    st.packet_no += 1;
                    if st.done {
                        st.packet = Vec::new();
                        break;
                    }
                }
            }
        }
        if eos {
            self.streams.remove(&hdr.serial);
        }
    }
}

/// Parse a Vorbis comment block (after the "\x03vorbis"/"OpusTags" magic).
pub fn parse_comments(d: &[u8]) -> Option<Vec<(String, String)>> {
    let mut p = 0usize;
    let rd_u32 = |p: &mut usize| -> Option<u32> {
        let v = u32::from_le_bytes(d.get(*p..*p + 4)?.try_into().ok()?);
        *p += 4;
        Some(v)
    };
    let vlen = rd_u32(&mut p)? as usize;
    d.get(p..p.checked_add(vlen)?)?;
    p += vlen;
    let n = rd_u32(&mut p)?;
    let mut tags = Vec::new();
    for _ in 0..n.min(10_000) {
        let Some(len) = rd_u32(&mut p) else { break };
        let len = len as usize;
        let Some(raw) = p.checked_add(len).and_then(|e| d.get(p..e)) else {
            break;
        };
        p += len;
        let s = String::from_utf8_lossy(raw);
        if let Some((k, v)) = s.split_once('=') {
            tags.push((k.trim().to_ascii_lowercase(), v.to_string()));
        }
    }
    Some(tags)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

static CRC_TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();

fn crc_table() -> &'static [u32; 256] {
    CRC_TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut r = (i as u32) << 24;
            for _ in 0..8 {
                r = if r & 0x8000_0000 != 0 {
                    (r << 1) ^ 0x04c1_1db7
                } else {
                    r << 1
                };
            }
            *e = r;
        }
        t
    })
}

/// Ogg CRC32 of a full page with the CRC field treated as zero.
pub fn page_crc(page: &[u8]) -> u32 {
    let t = crc_table();
    let mut crc = 0u32;
    for (i, &b) in page.iter().enumerate() {
        let b = if (22..26).contains(&i) { 0 } else { b };
        crc = (crc << 8) ^ t[(((crc >> 24) as u8) ^ b) as usize];
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(name: &str) -> Vec<u8> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/now_playing/testdata")
            .join(name);
        std::fs::read(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
    }

    fn all_tags(bytes: &[u8], chunk: usize) -> (Vec<TrackInfo>, OggParser) {
        let mut p = OggParser::new();
        let mut out = Vec::new();
        for c in bytes.chunks(chunk) {
            for t in p.push(c) {
                out.push(TrackInfo::from_tags(&t));
            }
        }
        (out, p)
    }

    #[test]
    fn single_vorbis_file() {
        let b = data("one.ogg");
        for chunk in [1usize, 7, 100, 4096, 1 << 20] {
            let (t, p) = all_tags(&b, chunk);
            assert_eq!(p.crc_errors, 0);
            assert_eq!(t.len(), 1, "chunk {chunk}");
            assert_eq!(t[0].title, "テスト曲 One");
            assert_eq!(t[0].artist, "Karanabe");
            assert_eq!(t[0].album, "Album=X");
        }
    }

    #[test]
    fn chained_vorbis_and_garbage() {
        let mut b = b"garbage before OggS-ish".to_vec();
        b.extend(data("chained.ogg"));
        let (t, _) = all_tags(&b, 333);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].title, "テスト曲 One");
        assert_eq!(t[1].title, "Second Song");
        assert_eq!(t[1].artist, "Other Artist");
    }

    #[test]
    fn opus_tags() {
        let (t, _) = all_tags(&data("opus.ogg"), 500);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].title, "Opus Title");
        assert_eq!(t[0].artist, "Opus Artist");
    }

    #[test]
    fn big_comment_spanning_pages() {
        // comment header with a huge tag spans multiple pages
        let (t, _) = all_tags(&data("bigcomment.ogg"), 1000);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].title, "Big");
    }

    #[test]
    fn crc_mismatch_still_parses() {
        let mut b = data("one.ogg");
        // corrupt a byte inside the first page's body (vendor area), CRC now wrong
        b[40] ^= 0xff;
        let (t, p) = all_tags(&b, 4096);
        assert!(p.crc_errors >= 1);
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn false_sync_resyncs() {
        // a bogus "OggS" header claiming a long body that swallows the real pages
        let mut b = b"OggS\x00\x02".to_vec();
        b.extend_from_slice(&[0u8; 20]); // granule/serial/seq/crc
        b.push(4); // 4 segments
        b.extend_from_slice(&[255, 255, 255, 255]);
        b.extend(data("one.ogg"));
        b.extend(vec![0u8; 2000]);
        let (t, p) = all_tags(&b, 512);
        assert!(p.crc_errors >= 1);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].title, "テスト曲 One");
    }

    /// One page holding one small packet.
    fn page(header_type: u8, serial: u32, body: &[u8]) -> Vec<u8> {
        let mut b = b"OggS\x00".to_vec();
        b.push(header_type);
        b.extend_from_slice(&[0u8; 8]);
        b.extend_from_slice(&serial.to_le_bytes());
        b.extend_from_slice(&[0u8; 8]); // seq + crc (not validated strictly)
        b.push(1);
        b.push(body.len() as u8);
        b.extend_from_slice(body);
        b
    }

    #[test]
    fn stream_count_is_bounded() {
        let mut p = OggParser::new();
        for serial in 0..1000u32 {
            // BOS pages of streams that never end, then pages of serials never announced
            p.push(&page(0x02, serial, b"\x01vorbis-head"));
            p.push(&page(0x00, 100_000 + serial, b"audio"));
            assert!(p.streams.len() <= MAX_STREAMS);
        }
        assert_eq!(p.pages, 2000);
        // a real stream still parses afterwards
        let tags = p.push(&data("one.ogg"));
        assert_eq!(tags.len(), 1);
        assert_eq!(TrackInfo::from_tags(&tags[0]).title, "テスト曲 One");
    }

    #[test]
    fn clamp_truncates_on_char_boundary() {
        let mut t = TrackInfo {
            title: "あ".repeat(MAX_FIELD_CHARS + 10),
            artist: "a".repeat(10_000),
            ..Default::default()
        };
        t.clamp();
        assert_eq!(t.title.chars().count(), MAX_FIELD_CHARS);
        assert_eq!(t.artist.len(), MAX_FIELD_CHARS);
        let mut short = TrackInfo::from_song("A - B");
        short.clamp();
        assert_eq!((short.artist.as_str(), short.title.as_str()), ("A", "B"));
    }

    #[test]
    fn combined_song() {
        let t = TrackInfo::from_song("Karanabe - ハッピー - ジャム");
        assert_eq!(t.artist, "Karanabe");
        assert_eq!(t.title, "ハッピー - ジャム");
        let t = TrackInfo::from_tags(&[("title".into(), "A - B".into())]);
        assert_eq!((t.artist.as_str(), t.title.as_str()), ("A", "B"));
        let t = TrackInfo::from_tags(&[
            ("title".into(), "A - B".into()),
            ("artist".into(), "Z".into()),
        ]);
        assert_eq!(t.title, "A - B");
    }
}
