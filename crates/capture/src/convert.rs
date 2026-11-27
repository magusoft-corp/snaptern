//! Pixel format conversion for captured frames.

/// Byte order of a 32-bit source pixel in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SrcOrder {
    /// B, G, R, X/A (little-endian X11 ZPixmap, Windows, macOS, PipeWire BGRx).
    Bgra,
    /// X/A, R, G, B (big-endian X servers).
    Argb,
}

/// Converts strided 32-bit rows into a tightly packed RGBA buffer in one pass.
/// `opaque` forces alpha to 255; otherwise alpha is copied as-is.
/// Large frames are split into row bands converted on several threads.
pub(crate) fn to_rgba(
    src: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    order: SrcOrder,
    opaque: bool,
) -> Vec<u8> {
    let row_bytes = width * 4;
    assert!(stride >= row_bytes, "stride smaller than a row");
    assert!(
        height == 0 || src.len() >= stride * (height - 1) + row_bytes,
        "source buffer too small"
    );
    let mut dst = vec![0u8; row_bytes * height];
    if width == 0 || height == 0 {
        return dst;
    }
    let threads = worker_count(width * height);
    if threads <= 1 {
        convert_rows(src, &mut dst, row_bytes, stride, order, opaque);
        return dst;
    }
    let rows_per_band = height.div_ceil(threads);
    std::thread::scope(|scope| {
        for (band, dst_band) in dst.chunks_mut(rows_per_band * row_bytes).enumerate() {
            let src_band = &src[band * rows_per_band * stride..];
            scope.spawn(move || convert_rows(src_band, dst_band, row_bytes, stride, order, opaque));
        }
    });
    dst
}

fn worker_count(pixels: usize) -> usize {
    const PIXELS_PER_THREAD: usize = 1 << 20;
    if pixels < 2 * PIXELS_PER_THREAD {
        return 1;
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    cores.min(8).min(pixels / PIXELS_PER_THREAD).max(1)
}

fn convert_rows(
    src: &[u8],
    dst: &mut [u8],
    row_bytes: usize,
    stride: usize,
    order: SrcOrder,
    opaque: bool,
) {
    let alpha_or = if opaque { 0xFF00_0000u32 } else { 0 };
    for (y, drow) in dst.chunks_exact_mut(row_bytes).enumerate() {
        let srow = &src[y * stride..y * stride + row_bytes];
        let (s, _) = srow.as_chunks::<4>();
        let (d, _) = drow.as_chunks_mut::<4>();
        match order {
            SrcOrder::Bgra => {
                for (d, s) in d.iter_mut().zip(s) {
                    let p = u32::from_le_bytes(*s);
                    let q = (p & 0xFF00_FF00) | ((p >> 16) & 0xFF) | ((p & 0xFF) << 16);
                    *d = (q | alpha_or).to_le_bytes();
                }
            }
            SrcOrder::Argb => {
                for (d, s) in d.iter_mut().zip(s) {
                    let p = u32::from_le_bytes(*s);
                    *d = (p.rotate_right(8) | alpha_or).to_le_bytes();
                }
            }
        }
    }
}

/// Converts premultiplied RGBA (as delivered by ARGB visuals) into straight alpha in place.
pub(crate) fn unpremultiply(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a == 0 || a == 255 {
            continue;
        }
        for c in &mut px[..3] {
            *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_with_stride() {
        let src = [
            1u8, 2, 3, 0, 4, 5, 6, 0, 99, 99, // row 0 + padding
            7, 8, 9, 0, 10, 11, 12, 0, 99, 99,
        ];
        let out = to_rgba(&src, 2, 2, 10, SrcOrder::Bgra, true);
        assert_eq!(
            out,
            [3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
        );
    }

    #[test]
    fn argb_keeps_alpha() {
        let src = [128u8, 10, 20, 30];
        assert_eq!(
            to_rgba(&src, 1, 1, 4, SrcOrder::Argb, false),
            [10, 20, 30, 128]
        );
    }

    #[test]
    fn parallel_matches_serial() {
        let (w, h) = (1500, 1500);
        let src: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect();
        let par = to_rgba(&src, w, h, w * 4, SrcOrder::Bgra, true);
        let mut ser = vec![0; w * h * 4];
        convert_rows(&src, &mut ser, w * 4, w * 4, SrcOrder::Bgra, true);
        assert_eq!(par, ser);
    }

    #[test]
    fn unpremultiply_half() {
        let mut px = [64u8, 32, 0, 128];
        unpremultiply(&mut px);
        assert_eq!(px, [128, 64, 0, 128]);
    }
}
