//! Anti-aliased rasterizer for rendered pages (PNG output).
//!
//! Paths are filled with a signed-area accumulation buffer (exact coverage
//! for non-zero winding without overlaps). Text is drawn from TrueType
//! outlines; the standard PDF fonts are drawn with the metric-compatible
//! system fonts and positioned with the standard metrics, so PNG and PDF
//! output line up.

use super::{Item, Output, Seg, Stroke};
use crate::image::{self, Rgba};
use crate::{Error, Result};
use std::collections::HashMap;
use ttf_parser::{GlyphId, OutlineBuilder};

pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
    clip: (f32, f32, f32, f32),
    clips: Vec<(f32, f32, f32, f32)>,
    acc: Vec<f32>,
}

impl Canvas {
    pub fn new(w: usize, h: usize, bg: u32) -> Canvas {
        let mut px = vec![0u8; w * h * 4];
        for p in px.chunks_exact_mut(4) {
            p[0] = (bg >> 16) as u8;
            p[1] = (bg >> 8) as u8;
            p[2] = bg as u8;
            p[3] = 255;
        }
        Canvas { w, h, px, clip: (0.0, 0.0, w as f32, h as f32), clips: Vec::new(), acc: Vec::new() }
    }

    fn blend(&mut self, x: usize, y: usize, color: u32, a: f32) {
        if a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let i = (y * self.w + x) * 4;
        let c = [(color >> 16) as u8, (color >> 8) as u8, color as u8];
        for k in 0..3 {
            let d = self.px[i + k] as f32;
            self.px[i + k] = (d + (c[k] as f32 - d) * a + 0.5) as u8;
        }
    }

