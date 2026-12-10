//! SVG output for rendered pages. Text stays text (with font fallbacks
//! named in `font-family`); images are embedded as data URIs.

use super::font::{std_style, Family, STD_COUNT};
use super::pdf::num;
use super::{Item, Output, Seg, Stroke};
use std::fmt::Write;

fn esc(s: &str) -> String {
    let mut o = String::new();
    crate::xml::escape_attr(s, &mut o);
    o
}

fn color(c: u32) -> String {
    format!("#{:06x}", c & 0xFFFFFF)
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len() * 4 / 3 + 4);
    for ch in data.chunks(3) {
        let b = [ch[0], *ch.get(1).unwrap_or(&0), *ch.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if ch.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if ch.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

fn stroke_attr(s: &Stroke) -> String {
    let mut a = format!(" stroke=\"{}\" stroke-width=\"{}\"", color(s.color), num(s.width));
    if let Some(d) = s.dash {
        let _ = write!(a, " stroke-dasharray=\"{} {}\"", num(d), num(d));
    }
    a
}

fn path_d(segs: &[Seg]) -> String {
    let mut d = String::new();
    for s in segs {
        match *s {
            Seg::M(x, y) => {
                let _ = write!(d, "M{} {}", num(x), num(y));
            }
            Seg::L(x, y) => {
                let _ = write!(d, "L{} {}", num(x), num(y));
            }
            Seg::C(a, b, c, e, f, g) => {
                let _ = write!(d, "C{} {} {} {} {} {}", num(a), num(b), num(c), num(e), num(f), num(g));
            }
            Seg::Z => d.push('Z'),
        }
    }
    d
}

pub fn write(out: &mut Output, page: usize) -> String {
    let p = &out.pages[page];
    let mut s = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{}pt\" height=\"{}pt\" viewBox=\"0 0 {} {}\">\n<rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/>\n",
        num(p.width),
        num(p.height),
        num(p.width),
        num(p.height)
    );
    let mut clip_id = 0;
    let mut depth = 0;
    for it in &p.items {
        match it {
            Item::Text { x, y, size, font, text, color: c } => {
                let (family, weight, style) = if *font < STD_COUNT {
                    let st = std_style(*font);
                    let fam = match st.family {
                        Family::Sans => "Helvetica, Arial, 'Liberation Sans', sans-serif",
                        Family::Serif => "'Times New Roman', Times, 'Liberation Serif', serif",
                        Family::Mono => "'Courier New', Courier, 'Liberation Mono', monospace",
                    };
                    (fam.to_string(), st.bold, st.italic)
                } else {
                    let f = &out.fonts.faces[font - STD_COUNT];
                    (format!("'{}', sans-serif", f.name.replace('\'', "")), false, false)
                };
                // Pin the advance so the line matches the PDF layout.
                let wdt = out.fonts.width(*font, text, *size);
                let _ = writeln!(
                    s,
                    "<text x=\"{}\" y=\"{}\" font-family=\"{}\" font-size=\"{}\"{}{} fill=\"{}\" textLength=\"{}\" lengthAdjust=\"spacingAndGlyphs\" xml:space=\"preserve\">{}</text>",
                    num(*x),
                    num(*y),
                    family,
                    num(*size),
                    if weight { " font-weight=\"bold\"" } else { "" },
                    if style { " font-style=\"italic\"" } else { "" },
                    color(*c),
                    num(wdt),
                    esc(text)
                );
            }
            Item::Rect { x, y, w, h, fill, stroke } => {
                let f = fill.map(color).unwrap_or_else(|| "none".into());
                let st = stroke.map(|s| stroke_attr(&s)).unwrap_or_default();
                let _ = writeln!(s, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{f}\"{st}/>", num(*x), num(*y), num(*w), num(*h));
            }
            Item::Line { x1, y1, x2, y2, stroke } => {
                let _ = writeln!(s, "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"{}/>", num(*x1), num(*y1), num(*x2), num(*y2), stroke_attr(stroke));
            }
            Item::Path { segs, fill, stroke } => {
                let f = fill.map(color).unwrap_or_else(|| "none".into());
                let st = stroke.map(|s| stroke_attr(&s)).unwrap_or_default();
                let _ = writeln!(s, "<path d=\"{}\" fill=\"{f}\"{st}/>", path_d(segs));
            }
            Item::Image { x, y, w, h, key } => {
                if let Some(b) = out.images.get(key) {
                    let ct = crate::image::sniff(b).content_type();
                    let _ = writeln!(
                        s,
                        "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" xlink:href=\"data:{ct};base64,{}\"/>",
                        num(*x),
                        num(*y),
                        num(*w),
                        num(*h),
                        base64(b)
                    );
                }
            }
            Item::Link { x, y, w, h, url } => {
                let _ = writeln!(
                    s,
                    "<a xlink:href=\"{}\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"transparent\"/></a>",
                    esc(url),
                    num(*x),
                    num(*y),
                    num(*w),
                    num(*h)
                );
            }
            Item::Clip { x, y, w, h } => {
                clip_id += 1;
                depth += 1;
                let _ = writeln!(
                    s,
                    "<clipPath id=\"c{clip_id}\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/></clipPath><g clip-path=\"url(#c{clip_id})\">",
                    num(*x),
                    num(*y),
                    num(*w),
                    num(*h)
                );
            }
            Item::Unclip => {
                if depth > 0 {
                    depth -= 1;
                    s.push_str("</g>\n");
                }
            }
        }
    }
    for _ in 0..depth {
        s.push_str("</g>\n");
    }
    s.push_str("</svg>\n");
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn b64() {
        assert_eq!(super::base64(b"Man"), "TWFu");
        assert_eq!(super::base64(b"Ma"), "TWE=");
        assert_eq!(super::base64(b"M"), "TQ==");
    }
}
