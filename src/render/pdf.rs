//! PDF writer for rendered pages.
//!
//! Text uses the standard Type 1 fonts with WinAnsiEncoding, or embedded
//! TrueType subsets (CIDFontType2, Identity-H) with a ToUnicode map so the
//! text stays selectable and searchable. Output is deterministic: no dates
//! or random ids.

use super::font::{self, FontId, STD_COUNT};
use super::{Item, Output, Seg, Stroke};
use crate::image;
use crate::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub fn num(x: f32) -> String {
    let x = if x.abs() < 0.0005 { 0.0 } else { x };
    let s = format!("{x:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.to_string()
    }
}

fn rgb(c: u32) -> String {
    format!("{} {} {}", num(((c >> 16) & 255) as f32 / 255.0), num(((c >> 8) & 255) as f32 / 255.0), num((c & 255) as f32 / 255.0))
}

fn pdf_string(bytes: &[u8]) -> String {
    let mut s = String::from("(");
    for &b in bytes {
        match b {
            b'(' | b')' | b'\\' => {
                s.push('\\');
                s.push(b as char);
            }
            b'\n' => s.push_str("\\n"),
            b'\r' => s.push_str("\\r"),
            0x20..=0x7E => s.push(b as char),
            _ => {
                let _ = write!(s, "\\{b:03o}");
            }
        }
    }
    s.push(')');
    s
}

/// Text string (for /Title, /URI): PDFDocEncoding-compatible ASCII or UTF-16BE.
fn text_string(t: &str) -> String {
    if t.chars().all(|c| (' '..='~').contains(&c)) {
        return pdf_string(t.as_bytes());
    }
    let mut s = String::from("<FEFF");
    for u in t.encode_utf16() {
        let _ = write!(s, "{u:04X}");
    }
    s.push('>');
    s
}

fn name(n: &str) -> String {
    n.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+')).collect()
}

struct Writer {
    buf: Vec<u8>,
    offsets: Vec<usize>,
}