    /// Fill a polygon list (pixel coordinates) with non-zero winding.
    pub fn fill(&mut self, polys: &[Vec<(f32, f32)>], color: u32, alpha: f32) {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in polys {
            for &(x, y) in p {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
        let (cx0, cy0, cx1, cy1) = self.clip;
        let bx0 = x0.max(cx0).floor().max(0.0) as i64;
        let by0 = y0.max(cy0).floor().max(0.0) as i64;
        let bx1 = x1.min(cx1).ceil().min(self.w as f32) as i64;
        let by1 = y1.min(cy1).ceil().min(self.h as f32) as i64;
        if bx1 <= bx0 || by1 <= by0 {
            return;
        }
        let bw = (bx1 - bx0) as usize;
        let bh = (by1 - by0) as usize;
        let stride = bw + 2;
        self.acc.clear();
        self.acc.resize(stride * bh + 2, 0.0);
        // Lines are drawn relative to the box; x is clamped so that area
        // left of the box still counts.
        let fx0 = x0.max(cx0).floor().max(0.0);
        let fy0 = by0 as f32;
        for p in polys {
            let n = p.len();
            for i in 0..n {
                let a = p[i];
                let b = p[(i + 1) % n];
                let ax = (a.0 - fx0).clamp(0.0, bw as f32);
                let bxx = (b.0 - fx0).clamp(0.0, bw as f32);
                draw_line(&mut self.acc, stride, bh, (ax, a.1 - fy0), (bxx, b.1 - fy0));
            }
        }
        let (clx0, clx1) = (cx0.max(0.0), cx1.min(self.w as f32));
        for yy in 0..bh {
            let mut acc = 0.0f32;
            let row = yy * stride;
            for xx in 0..bw {
                acc += self.acc[row + xx];
                let cov = acc.abs().min(1.0);
                if cov > 0.002 {
                    let x = bx0 as usize + xx;
                    let fx = x as f32;
                    if fx + 1.0 <= clx0 || fx >= clx1 {
                        continue;
                    }
                    self.blend(x, by0 as usize + yy, color, cov * alpha);
                }
            }
        }
    }

    pub fn push_clip(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.clips.push(self.clip);
        let (a, b, c, d) = self.clip;
        self.clip = (x.max(a), y.max(b), (x + w).min(c), (y + h).min(d));
    }

    pub fn pop_clip(&mut self) {
        if let Some(c) = self.clips.pop() {
            self.clip = c;
        }
    }

    /// Draw an image scaled into a rectangle (pixel coordinates), bilinear.
    pub fn image(&mut self, img: &Rgba, x: f32, y: f32, w: f32, h: f32) {
        if w <= 0.0 || h <= 0.0 || img.w == 0 || img.h == 0 {
            return;
        }
        let (cx0, cy0, cx1, cy1) = self.clip;
        let px0 = x.max(cx0).max(0.0).floor() as usize;
        let py0 = y.max(cy0).max(0.0).floor() as usize;
        let px1 = ((x + w).min(cx1).min(self.w as f32)).ceil() as usize;
        let py1 = ((y + h).min(cy1).min(self.h as f32)).ceil() as usize;
        let sx = img.w as f32 / w;
        let sy = img.h as f32 / h;
        for py in py0..py1 {
            for px in px0..px1 {
                let u = ((px as f32 + 0.5 - x) * sx - 0.5).clamp(0.0, img.w as f32 - 1.0);
                let v = ((py as f32 + 0.5 - y) * sy - 0.5).clamp(0.0, img.h as f32 - 1.0);
                let (u0, v0) = (u.floor() as usize, v.floor() as usize);
                let (u1, v1) = ((u0 + 1).min(img.w as usize - 1), (v0 + 1).min(img.h as usize - 1));
                let (fu, fv) = (u - u0 as f32, v - v0 as f32);
                let get = |xx: usize, yy: usize, k: usize| img.data[(yy * img.w as usize + xx) * 4 + k] as f32;
                let mut c = [0f32; 4];
                for (k, ck) in c.iter_mut().enumerate() {
                    let top = get(u0, v0, k) * (1.0 - fu) + get(u1, v0, k) * fu;
                    let bot = get(u0, v1, k) * (1.0 - fu) + get(u1, v1, k) * fu;
                    *ck = top * (1.0 - fv) + bot * fv;
                }
                // Partial coverage at the edges.
                let ex = ((px as f32 + 1.0).min(x + w) - (px as f32).max(x)).clamp(0.0, 1.0);
                let ey = ((py as f32 + 1.0).min(y + h) - (py as f32).max(y)).clamp(0.0, 1.0);
                let color = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32;
                self.blend(px, py, color, c[3] / 255.0 * ex * ey);
            }
        }
    }

    pub fn to_png(&self) -> Vec<u8> {
        let img = Rgba { w: self.w as u32, h: self.h as u32, data: self.px.clone() };
        image::encode_png(&img)
    }
}

fn draw_line(a: &mut [f32], stride: usize, h: usize, p0: (f32, f32), p1: (f32, f32)) {
    if (p0.1 - p1.1).abs() <= f32::EPSILON {
        return;
    }
    let (dir, p0, p1) = if p0.1 < p1.1 { (1.0, p0, p1) } else { (-1.0, p1, p0) };
    let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
    let mut x = p0.0;
    if p0.1 < 0.0 {
        x -= p0.1 * dxdy;
    }
    let ystart = p0.1.max(0.0) as usize;
    let yend = (p1.1.ceil().max(0.0) as usize).min(h);
    for y in ystart..yend {
        let line = y * stride;
        let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
        let xnext = x + dxdy * dy;
        let d = dy * dir;
        let (x0, x1) = if x < xnext { (x, xnext) } else { (xnext, x) };
        let x0floor = x0.floor();
        let x0i = x0floor as usize;
        let x1ceil = x1.ceil();
        let x1i = x1ceil as usize;
        if x1i <= x0i + 1 {
            let xmf = 0.5 * (x + xnext) - x0floor;
            a[line + x0i] += d - d * xmf;
            a[line + x0i + 1] += d * xmf;
        } else {
            let s = (x1 - x0).recip();
            let x0f = x0 - x0floor;
            let a0 = 0.5 * s * (1.0 - x0f) * (1.0 - x0f);
            let x1f = x1 - x1ceil + 1.0;
            let am = 0.5 * s * x1f * x1f;
            a[line + x0i] += d * a0;
            if x1i == x0i + 2 {
                a[line + x0i + 1] += d * (1.0 - a0 - am);
            } else {
                let a1 = s * (1.5 - x0f);
                a[line + x0i + 1] += d * (a1 - a0);
                for xi in x0i + 2..x1i - 1 {
                    a[line + xi] += d * s;
                }
                let a2 = a1 + (x1i - x0i - 3) as f32 * s;
                a[line + x1i - 1] += d * (1.0 - a2 - am);
            }
            a[line + x1i] += d * am;
        }
        x = xnext;
    }
}

/// Flatten path segments into polygons (in the same coordinates).
pub fn flatten(segs: &[Seg], tol: f32) -> Vec<Vec<(f32, f32)>> {
    let mut polys = Vec::new();
    let mut cur: Vec<(f32, f32)> = Vec::new();
    let mut last = (0.0, 0.0);
    for s in segs {
        match *s {
            Seg::M(x, y) => {
                if cur.len() > 1 {
                    polys.push(std::mem::take(&mut cur));
                }
                cur.clear();
                cur.push((x, y));
                last = (x, y);
            }
            Seg::L(x, y) => {
                cur.push((x, y));
                last = (x, y);
            }
            Seg::C(a, b, c, d, e, f) => {
                let len = ((a - last.0).hypot(b - last.1) + (c - a).hypot(d - b) + (e - c).hypot(f - d)).max(0.01);
                let n = ((len / tol).sqrt().ceil() as usize).clamp(2, 64);
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let mt = 1.0 - t;
                    let x = mt * mt * mt * last.0 + 3.0 * mt * mt * t * a + 3.0 * mt * t * t * c + t * t * t * e;
                    let y = mt * mt * mt * last.1 + 3.0 * mt * mt * t * b + 3.0 * mt * t * t * d + t * t * t * f;
                    cur.push((x, y));
                }
                last = (e, f);
            }
            Seg::Z => {
                if cur.len() > 1 {
                    polys.push(std::mem::take(&mut cur));
                }
                cur.clear();
            }
        }
    }
    if cur.len() > 1 {
        polys.push(cur);
    }
    polys
}

/// Quads covering the stroke of a polyline (each oriented the same way so
/// overlaps do not cancel).
pub fn stroke_polys(pts: &[(f32, f32)], closed: bool, width: f32, dash: Option<f32>) -> Vec<Vec<(f32, f32)>> {
    let mut out = Vec::new();
    let hw = width / 2.0;
    let n = pts.len();
    let count = if closed { n } else { n.saturating_sub(1) };
    let mut dash_pos = 0.0f32;
    for i in 0..count {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        let len = (b.0 - a.0).hypot(b.1 - a.1);
        if len < 1e-6 {
            continue;
        }
        let pieces: Vec<(f32, f32)> = match dash {
            Some(d) if d > 0.0 => {
                let mut v = Vec::new();
                let mut t = 0.0;
                while t < len {
                    let phase = dash_pos % (2.0 * d);
                    let on = phase < d;
                    let step = if on { d - phase } else { 2.0 * d - phase };
                    let e = (t + step).min(len);
                    if on {
                        v.push((t, e));
                    }
                    dash_pos += e - t;
                    t = e;
                }
                v
            }
            _ => vec![(0.0, len)],
        };
        let (ux, uy) = ((b.0 - a.0) / len, (b.1 - a.1) / len);
        let (nx, ny) = (-uy * hw, ux * hw);
        for (t0, t1) in pieces {
            // Extend by half the width at the ends (square caps) to close joins.
            let (s0, s1) = (t0 - if t0 == 0.0 { hw } else { 0.0 }, t1 + if t1 == len { hw } else { 0.0 });
            let p0 = (a.0 + ux * s0, a.1 + uy * s0);
            let p1 = (a.0 + ux * s1, a.1 + uy * s1);
            let mut q = vec![(p0.0 + nx, p0.1 + ny), (p1.0 + nx, p1.1 + ny), (p1.0 - nx, p1.1 - ny), (p0.0 - nx, p0.1 - ny)];
            let area: f32 = (0..4).map(|k| q[k].0 * q[(k + 1) % 4].1 - q[(k + 1) % 4].0 * q[k].1).sum();
            if area < 0.0 {
                q.reverse();
            }
            out.push(q);
        }
    }
    out
}

struct Outline {
    segs: Vec<Seg>,
    ox: f32,
    oy: f32,
    s: f32,
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.segs.push(Seg::M(self.ox + x * self.s, self.oy - y * self.s));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.segs.push(Seg::L(self.ox + x * self.s, self.oy - y * self.s));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        // Elevate to cubic using the current point.
        let (px, py) = match self.segs.last() {
            Some(Seg::M(a, b)) | Some(Seg::L(a, b)) | Some(Seg::C(_, _, _, _, a, b)) => (*a, *b),
            _ => (self.ox, self.oy),
        };
        let (qx, qy) = (self.ox + x1 * self.s, self.oy - y1 * self.s);
        let (ex, ey) = (self.ox + x * self.s, self.oy - y * self.s);
        self.segs.push(Seg::C(px + 2.0 / 3.0 * (qx - px), py + 2.0 / 3.0 * (qy - py), ex + 2.0 / 3.0 * (qx - ex), ey + 2.0 / 3.0 * (qy - ey), ex, ey));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.segs.push(Seg::C(
            self.ox + x1 * self.s,
            self.oy - y1 * self.s,
            self.ox + x2 * self.s,
            self.oy - y2 * self.s,
            self.ox + x * self.s,
            self.oy - y * self.s,
        ));
    }
    fn close(&mut self) {
        self.segs.push(Seg::Z);
    }
}

