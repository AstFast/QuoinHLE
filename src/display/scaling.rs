use super::*;

impl Display {
    /// Bilinear sampling uses premultiplied colour so invisible pixels cannot tint an edge.
    /// Snapshot the source before writing: different bitmap objects may alias the same pixels.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn scale_bitmap(
        &mut self,
        mem: &mut Mem,
        src: u32,
        source: u32,
        dst: u32,
        destination: u32,
        clip: u32,
        operation: u32,
    ) -> HResult<u32> {
        if operation > 2 || src == 0 || dst == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        self.sync_bitmap(mem, src)?;
        self.sync_bitmap(mem, dst)?;
        let (Some(src), Some(dst)) = (self.bitmap(src), self.bitmap(dst)) else {
            return Ok(g::AEE_EUNSUPPORTED);
        };
        if !matches!(src.depth, 1 | 2 | 4 | 8 | 16 | 24 | 32)
            || !matches!(dst.depth, 1 | 4 | 8 | 16 | 32)
        {
            return Ok(g::AEE_EUNSUPPORTED);
        }
        if !self.readable_pixels(mem, &src) || !self.readable_pixels(mem, &dst) {
            return Ok(g::AEE_EBADPARM);
        }
        let area = |p, b: &Bitmap| -> HResult<[i64; 4]> {
            if p == 0 {
                return Ok([0, 0, i64::from(b.width), i64::from(b.height)]);
            }
            let r = Rect::read(mem, p)?;
            Ok([r.x, r.y, r.dx, r.dy].map(i64::from))
        };
        let s = area(source, &src)?;
        let d = area(destination, &dst)?;
        let c = area(clip, &dst)?;
        if s[2] <= 0
            || s[3] <= 0
            || d[2] <= 0
            || d[3] <= 0
            || c[2] < 0
            || c[3] < 0
            || s[0] < 0
            || s[1] < 0
            || s[0] + s[2] > i64::from(src.width)
            || s[1] + s[3] > i64::from(src.height)
        {
            return Ok(g::AEE_EBADPARM);
        }
        let (left, top) = (d[0].max(c[0]).max(0), d[1].max(c[1]).max(0));
        let (right, bottom) = (
            (d[0] + d[2]).min(c[0] + c[2]).min(i64::from(dst.width)),
            (d[1] + d[3]).min(c[1] + c[3]).min(i64::from(dst.height)),
        );
        if left >= right || top >= bottom {
            return Ok(g::AEE_SUCCESS);
        }
        if (right - left) * (bottom - top) > i64::from(MAX_SCREEN_PIXELS) {
            return Ok(g::AEE_EUNSUPPORTED);
        }
        let count = s[2] * s[3];
        if count > i64::from(MAX_SCREEN_PIXELS) {
            return Ok(g::AEE_EUNSUPPORTED);
        }
        let alpha = if operation == 1 {
            self.picture_alpha(src.obj, src.width as usize)
        } else {
            None
        };
        let scheme_at = abi::offset_of("IDIB", "nColorScheme").expect("IDIB colour scheme");
        let scheme = mem.read_u8(src.obj + scheme_at)?;
        let dst_scheme = mem.read_u8(dst.obj + scheme_at)?;
        if src.depth == 24 && u32::from(scheme) != g::IDIB_COLORSCHEME_888
            || src.depth == 32
                && ![g::IDIB_COLORSCHEME_666, g::IDIB_COLORSCHEME_888].contains(&u32::from(scheme))
            || src.depth == 16
                && ![g::IDIB_COLORSCHEME_555, g::IDIB_COLORSCHEME_565].contains(&u32::from(scheme))
        {
            return Ok(g::AEE_EUNSUPPORTED);
        }
        if src.depth == 2 && (src.rgb == 0 || src.cnt_rgb < 4) {
            return Ok(g::AEE_EUNSUPPORTED);
        }
        let mut destination_alpha = self
            .picture_alpha(dst.obj, dst.width as usize)
            .map(|m| m.bytes.clone());
        let mut pixels = Vec::new();
        if pixels.try_reserve_exact(count as usize).is_err() {
            return Ok(g::AEE_ENOMEMORY);
        }
        for y in s[1]..s[1] + s[3] {
            for x in s[0]..s[0] + s[2] {
                let (stored, rgb) = scaler_pixel(mem, &src, scheme, x as i32, y as i32)?;
                let coverage = if operation == 2 && stored == src.trans {
                    0
                } else if let Some(map) = alpha.as_deref() {
                    map.at(x as usize, y as usize)
                } else {
                    255
                };
                let (r, g, b) = split_rgb(rgb);
                pixels.push(
                    u32::from(r)
                        | u32::from(g) << 8
                        | u32::from(b) << 16
                        | u32::from(coverage) << 24,
                );
            }
        }
        let axis = |i: i64, input: i64, output: i64| {
            let denominator = 2 * output;
            let q = (2 * i + 1) * input - output;
            let base = q.div_euclid(denominator);
            (
                base.clamp(0, input - 1),
                (base + 1).clamp(0, input - 1),
                q.rem_euclid(denominator) as u64,
                denominator as u64,
            )
        };
        for y in top..bottom {
            let (y0, y1, fy, ny) = axis(y - d[1], s[3], d[3]);
            for x in left..right {
                let (x0, x1, fx, nx) = axis(x - d[0], s[2], d[2]);
                let mut sums = [0u64; 4];
                for (sx, sy, weight) in [
                    (x0, y0, (nx - fx) * (ny - fy)),
                    (x1, y0, fx * (ny - fy)),
                    (x0, y1, (nx - fx) * fy),
                    (x1, y1, fx * fy),
                ] {
                    let p = pixels[(sy * s[2] + sx) as usize];
                    let a = u64::from(p >> 24) * weight;
                    sums[3] += a;
                    for k in 0..3 {
                        sums[k] += u64::from((p >> (k * 8)) & 255) * a;
                    }
                }
                if sums[3] == 0 {
                    continue;
                }
                let total = nx * ny * 255;
                let (_, old) = scaler_pixel(mem, &dst, dst_scheme, x as i32, y as i32)?;
                let (r, g, b) = split_rgb(old);
                let mut rgb = [r, g, b];
                let index = y as usize * dst.width as usize + x as usize;
                let old_alpha = destination_alpha
                    .as_ref()
                    .and_then(|m| m.get(index))
                    .copied()
                    .unwrap_or(255);
                let output_alpha = sums[3] * 255 + u64::from(old_alpha) * (total - sums[3]);
                for k in 0..3 {
                    rgb[k] = ((sums[k] * 255
                        + u64::from(rgb[k]) * u64::from(old_alpha) * (total - sums[3]))
                        / output_alpha) as u8;
                }
                let stored = match (dst.depth, u32::from(dst_scheme)) {
                    (16, g::IDIB_COLORSCHEME_555) => {
                        (u32::from(rgb[0] >> 3) << 10)
                            | (u32::from(rgb[1] >> 3) << 5)
                            | u32::from(rgb[2] >> 3)
                    }
                    (32, g::IDIB_COLORSCHEME_666) => {
                        (u32::from(rgb[0] >> 2) << 12)
                            | (u32::from(rgb[1] >> 2) << 6)
                            | u32::from(rgb[2] >> 2)
                    }
                    _ => dst.pixel_value(mem, make_rgb(rgb[0], rgb[1], rgb[2]))?,
                };
                write_pixel(mem, &dst, x as i32, y as i32, stored)?;
                if let Some(a) = destination_alpha.as_mut().and_then(|m| m.get_mut(index)) {
                    *a = (output_alpha / total) as u8;
                }
            }
        }
        if let Some(a) = destination_alpha {
            self.set_alpha(dst.obj, AlphaMap::new(a, dst.width as usize))?;
        }
        Ok(g::AEE_SUCCESS)
    }
}

