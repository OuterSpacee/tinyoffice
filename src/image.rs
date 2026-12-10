//! Raster image helpers: format sniffing, dimensions, PNG/JPEG decoding and
//! PNG encoding.

use crate::zip::{crc32, zlib_compress, zlib_decompress};
use crate::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Png,
    Jpeg,
    Gif,
    Bmp,
    Unknown,
}

impl Kind {
    pub fn content_type(self) -> &'static str {
        match self {
            Kind::Png => "image/png",
            Kind::Jpeg => "image/jpeg",
            Kind::Gif => "image/gif",
            Kind::Bmp => "image/bmp",
            Kind::Unknown => "application/octet-stream",
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            Kind::Png => "png",
            Kind::Jpeg => "jpeg",
            Kind::Gif => "gif",
            Kind::Bmp => "bmp",
            Kind::Unknown => "bin",
        }
    }
}

pub fn sniff(b: &[u8]) -> Kind {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Kind::Png
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Kind::Jpeg
    } else if b.starts_with(b"GIF8") {
        Kind::Gif
    } else if b.starts_with(b"BM") {
        Kind::Bmp
    } else {
        Kind::Unknown
    }
}

fn be32(b: &[u8], i: usize) -> Option<u32> {
    b.get(i..i + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]))
}

/// Pixel dimensions without decoding the image.
pub fn dimensions(b: &[u8]) -> Option<(u32, u32)> {
    match sniff(b) {
        Kind::Png => Some((be32(b, 16)?, be32(b, 20)?)),
        Kind::Gif => Some((u16::from_le_bytes([*b.get(6)?, *b.get(7)?]) as u32, u16::from_le_bytes([*b.get(8)?, *b.get(9)?]) as u32)),
        Kind::Bmp => {
            let w = i32::from_le_bytes(b.get(18..22)?.try_into().ok()?);
            let h = i32::from_le_bytes(b.get(22..26)?.try_into().ok()?);
            Some((w.unsigned_abs(), h.unsigned_abs()))
        }
        Kind::Jpeg => {
            let mut i = 2;
            while i + 9 < b.len() {
                if b[i] != 0xFF {
                    i += 1;
                    continue;
                }
                let m = b[i + 1];
                if m == 0xFF {
                    i += 1;
                    continue;
                }
                if matches!(m, 0xD8 | 0x01 | 0xD0..=0xD7) {
                    i += 2;
                    continue;
                }
                let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
                if matches!(m, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
                    let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
                    let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
                    return Some((w, h));
                }
                i += 2 + len;
            }
            None
        }
        Kind::Unknown => None,
    }
}

/// An 8-bit RGBA image (straight alpha).
#[derive(Clone, Debug, PartialEq)]
pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl Rgba {
    pub fn new(w: u32, h: u32, fill: [u8; 4]) -> Rgba {
        let mut data = Vec::with_capacity(w as usize * h as usize * 4);
        for _ in 0..(w as usize * h as usize) {
            data.extend_from_slice(&fill);
        }
        Rgba { w, h, data }
    }

    pub fn has_alpha(&self) -> bool {
        self.data.chunks_exact(4).any(|p| p[3] != 255)
    }
}

const MAX_PIXELS: u64 = 100_000_000;

pub fn decode(b: &[u8]) -> Result<Rgba, Error> {
    match sniff(b) {
        Kind::Png => decode_png(b),
        Kind::Jpeg => decode_jpeg(b),
        k => Err(Error::new(format!("{} images are not decoded", k.ext().to_uppercase()))),
    }
}