impl Writer {
    fn reserve(&mut self) -> usize {
        self.offsets.push(0);
        self.offsets.len()
    }
    fn obj(&mut self, id: usize, body: &str) {
        self.offsets[id - 1] = self.buf.len();
        self.buf.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    fn stream(&mut self, id: usize, dict: &str, data: &[u8], compress: bool) {
        self.offsets[id - 1] = self.buf.len();
        let (data, filter) = if compress { (crate::zip::zlib_compress(data), " /Filter /FlateDecode") } else { (data.to_vec(), "") };
        let d = dict.trim_end_matches(">>");
        self.buf.extend_from_slice(format!("{id} 0 obj\n{d} /Length {}{filter} >>\nstream\n", data.len()).as_bytes());
        self.buf.extend_from_slice(&data);
        self.buf.extend_from_slice(b"\nendstream\nendobj\n");
    }
}

fn path_ops(s: &mut String, segs: &[Seg], h: f32) {
    for sg in segs {
        match *sg {
            Seg::M(x, y) => {
                let _ = writeln!(s, "{} {} m", num(x), num(h - y));
            }
            Seg::L(x, y) => {
                let _ = writeln!(s, "{} {} l", num(x), num(h - y));
            }
            Seg::C(a, b, c, d, e, f) => {
                let _ = writeln!(s, "{} {} {} {} {} {} c", num(a), num(h - b), num(c), num(h - d), num(e), num(h - f));
            }
            Seg::Z => s.push_str("h\n"),
        }
    }
}

fn paint(s: &mut String, fill: Option<u32>, stroke: Option<Stroke>) {
    if let Some(f) = fill {
        let _ = writeln!(s, "{} rg", rgb(f));
    }
    if let Some(st) = stroke {
        let _ = writeln!(s, "{} RG {} w", rgb(st.color), num(st.width));
        match st.dash {
            Some(d) => {
                let _ = writeln!(s, "[{} {}] 0 d", num(d), num(d));
            }
            None => s.push_str("[] 0 d\n"),
        }
    }
    s.push_str(match (fill.is_some(), stroke.is_some()) {
        (true, true) => "B\n",
        (true, false) => "f\n",
        (false, true) => "S\n",
        _ => "n\n",
    });
}

enum Img {
    Jpeg { w: u32, h: u32, comps: u8, data: Vec<u8> },
    Raw { w: u32, h: u32, rgb: Vec<u8>, alpha: Option<Vec<u8>> },
    Bad,
}

fn jpeg_info(b: &[u8]) -> Option<(u32, u32, u8)> {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xFF {
            i += 1;
            continue;
        }
        let m = b[i + 1];
        if matches!(m, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
            let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
            return Some((w, h, b[i + 9]));
        }
        if m == 0xD8 || m == 0x01 || (0xD0..=0xD7).contains(&m) {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        i += 2 + len;
    }
    None
}

fn load_image(bytes: &[u8]) -> Img {
    if image::sniff(bytes) == image::Kind::Jpeg {
        if let Some((w, h, comps)) = jpeg_info(bytes) {
            // Progressive JPEGs (SOF2) are fine in PDF too; CMYK needs inversion, so decode those.
            if comps == 1 || comps == 3 {
                return Img::Jpeg { w, h, comps, data: bytes.to_vec() };
            }
        }
    }
    match image::decode(bytes) {
        Ok(img) => {
            let mut rgb = Vec::with_capacity((img.w * img.h * 3) as usize);
            let mut alpha = Vec::with_capacity((img.w * img.h) as usize);
            for px in img.data.chunks_exact(4) {
                rgb.extend_from_slice(&px[..3]);
                alpha.push(px[3]);
            }
            let has = alpha.iter().any(|&a| a != 255);
            Img::Raw { w: img.w, h: img.h, rgb, alpha: if has { Some(alpha) } else { None } }
        }
        Err(_) => Img::Bad,
    }
}

fn subset_tag(glyphs: &BTreeSet<u16>, name: &str) -> String {
    let mut h: u32 = 2166136261;
    for g in glyphs {
        for b in g.to_be_bytes() {
            h = (h ^ b as u32).wrapping_mul(16777619);
        }
    }
    for b in name.bytes() {
        h = (h ^ b as u32).wrapping_mul(16777619);
    }
    (0..6)
        .map(|i| {
            let v = (h >> (i * 5)) % 26;
            (b'A' + v as u8) as char
        })
        .collect()
}

/// Write all pages of `out` as a PDF document.
pub fn write(out: &mut Output) -> Result<Vec<u8>> {
    let mut w = Writer { buf: Vec::new(), offsets: Vec::new() };
    w.buf.extend_from_slice(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n");
    let catalog = w.reserve();
    let pages_id = w.reserve();
    let info = w.reserve();
    let mut font_ids: BTreeMap<FontId, usize> = BTreeMap::new();
    let mut image_ids: BTreeMap<String, (usize, Option<usize>)> = BTreeMap::new();
    let mut page_ids = Vec::new();
    let mut bad_images = 0;
    let npages = out.pages.len();
    for pi in 0..npages {
        let (pw, ph) = (out.pages[pi].width, out.pages[pi].height);
        let mut s = String::new();
        let mut annots = Vec::new();
        let mut fonts_used: BTreeSet<FontId> = BTreeSet::new();
        let mut images_used: BTreeSet<String> = BTreeSet::new();
        let items = std::mem::take(&mut out.pages[pi].items);
        for it in &items {
            match it {
                Item::Text { x, y, size, font, text, color } => {
                    if text.is_empty() {
                        continue;
                    }
                    fonts_used.insert(*font);
                    let enc = if *font < STD_COUNT {
                        let bytes: Vec<u8> = text.chars().map(|c| crate::winansi::from_char(c).unwrap_or(b'?')).collect();
                        pdf_string(&bytes)
                    } else {
                        let gids = out.fonts.use_glyphs(*font, text);
                        let mut h = String::from("<");
                        for g in gids {
                            let _ = write!(h, "{g:04X}");
                        }
                        h.push('>');
                        h
                    };
                    let _ = writeln!(s, "BT /F{} {} Tf {} rg 1 0 0 1 {} {} Tm {} Tj ET", font, num(*size), rgb(*color), num(*x), num(ph - y), enc);
                }
                Item::Rect { x, y, w: rw, h: rh, fill, stroke } => {
                    let _ = writeln!(s, "{} {} {} {} re", num(*x), num(ph - y - rh), num(*rw), num(*rh));
                    paint(&mut s, *fill, *stroke);
                }
                Item::Line { x1, y1, x2, y2, stroke } => {
                    let _ = writeln!(s, "{} {} m {} {} l", num(*x1), num(ph - y1), num(*x2), num(ph - y2));
                    paint(&mut s, None, Some(*stroke));
                }
                Item::Path { segs, fill, stroke } => {
                    path_ops(&mut s, segs, ph);
                    paint(&mut s, *fill, *stroke);
                }
                Item::Image { x, y, w: iw, h: ih, key } => {
                    if !image_ids.contains_key(key) {
                        let id = match out.images.get(key).map(|b| load_image(b)) {
                            Some(Img::Jpeg { w: jw, h: jh, comps, data }) => {
                                let id = w.reserve();
                                let cs = if comps == 1 { "/DeviceGray" } else { "/DeviceRGB" };
                                w.stream(
                                    id,
                                    &format!(
                                        "<< /Type /XObject /Subtype /Image /Width {jw} /Height {jh} /ColorSpace {cs} /BitsPerComponent 8 /Filter /DCTDecode >>"
                                    ),
                                    &data,
                                    false,
                                );
                                Some(id)
                            }
                            Some(Img::Raw { w: rw, h: rh, rgb, alpha }) => {
                                let smask = alpha.map(|a| {
                                    let id = w.reserve();
                                    w.stream(
                                        id,
                                        &format!("<< /Type /XObject /Subtype /Image /Width {rw} /Height {rh} /ColorSpace /DeviceGray /BitsPerComponent 8 >>"),
                                        &a,
                                        true,
                                    );
                                    id
                                });
                                let id = w.reserve();
                                let sm = smask.map(|i| format!(" /SMask {i} 0 R")).unwrap_or_default();
                                w.stream(
                                    id,
                                    &format!("<< /Type /XObject /Subtype /Image /Width {rw} /Height {rh} /ColorSpace /DeviceRGB /BitsPerComponent 8{sm} >>"),
                                    &rgb,
                                    true,
                                );
                                Some(id)
                            }
                            _ => None,
                        };
                        let idx = image_ids.len();
                        image_ids.insert(key.clone(), (idx, id));
                    }
                    match image_ids[key] {
                        (idx, Some(_)) => {
                            images_used.insert(key.clone());
                            let _ = writeln!(s, "q {} 0 0 {} {} {} cm /Im{} Do Q", num(*iw), num(*ih), num(*x), num(ph - y - ih), idx);
                        }
                        (_, None) => {
                            bad_images += 1;
                            let _ = writeln!(s, "{} {} {} {} re", num(*x), num(ph - y - ih), num(*iw), num(*ih));
                            paint(&mut s, Some(0xEEEEEE), Some(Stroke::solid(0x999999, 0.5)));
                        }
                    }
                }
                Item::Link { x, y, w: lw, h: lh, url } => {
                    annots.push(format!(
                        "<< /Type /Annot /Subtype /Link /Rect [{} {} {} {}] /Border [0 0 0] /A << /S /URI /URI {} >> >>",
                        num(*x),
                        num(ph - y - lh),
                        num(x + lw),
                        num(ph - y),
                        pdf_string(url.as_bytes())
                    ));
                }
                Item::Clip { x, y, w: cw, h: ch } => {
                    let _ = writeln!(s, "q {} {} {} {} re W n", num(*x), num(ph - y - ch), num(*cw), num(*ch));
                }
                Item::Unclip => s.push_str("Q\n"),
            }
        }
        out.pages[pi].items = items;
        let content = w.reserve();
        w.stream(content, "<< >>", s.as_bytes(), true);
        for f in &fonts_used {
            if !font_ids.contains_key(f) {
                let id = w.reserve();
                font_ids.insert(*f, id);
            }
        }
        let mut res = String::from("<< /Font <<");
        for f in &fonts_used {
            let _ = write!(res, " /F{} {} 0 R", f, font_ids[f]);
        }
        res.push_str(" >>");
        if !images_used.is_empty() {
            res.push_str(" /XObject <<");
            for k in &images_used {
                if let Some((idx, Some(id))) = image_ids.get(k) {
                    let _ = write!(res, " /Im{idx} {id} 0 R");
                }
            }
            res.push_str(" >>");
        }
        res.push_str(" >>");
        let mut annot_refs = Vec::new();
        for a in annots {
            let id = w.reserve();
            w.obj(id, &a);
            annot_refs.push(format!("{id} 0 R"));
        }
        let page = w.reserve();
        let annots = if annot_refs.is_empty() { String::new() } else { format!(" /Annots [{}]", annot_refs.join(" ")) };
        w.obj(
            page,
            &format!("<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {} {}] /Resources {res} /Contents {content} 0 R{annots} >>", num(pw), num(ph)),
        );
        page_ids.push(page);
    }
    // Fonts.
    for (&f, &id) in &font_ids {
        if f < STD_COUNT {
            w.obj(id, &format!("<< /Type /Font /Subtype /Type1 /BaseFont /{} /Encoding /WinAnsiEncoding >>", font::std_name(f)));
            continue;
        }
        let face = &out.fonts.faces[f - STD_COUNT];
        let used: BTreeSet<u16> = face.used.keys().copied().collect();
        let base = format!("{}+{}", subset_tag(&used, &face.name), name(&face.name));
        let upem = face.upem;
        let ft = face.face();
        let bbox = ft.global_bounding_box();
        let sc = |v: i16| num(v as f32 * 1000.0 / upem);
        // Widths.
        let mut wtxt = String::from("[");
        for g in &used {
            let adv = ft.glyph_hor_advance(ttf_parser::GlyphId(*g)).unwrap_or(0) as f32 * 1000.0 / upem;
            let _ = write!(wtxt, " {g} [{}]", num(adv));
        }
        wtxt.push_str(" ]");
        // ToUnicode.
        let mut cmap = String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n");
        let pairs: Vec<(&u16, &char)> = face.used.iter().collect();
        for chunk in pairs.chunks(100) {
            let _ = writeln!(cmap, "{} beginbfchar", chunk.len());
            for (g, c) in chunk {
                let mut u = String::new();
                let mut buf = [0u16; 2];
                for x in c.encode_utf16(&mut buf) {
                    let _ = write!(u, "{x:04X}");
                }
                let _ = writeln!(cmap, "<{:04X}> <{u}>", g);
            }
            cmap.push_str("endbfchar\n");
        }
        cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
        let sub = font::subset(face, &used);
        let tu = w.reserve();
        w.stream(tu, "<< >>", cmap.as_bytes(), true);
        let file = match &sub {
            Some(data) => {
                let id = w.reserve();
                w.stream(id, &format!("<< /Length1 {} >>", data.len()), data, true);
                Some(id)
            }
            None => None,
        };
        let fd = w.reserve();
        let ff = file.map(|i| format!(" /FontFile2 {i} 0 R")).unwrap_or_default();
        w.obj(
            fd,
            &format!(
                "<< /Type /FontDescriptor /FontName /{base} /Flags 4 /FontBBox [{} {} {} {}] /ItalicAngle 0 /Ascent {} /Descent {} /CapHeight {} /StemV 80{ff} >>",
                sc(bbox.x_min),
                sc(bbox.y_min),
                sc(bbox.x_max),
                sc(bbox.y_max),
                num(face.ascent * 1000.0),
                num(-face.descent * 1000.0),
                num(face.ascent * 700.0)
            ),
        );
        let cid = w.reserve();
        w.obj(cid, &format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{base} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {fd} 0 R /DW 1000 /W {wtxt} /CIDToGIDMap /Identity >>"));
        w.obj(id, &format!("<< /Type /Font /Subtype /Type0 /BaseFont /{base} /Encoding /Identity-H /DescendantFonts [{cid} 0 R] /ToUnicode {tu} 0 R >>"));
    }
    if bad_images > 0 {
        out.warnings.push(format!("{bad_images} image(s) could not be decoded (only PNG and JPEG are supported) and were drawn as grey boxes"));
    }
    let kids: Vec<String> = page_ids.iter().map(|p| format!("{p} 0 R")).collect();
    w.obj(pages_id, &format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), page_ids.len()));
    w.obj(catalog, &format!("<< /Type /Catalog /Pages {pages_id} 0 R >>"));
    let title = if out.title.is_empty() { String::new() } else { format!(" /Title {}", text_string(&out.title)) };
    w.obj(info, &format!("<< /Producer (tinyoffice){title} >>"));
    let xref = w.buf.len();
    let mut x = format!("xref\n0 {}\n0000000000 65535 f \n", w.offsets.len() + 1);
    for o in &w.offsets {
        let _ = writeln!(x, "{o:010} 00000 n ");
    }
    let _ = write!(x, "trailer\n<< /Size {} /Root {catalog} 0 R /Info {info} 0 R >>\nstartxref\n{xref}\n%%EOF\n", w.offsets.len() + 1);
    w.buf.extend_from_slice(x.as_bytes());
    Ok(w.buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{font::FontSet, Page};

    #[test]
    fn minimal_pdf() {
        let mut out = Output::new(FontSet::standard_only());
        out.pages.push(Page::new(200.0, 100.0));
        out.text(0, 10.0, 20.0, 12.0, font::Style::new(font::Family::Sans, false, false), 0, "Hi (there) é");
        let pdf = write(&mut out).unwrap();
        let s = String::from_utf8_lossy(&pdf);
        assert!(s.starts_with("%PDF-1.7"));
        assert!(s.contains("/BaseFont /Helvetica /Encoding /WinAnsiEncoding"));
        assert!(s.ends_with("%%EOF\n"));
        // Same input, same bytes.
        let mut out2 = Output::new(FontSet::standard_only());
        out2.pages.push(Page::new(200.0, 100.0));
        out2.text(0, 10.0, 20.0, 12.0, font::Style::new(font::Family::Sans, false, false), 0, "Hi (there) é");
        assert_eq!(pdf, write(&mut out2).unwrap());
    }
}
