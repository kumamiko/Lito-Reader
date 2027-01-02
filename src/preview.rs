//! Scale a cached opaque BGRA image only over the visible part of its destination.
//! Interpolate scanlines separately so enlargement can reuse both source rows.
use crate::raster::Raster;
use crate::view::Box2;

// Pixel centres in fixed point with eight fractional bits, extending the edge pixels.
fn sample(i: i32, src: usize, dest: i32) -> usize {
    let value = (2 * i as i64 + 1) * src as i64 * 128 / dest as i64 - 128;
    value.clamp(0, (src as i64 - 1) * 256) as usize
}
// Resolve each pair of output pixels once per tile. Each load below reads
// two adjacent source pixels, so at the right edge use the last pair with
// weight 256 instead of reading a pixel past the end of the scanline.
#[cfg(target_arch = "x86_64")]
struct Pair {
    offsets: [usize; 2],
    weights: [i16; 8],
}
struct Columns {
    scalar: Vec<usize>,
    #[cfg(target_arch = "x86_64")]
    pairs: Vec<Pair>,
}
impl Columns {
    fn new(clip: Box2, dest: Box2, sw: usize) -> Self {
        let positions = (clip.x..clip.right()).map(|x| sample(x - dest.x, sw, dest.w));
        #[cfg(target_arch = "x86_64")]
        let mut positions = positions;
        #[cfg(target_arch = "x86_64")]
        let pairs = if sw > 1 {
            let n = positions.len() / 2;
            let mut pairs = Vec::with_capacity(n);
            for _ in 0..n {
                let [x, y] = [positions.next().unwrap(), positions.next().unwrap()];
                let offsets = [x, y].map(|p| (p >> 8).min(sw - 2));
                let a = (x - offsets[0] * 256) as i16;
                let b = (y - offsets[1] * 256) as i16;
                pairs.push(Pair {
                    offsets,
                    weights: [a, a, a, a, b, b, b, b],
                });
            }
            pairs
        } else {
            vec![]
        };
        Self {
            scalar: positions.collect(),
            #[cfg(target_arch = "x86_64")]
            pairs,
        }
    }
}
fn horizontal(src: &[[u8; 4]], cols: &Columns, dst: &mut [u8]) {
    #[cfg(target_arch = "x86_64")]
    let dst = {
        use std::arch::x86_64::*;
        let (blocks, tail) = dst.split_at_mut(cols.pairs.len() * 8);
        // SAFETY: SSE2 is baseline on x86-64. The checked source slices
        // contain two complete BGRA pixels, weights occupy 16 bytes and
        // each destination is exactly 8 bytes. Loads may be unaligned.
        unsafe {
            let zero = _mm_setzero_si128();
            let round = _mm_set1_epi16(128);
            for (out, pair) in blocks.as_chunks_mut::<8>().0.iter_mut().zip(&cols.pairs) {
                let [i, j] = pair.offsets;
                let p = _mm_loadl_epi64(src[i..i + 2].as_ptr().cast());
                let q = _mm_loadl_epi64(src[j..j + 2].as_ptr().cast());
                let both = _mm_unpacklo_epi32(p, q);
                let a = _mm_unpacklo_epi8(both, zero);
                let b = _mm_unpackhi_epi8(both, zero);
                let w = _mm_loadu_si128(pair.weights.as_ptr().cast());
                let delta = _mm_mullo_epi16(_mm_sub_epi16(b, a), w);
                let sum = _mm_add_epi16(_mm_slli_epi16::<8>(a), delta);
                let result = _mm_srli_epi16::<8>(_mm_add_epi16(sum, round));
                _mm_storel_epi64(out.as_mut_ptr().cast(), _mm_packus_epi16(result, zero));
            }
        }
        tail
    };
    // Expand BGRA to four 16-bit lanes before weighting. Each sum fits in a lane.
    const MASK: u64 = 0x00ff00ff00ff00ff;
    let expand = |p: [u8; 4]| {
        let v = u64::from(u32::from_le_bytes(p));
        (v | (v << 24)) & MASK
    };
    for (pixel, &x) in dst.as_chunks_mut::<4>().0.iter_mut().zip(&cols.scalar) {
        let i = x >> 8;
        let w = (x & 255) as u64;
        let a = expand(src[i]);
        let b = expand(src[(i + 1).min(src.len() - 1)]);
        let mixed = ((a * (256 - w) + b * w + 0x0080008000800080) >> 8) & MASK;
        *pixel = ((mixed | (mixed >> 24)) as u32).to_le_bytes();
    }
}
pub fn blit(buf: &mut [u8], stride: usize, dest: Box2, viewport: Box2, img: &Raster) {
    let clip = dest.intersect(viewport);
    if clip.w <= 0 || clip.h <= 0 {
        return;
    }
    let (sw, sh) = (img.width() as usize, img.height() as usize);
    let src = img.pixels().as_chunks::<4>().0;
    let cols = Columns::new(clip, dest, sw);
    let row = |y| &src[y * sw..(y + 1) * sw];
    let n = clip.w as usize * 4;
    let (mut top, mut bottom) = (vec![0; n], vec![0; n]);
    let mut last = None;
    for y in clip.y..clip.bottom() {
        let sy = sample(y - dest.y, sh, dest.h);
        let first = sy >> 8;
        if last != Some(first) {
            if first > 0 && last == Some(first - 1) {
                std::mem::swap(&mut top, &mut bottom);
            } else {
                horizontal(row(first), &cols, &mut top);
            }
            let next = row((first + 1).min(sh - 1));
            if next == row(first) {
                bottom.copy_from_slice(&top);
            } else {
                horizontal(next, &cols, &mut bottom);
            }
            last = Some(first);
        }
        let offset = (y as usize * stride + clip.x as usize) * 4;
        let target = &mut buf[offset..offset + n];
        let f = (sy & 255) as u16;
        vertical(target, &top, &bottom, f);
    }
}
fn vertical(out: &mut [u8], top: &[u8], bottom: &[u8], f: u16) {
    #[cfg(target_arch = "x86_64")]
    let (out, top, bottom) = {
        use std::arch::x86_64::*;
        let (blocks, extra) = out.as_chunks_mut::<16>();
        let (above, tx) = top.as_chunks::<16>();
        let (below, bx) = bottom.as_chunks::<16>();
        // SAFETY: SSE2 is baseline on x86-64. Each unaligned load and store
        // operates on one complete 16-byte array. The slices never alias.
        unsafe {
            let w = _mm_set1_epi16(f as i16);
            let zero = _mm_setzero_si128();
            let mix = |a, b| {
                let delta = _mm_mullo_epi16(_mm_sub_epi16(b, a), w);
                let sum = _mm_add_epi16(_mm_slli_epi16::<8>(a), delta);
                _mm_srli_epi16::<8>(_mm_add_epi16(sum, _mm_set1_epi16(128)))
            };
            for ((dest, a), b) in blocks.iter_mut().zip(above).zip(below) {
                let a = _mm_loadu_si128(a.as_ptr().cast());
                let b = _mm_loadu_si128(b.as_ptr().cast());
                let lo = mix(_mm_unpacklo_epi8(a, zero), _mm_unpacklo_epi8(b, zero));
                let hi = mix(_mm_unpackhi_epi8(a, zero), _mm_unpackhi_epi8(b, zero));
                _mm_storeu_si128(dest.as_mut_ptr().cast(), _mm_packus_epi16(lo, hi));
            }
        }
        (extra, tx, bx)
    };
    for ((dst, &a), &b) in out.iter_mut().zip(top).zip(bottom) {
        *dst = ((u16::from(a) * (256 - f) + u16::from(b) * f + 128) >> 8) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipped_scaling_matches_reference_for_every_channel() {
        use crate::view::bx;
        let mix =
            |a: u8, b: u8, w: usize| ((a as usize * (256 - w) + b as usize * w + 128) >> 8) as u8;
        for (sw, sh) in [(1, 1), (1, 23), (2, 3), (17, 11), (1024, 15)] {
            let mut image = Raster::new(sw as u16, sh as u16);
            for (i, v) in image.pixels_mut().iter_mut().enumerate() {
                *v = ((i * 67 + i / 11 + 23) % 256) as u8;
            }
            let src = image.pixels();
            for (w, h) in [(1, 17), (2, 2), (7, 16), (32, 15), (77, 39), (1031, 12)] {
                let stride = w as usize + 7;
                let dest = bx(2, 2, w, h);
                for clip in [dest, bx(3, 1, w - 1, h), bx(1, 4, w + 2, h + 3)] {
                    let mut pixels = vec![39; stride * (h as usize + 6) * 4];
                    let mut expected = pixels.clone();
                    blit(&mut pixels, stride, dest, clip, &image);
                    let visible = dest.intersect(clip);
                    for y in visible.y..visible.bottom() {
                        for x in visible.x..visible.right() {
                            let u = sample(x - dest.x, sw, w);
                            let v = sample(y - dest.y, sh, h);
                            for channel in 0..4 {
                                let row = |line: usize| {
                                    let at = |col: usize| src[(line * sw + col) * 4 + channel];
                                    mix(at(u >> 8), at(((u >> 8) + 1).min(sw - 1)), u & 255)
                                };
                                let index = (y as usize * stride + x as usize) * 4 + channel;
                                expected[index] =
                                    mix(row(v >> 8), row(((v >> 8) + 1).min(sh - 1)), v & 255);
                            }
                        }
                    }
                    assert!(pixels == expected, "{sw} × {sh} to {w} × {h}, {clip:?}");
                }
            }
        }
    }

    #[test]
    fn vector_rows_and_odd_widths_match_scalar_bilinear() {
        for width in [1, 3, 4, 5, 7, 8, 13, 171, 1024] {
            let n = width * 4;
            let top: Vec<u8> = (0..n).map(|i| (i * 73 + 17) as u8).collect();
            let bottom: Vec<u8> = top.iter().rev().copied().collect();
            for weight in [0, 1, 5, 64, 127, 128, 129, 221, 254, 255] {
                let mut buf = vec![0; n];
                vertical(&mut buf, &top, &bottom, weight);
                for i in 0..n {
                    let (a, b) = (u32::from(top[i]), u32::from(bottom[i]));
                    let f = u32::from(weight);
                    assert_eq!(u32::from(buf[i]), (a * (256 - f) + b * f + 128) >> 8);
                }
            }
        }
    }
}