fn decode_jpeg(b: &[u8]) -> Result<Rgba, Error> {
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let opts = DecoderOptions::new_safe().jpeg_set_out_colorspace(ColorSpace::RGBA).set_max_width(20000).set_max_height(20000);
    let mut d = zune_jpeg::JpegDecoder::new_with_options(b, opts);
    let px = d.decode().map_err(|e| Error::new(format!("jpeg: {e:?}")))?;
    let info = d.info().ok_or_else(|| Error::new("jpeg: no header"))?;
    let (w, h) = (info.width as u32, info.height as u32);
    if px.len() != (w * h * 4) as usize {
        return Err(Error::new("jpeg: unexpected output size"));
    }
    Ok(Rgba { w, h, data: px })
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let pa = (p - a as i16).abs();
    let pb = (p - b as i16).abs();
    let pc = (p - c as i16).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn unfilter(data: &[u8], w: usize, h: usize, bpp: usize, stride: usize) -> Result<Vec<u8>, Error> {
    let mut out = vec![0u8; stride * h];
    let mut pos = 0;
    for y in 0..h {
        let ft = *data.get(pos).ok_or_else(|| Error::new("png: truncated image data"))?;
        pos += 1;
        let line = data.get(pos..pos + stride).ok_or_else(|| Error::new("png: truncated image data"))?;
        pos += stride;
        let (prev, cur) = out.split_at_mut(y * stride);
        let prev = if y > 0 { &prev[(y - 1) * stride..] } else { &[][..] };
        let cur = &mut cur[..stride];
        for x in 0..stride {
            let a = if x >= bpp { cur[x - bpp] } else { 0 };
            let b = if y > 0 { prev[x] } else { 0 };
            let c = if y > 0 && x >= bpp { prev[x - bpp] } else { 0 };
            let v = line[x];
            cur[x] = match ft {
                0 => v,
                1 => v.wrapping_add(a),
                2 => v.wrapping_add(b),
                3 => v.wrapping_add(((a as u16 + b as u16) / 2) as u8),
                4 => v.wrapping_add(paeth(a, b, c)),
                _ => return Err(Error::new("png: bad filter type")),
            };
        }
    }
    let _ = w;
    Ok(out)
}

fn decode_png(b: &[u8]) -> Result<Rgba, Error> {
    let mut pos = 8;
    let (mut w, mut h, mut depth, mut ctype, mut interlace) = (0u32, 0u32, 0u8, 0u8, 0u8);
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat = Vec::new();
    while pos + 8 <= b.len() {
        let len = be32(b, pos).unwrap_or(0) as usize;
        let ty = &b[pos + 4..pos + 8];
        let body = b.get(pos + 8..pos + 8 + len).ok_or_else(|| Error::new("png: truncated chunk"))?;
        match ty {
            b"IHDR" => {
                w = be32(body, 0).unwrap_or(0);
                h = be32(body, 4).unwrap_or(0);
                depth = body[8];
                ctype = body[9];
                interlace = body[12];
            }
            b"PLTE" => palette = body.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
            b"tRNS" => trns = body.to_vec(),
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        pos += 12 + len;
    }
    if w == 0 || h == 0 || (w as u64 * h as u64) > MAX_PIXELS {
        return Err(Error::new("png: bad or too large dimensions"));
    }
    let channels = match ctype {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return Err(Error::new("png: unknown colour type")),
    };
    let bits = channels * depth as usize;
    let bpp = bits.div_ceil(8).max(1);
    let passes: Vec<(usize, usize, usize, usize)> = if interlace == 1 {
        vec![(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
    } else {
        vec![(0, 0, 1, 1)]
    };
    let mut expected = 0usize;
    for &(x0, y0, dx, dy) in &passes {
        let pw = (w as usize).saturating_sub(x0).div_ceil(dx);
        let ph = (h as usize).saturating_sub(y0).div_ceil(dy);
        if pw > 0 && ph > 0 {
            expected += ph * (1 + (pw * bits).div_ceil(8));
        }
    }
    let raw = zlib_decompress(&idat, expected + 1024)?;
    let mut out = Rgba::new(w, h, [0, 0, 0, 255]);
    let mut off = 0;
    for &(x0, y0, dx, dy) in &passes {
        let pw = (w as usize).saturating_sub(x0).div_ceil(dx);
        let ph = (h as usize).saturating_sub(y0).div_ceil(dy);
        if pw == 0 || ph == 0 {
            continue;
        }
        let stride = (pw * bits).div_ceil(8);
        let size = ph * (stride + 1);
        let pass = raw.get(off..off + size).ok_or_else(|| Error::new("png: truncated image data"))?;
        off += size;
        let px = unfilter(pass, pw, ph, bpp, stride)?;
        for py in 0..ph {
            let row = &px[py * stride..(py + 1) * stride];
            for pxi in 0..pw {
                let sample = |ch: usize| -> u16 {
                    let idx = pxi * channels + ch;
                    match depth {
                        16 => u16::from_be_bytes([row[idx * 2], row[idx * 2 + 1]]),
                        8 => row[idx] as u16,
                        d => {
                            let bit = idx * d as usize;
                            let byte = row[bit / 8];
                            let shift = 8 - d as usize - (bit % 8);
                            ((byte >> shift) & ((1u16 << d) - 1) as u8) as u16
                        }
                    }
                };
                let scale = |v: u16| -> u8 {
                    match depth {
                        16 => (v >> 8) as u8,
                        8 => v as u8,
                        d => ((v as u32 * 255) / ((1u32 << d) - 1)) as u8,
                    }
                };
                let rgba: [u8; 4] = match ctype {
                    0 => {
                        let v = sample(0);
                        let a = if trns.len() >= 2 && u16::from_be_bytes([trns[0], trns[1]]) == v { 0 } else { 255 };
                        let g = scale(v);
                        [g, g, g, a]
                    }
                    2 => {
                        let (r, g, bb) = (sample(0), sample(1), sample(2));
                        let a = if trns.len() >= 6
                            && u16::from_be_bytes([trns[0], trns[1]]) == r
                            && u16::from_be_bytes([trns[2], trns[3]]) == g
                            && u16::from_be_bytes([trns[4], trns[5]]) == bb
                        {
                            0
                        } else {
                            255
                        };
                        [scale(r), scale(g), scale(bb), a]
                    }
                    3 => {
                        let i = sample(0) as usize;
                        let c = palette.get(i).copied().unwrap_or([0, 0, 0]);
                        [c[0], c[1], c[2], trns.get(i).copied().unwrap_or(255)]
                    }
                    4 => {
                        let g = scale(sample(0));
                        [g, g, g, scale(sample(1))]
                    }
                    _ => [scale(sample(0)), scale(sample(1)), scale(sample(2)), scale(sample(3))],
                };
                let x = x0 + pxi * dx;
                let y = y0 + py * dy;
                let o = (y * w as usize + x) * 4;
                out.data[o..o + 4].copy_from_slice(&rgba);
            }
        }
    }
    Ok(out)
}

fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut c = Vec::with_capacity(4 + data.len());
    c.extend_from_slice(ty);
    c.extend_from_slice(data);
    out.extend_from_slice(&c);
    out.extend_from_slice(&crc32(&c).to_be_bytes());
}

/// Encode as PNG (RGB when fully opaque, else RGBA), with per-row filtering.
pub fn encode_png(img: &Rgba) -> Vec<u8> {
    let alpha = img.has_alpha();
    let ch = if alpha { 4 } else { 3 };
    let (w, h) = (img.w as usize, img.h as usize);
    let stride = w * ch;
    let mut raw = Vec::with_capacity((stride + 1) * h);
    let mut prev = vec![0u8; stride];
    let mut cur = vec![0u8; stride];
    let mut cand = vec![0u8; stride];
    let mut best = vec![0u8; stride];
    for y in 0..h {
        for x in 0..w {
            let s = &img.data[(y * w + x) * 4..(y * w + x) * 4 + 4];
            cur[x * ch..x * ch + ch].copy_from_slice(&s[..ch]);
        }
        let mut best_ft = 0u8;
        let mut best_score = u64::MAX;
        for ft in 0..5u8 {
            let mut score = 0u64;
            for i in 0..stride {
                let a = if i >= ch { cur[i - ch] } else { 0 };
                let b = prev[i];
                let c = if i >= ch { prev[i - ch] } else { 0 };
                let v = match ft {
                    0 => cur[i],
                    1 => cur[i].wrapping_sub(a),
                    2 => cur[i].wrapping_sub(b),
                    3 => cur[i].wrapping_sub(((a as u16 + b as u16) / 2) as u8),
                    _ => cur[i].wrapping_sub(paeth(a, b, c)),
                };
                cand[i] = v;
                score += (v as i8).unsigned_abs() as u64;
            }
            if score < best_score {
                best_score = score;
                best_ft = ft;
                best.copy_from_slice(&cand);
            }
        }
        raw.push(best_ft);
        raw.extend_from_slice(&best);
        std::mem::swap(&mut prev, &mut cur);
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&img.w.to_be_bytes());
    ihdr.extend_from_slice(&img.h.to_be_bytes());
    ihdr.extend_from_slice(&[8, if alpha { 6 } else { 2 }, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib_compress(&raw));
    chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_roundtrip() {
        let mut img = Rgba::new(7, 5, [10, 20, 30, 255]);
        img.data[4 * 3] = 200;
        img.data[4 * 12 + 3] = 128;
        let png = encode_png(&img);
        assert_eq!(sniff(&png), Kind::Png);
        assert_eq!(dimensions(&png), Some((7, 5)));
        assert_eq!(decode(&png).unwrap(), img);
        let opaque = Rgba::new(3, 3, [1, 2, 3, 255]);
        assert_eq!(decode(&encode_png(&opaque)).unwrap(), opaque);
    }
}