fn polys_scaled(segs: &[Seg], k: f32) -> Vec<Vec<(f32, f32)>> {
    let scaled: Vec<Seg> = segs
        .iter()
        .map(|s| match *s {
            Seg::M(x, y) => Seg::M(x * k, y * k),
            Seg::L(x, y) => Seg::L(x * k, y * k),
            Seg::C(a, b, c, d, e, f) => Seg::C(a * k, b * k, c * k, d * k, e * k, f * k),
            Seg::Z => Seg::Z,
        })
        .collect();
    flatten(&scaled, 0.3)
}

/// Rasterize one page as PNG at `dpi`.
pub fn png(out: &mut Output, page: usize, dpi: f32) -> Result<Vec<u8>> {
    let c = render_page(out, page, dpi)?;
    Ok(c.to_png())
}

pub fn render_page(out: &mut Output, page: usize, dpi: f32) -> Result<Canvas> {
    let k = dpi / 72.0;
    let (pw, ph) = (out.pages[page].width, out.pages[page].height);
    let (w, h) = ((pw * k).round().max(1.0) as usize, (ph * k).round().max(1.0) as usize);
    if (w as u64) * (h as u64) > 120_000_000 {
        return Err(Error::new("page too large to rasterize at this resolution; lower --dpi"));
    }
    let mut cv = Canvas::new(w, h, 0xFFFFFF);
    let items = std::mem::take(&mut out.pages[page].items);
    let mut images: HashMap<String, Option<Rgba>> = HashMap::new();
    let mut no_font = false;
    let stroke_px = |s: &Stroke| (s.width * k).max(0.8);
    for it in &items {
        match it {
            Item::Rect { x, y, w: rw, h: rh, fill, stroke } => {
                let poly = vec![vec![(x * k, y * k), ((x + rw) * k, y * k), ((x + rw) * k, (y + rh) * k), (x * k, (y + rh) * k)]];
                if let Some(f) = fill {
                    cv.fill(&poly, *f, 1.0);
                }
                if let Some(s) = stroke {
                    let q = stroke_polys(&poly[0], true, stroke_px(s), s.dash.map(|d| d * k));
                    cv.fill(&q, s.color, 1.0);
                }
            }
            Item::Line { x1, y1, x2, y2, stroke } => {
                let q = stroke_polys(&[(x1 * k, y1 * k), (x2 * k, y2 * k)], false, stroke_px(stroke), stroke.dash.map(|d| d * k));
                cv.fill(&q, stroke.color, 1.0);
            }
            Item::Path { segs, fill, stroke } => {
                let polys = polys_scaled(segs, k);
                if let Some(f) = fill {
                    cv.fill(&polys, *f, 1.0);
                }
                if let Some(s) = stroke {
                    let closed = segs.iter().any(|x| matches!(x, Seg::Z));
                    let mut q = Vec::new();
                    for p in &polys {
                        q.extend(stroke_polys(p, closed, stroke_px(s), s.dash.map(|d| d * k)));
                    }
                    cv.fill(&q, s.color, 1.0);
                }
            }
            Item::Text { x, y, size, font, text, color } => {
                let fi = match out.fonts.raster_face(*font) {
                    Some(f) => f,
                    None => {
                        no_font = true;
                        continue;
                    }
                };
                let mut cx = *x;
                let mut buf = [0u8; 4];
                for ch in text.chars() {
                    let adv = out.fonts.width(*font, ch.encode_utf8(&mut buf), *size);
                    if ch != ' ' {
                        let face = out.fonts.faces[fi].face();
                        let upem = face.units_per_em() as f32;
                        if let Some(g) = face.glyph_index(ch) {
                            let mut ol = Outline { segs: Vec::new(), ox: cx, oy: *y, s: size / upem };
                            if face.outline_glyph(GlyphId(g.0), &mut ol).is_some() {
                                let polys = polys_scaled(&ol.segs, k);
                                cv.fill(&polys, *color, 1.0);
                            }
                        }
                    }
                    cx += adv;
                }
            }
            Item::Image { x, y, w: iw, h: ih, key } => {
                if !images.contains_key(key) {
                    let img = out.images.get(key).and_then(|b| image::decode(b).ok());
                    images.insert(key.clone(), img);
                }
                match &images[key] {
                    Some(img) => cv.image(img, x * k, y * k, iw * k, ih * k),
                    None => {
                        let poly = vec![vec![(x * k, y * k), ((x + iw) * k, y * k), ((x + iw) * k, (y + ih) * k), (x * k, (y + ih) * k)]];
                        cv.fill(&poly, 0xEEEEEE, 1.0);
                    }
                }
            }
            Item::Link { .. } => {}
            Item::Clip { x, y, w: cw, h: ch } => cv.push_clip(x * k, y * k, cw * k, ch * k),
            Item::Unclip => cv.pop_clip(),
        }
    }
    out.pages[page].items = items;
    if no_font {
        let msg = "no system font found to draw text in PNG output (looked for Arial/Liberation/DejaVu); text was left out".to_string();
        if !out.warnings.contains(&msg) {
            out.warnings.push(msg);
        }
    }
    Ok(cv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_square_coverage() {
        let mut c = Canvas::new(10, 10, 0xFFFFFF);
        c.fill(&[vec![(2.0, 2.0), (6.0, 2.0), (6.0, 6.0), (2.0, 6.0)]], 0x000000, 1.0);
        let px = |x: usize, y: usize| c.px[(y * 10 + x) * 4];
        assert_eq!(px(3, 3), 0);
        assert_eq!(px(1, 1), 255);
        assert_eq!(px(6, 3), 255);
        // Half-covered pixel.
        let mut c2 = Canvas::new(4, 4, 0xFFFFFF);
        c2.fill(&[vec![(0.0, 0.0), (1.5, 0.0), (1.5, 4.0), (0.0, 4.0)]], 0x000000, 1.0);
        let v = c2.px[(4 + 1) * 4];
        assert!((120..=135).contains(&v), "{v}");
    }
}
