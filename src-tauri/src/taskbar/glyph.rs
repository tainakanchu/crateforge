//! ボタンの絵柄を描く (OS の API に触れない純粋な関数)。
//!
//! 画像ファイルを DPI とテーマごとに持つ代わりに、必要な大きさと色でその都度描く。

/// ボタンの絵柄。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Previous,
    Play,
    Pause,
    Next,
}

/// 1 ピクセルを縦横この数に分けて、図形に入る割合を不透明度にする (アンチエイリアス)。
const SAMPLES: u32 = 8;

/// 縦棒 (0〜1 の座標)。にじまないよう、描くときに端をピクセルの境目に合わせる。
struct Bar {
    x0: f32,
    x1: f32,
}

const BAR_TOP: f32 = 0.1875;
const BAR_BOTTOM: f32 = 0.8125;

/// 右向きの三角 (0〜1 の座標)。`x0` が左の辺、`x1` が右の頂点。
struct Triangle {
    x0: f32,
    x1: f32,
    half_height: f32,
}

impl Triangle {
    fn contains(&self, x: f32, y: f32) -> bool {
        let t = (x - self.x0) / (self.x1 - self.x0);
        (0.0..=1.0).contains(&t) && (y - 0.5).abs() <= self.half_height * (1.0 - t)
    }
}

/// 絵柄を `size` × `size` の BGRA (上の行から、乗算済みでないアルファ) で描く。
pub fn render(glyph: Glyph, size: u32, [r, g, b]: [u8; 3]) -> Vec<u8> {
    // 「前の曲」は「次の曲」の左右を反転したもの。
    let mirrored = glyph == Glyph::Previous;
    let (bars, triangle): (&[Bar], Option<Triangle>) = match glyph {
        Glyph::Play => (
            &[],
            Some(Triangle {
                x0: 0.25,
                x1: 0.875,
                half_height: 0.375,
            }),
        ),
        Glyph::Pause => (
            &[
                Bar {
                    x0: 0.25,
                    x1: 0.4375,
                },
                Bar {
                    x0: 0.5625,
                    x1: 0.75,
                },
            ],
            None,
        ),
        Glyph::Next | Glyph::Previous => (
            &[Bar {
                x0: 0.6875,
                x1: 0.8125,
            }],
            Some(Triangle {
                x0: 0.1875,
                x1: 0.6875,
                half_height: 0.3125,
            }),
        ),
    };

    let scale = size as f32;
    let snap = |v: f32| (v * scale).round() / scale;
    let (top, bottom) = (snap(BAR_TOP), snap(BAR_BOTTOM));
    let inside = |x: f32, y: f32| {
        let x = if mirrored { 1.0 - x } else { x };
        let in_bar = (top..bottom).contains(&y)
            && bars.iter().any(|b| (snap(b.x0)..snap(b.x1)).contains(&x));
        in_bar || triangle.as_ref().is_some_and(|t| t.contains(x, y))
    };

    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let mut hits = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let at =
                        |p: u32, s: u32| (p as f32 + (s as f32 + 0.5) / SAMPLES as f32) / scale;
                    hits += u32::from(inside(at(px, sx), at(py, sy)));
                }
            }
            let alpha = hits * 255 / (SAMPLES * SAMPLES);
            out.extend_from_slice(&[b, g, r, alpha as u8]);
        }
    }
    out
}

/// アイコンの AND マスク (1 ピクセル 1 ビット、行は 16 ビット単位)。アルファを使わずに描かれる
/// ときのため、透明なところを 1 にする。
pub fn and_mask(bgra: &[u8], size: u32) -> Vec<u8> {
    let stride = size.div_ceil(16) as usize * 2;
    let mut mask = vec![0u8; stride * size as usize];
    for (i, alpha) in bgra.iter().skip(3).step_by(4).enumerate() {
        let (x, y) = (i % size as usize, i / size as usize);
        if *alpha < 128 {
            mask[y * stride + x / 8] |= 0x80 >> (x % 8);
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Glyph; 4] = [Glyph::Previous, Glyph::Play, Glyph::Pause, Glyph::Next];

    fn alpha(img: &[u8], size: u32, x: u32, y: u32) -> u8 {
        img[((y * size + x) * 4 + 3) as usize]
    }

    fn alphas(img: &[u8]) -> impl Iterator<Item = u8> + '_ {
        img.iter().skip(3).step_by(4).copied()
    }

    #[test]
    fn renders_requested_size_and_color() {
        for size in [16, 20, 24, 32, 48] {
            for glyph in ALL {
                let img = render(glyph, size, [1, 2, 3]);
                assert_eq!(img.len(), (size * size * 4) as usize);
                // 色は BGR の順で、透明なところも同じ色 (縁が黒ずまないように)。
                for (i, v) in img.iter().enumerate().filter(|(i, _)| i % 4 != 3) {
                    assert_eq!(usize::from(*v), 3 - i % 4);
                }
                // 塗りつぶしと透明の両方があり、四隅は透明。
                assert!(alphas(&img).any(|a| a == 255));
                let e = size - 1;
                for (x, y) in [(0, 0), (e, 0), (0, e), (e, e)] {
                    assert_eq!(alpha(&img, size, x, y), 0);
                }
            }
        }
    }

    #[test]
    fn previous_mirrors_next() {
        for size in [16, 20, 32] {
            let (prev, next) = (
                render(Glyph::Previous, size, [0; 3]),
                render(Glyph::Next, size, [0; 3]),
            );
            for y in 0..size {
                for x in 0..size {
                    let (a, b) = (
                        alpha(&prev, size, x, y),
                        alpha(&next, size, size - 1 - x, y),
                    );
                    // 反転の計算の丸めで、縁の 1 サンプル分までは違ってよい。
                    assert!(
                        a.abs_diff(b) <= 4 * SAMPLES as u8,
                        "{size} {x},{y}: {a} {b}"
                    );
                }
            }
        }
    }

    #[test]
    fn slanted_edges_are_antialiased_and_pause_is_crisp() {
        let partial = |g| alphas(&render(g, 20, [0; 3])).any(|a| a != 0 && a != 255);
        assert!(partial(Glyph::Play));
        assert!(!partial(Glyph::Pause));
    }

    #[test]
    fn mask_marks_transparent_pixels() {
        // 幅 20 の行は 32 ビット (4 バイト)。
        let size = 20;
        let img = render(Glyph::Pause, size, [0; 3]);
        let mask = and_mask(&img, size);
        assert_eq!(mask.len(), 4 * size as usize);
        for y in 0..size {
            for x in 0..size {
                let bit = mask[(y * 4 + x / 8) as usize] >> (7 - x % 8) & 1;
                assert_eq!(bit == 1, alpha(&img, size, x, y) == 0);
            }
        }
    }
}