fn scaler_pixel(mem: &Mem, b: &Bitmap, scheme: u8, x: i32, y: i32) -> HResult<(u32, u32)> {
    let at = b.at(x as u32, y as u32);
    let stored = match b.depth {
        2 => u32::from((mem.read_u8(at)? >> (6 - (x as u32 % 4) * 2)) & 3),
        24 => {
            let v = mem.read_bytes(at, 3)?;
            u32::from(v[0]) | u32::from(v[1]) << 8 | u32::from(v[2]) << 16
        }
        _ => read_stored(mem, b, x, y)?.expect("validated source rectangle"),
    };
    let rgb = match b.depth {
        1 | 2 | 4 | 8 if b.rgb != 0 && stored < u32::from(b.cnt_rgb) => {
            palette_to_rgbval(mem.read_u32(b.rgb.wrapping_add(stored * 4))?)
        }
        24 | 32 if u32::from(scheme) == g::IDIB_COLORSCHEME_888 => stored888_to_rgbval(stored),
        32 if u32::from(scheme) == g::IDIB_COLORSCHEME_666 => {
            let expand = |v: u32| ((v & 63) << 2 | (v & 63) >> 4) as u8;
            make_rgb(expand(stored >> 12), expand(stored >> 6), expand(stored))
        }
        16 if u32::from(scheme) == g::IDIB_COLORSCHEME_555 => {
            let expand = |v: u32| ((v & 31) << 3 | (v & 31) >> 2) as u8;
            make_rgb(expand(stored >> 10), expand(stored >> 5), expand(stored))
        }
        _ => native_to_rgb(b.colour_of_pixel(mem, stored)?),
    };
    Ok((stored, rgb))
}
