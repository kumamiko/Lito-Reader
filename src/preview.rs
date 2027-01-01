//! Scale a cached opaque BGRA image only over the visible part of its destination.
//! Interpolate scanlines separately so enlargement can reuse both source rows.
use crate::view::Box2;
use hayro::vello_cpu::Pixmap;

// Pixel centres in fixed point with eight fractional bits, extending the edge pixels.
fn sample(i: i32, src: usize, dest: i32) -> usize {
    let value = (2 * i as i64 + 1) * src as i64 * 128 / dest as i64 - 128;
    value.clamp(0, (src as i64 - 1) * 256) as usize
}
fn horizontal(src: &[[u8; 4]], cols: &[usize], dst: &mut [u8]) {
    // Expand BGRA to four 16-bit lanes before weighting. Each sum fits in a lane.
    const MASK: u64 = 0x00ff00ff00ff00ff;
    let expand = |p: [u8; 4]| {
        let v = u64::from(u32::from_le_bytes(p));
        (v | (v << 24)) & MASK
    };
    for (pixel, &x) in dst.as_chunks_mut::<4>().0.iter_mut().zip(cols) {
        let i = x >> 8;
        let w = (x & 255) as u64;
        let a = expand(src[i]);
        let b = expand(src[(i + 1).min(src.len() - 1)]);
        let mixed = ((a * (256 - w) + b * w + 0x0080008000800080) >> 8) & MASK;
        *pixel = ((mixed | (mixed >> 24)) as u32).to_le_bytes();
    }
}
pub fn blit(buf: &mut [u8], stride: usize, dest: Box2, viewport: Box2, img: &Pixmap) {
    let clip = dest.intersect(viewport);
    if clip.w <= 0 || clip.h <= 0 {
        return;
    }
    let (sw, sh) = (img.width() as usize, img.height() as usize);
    let src = img.data_as_u8_slice().as_chunks::<4>().0;
    let cols: Vec<_> = (clip.x..clip.right())
        .map(|x| sample(x - dest.x, sw, dest.w))
        .collect();
    let row = |y| &src[y * sw..(y + 1) * sw];
    let n = cols.len() * 4;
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
            horizontal(row((first + 1).min(sh - 1)), &cols, &mut bottom);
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
