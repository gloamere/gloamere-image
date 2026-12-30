//! Structured clipboard output and candidate detection on an existing OCR result.
use super::{Document, Line, Result, Zone, invalid};
use crate::{
    Cancellation,
    memory::{self, Pixels},
};
use regex::Regex;
use std::sync::LazyLock;

fn rows(doc: &Document) -> Vec<Vec<&Line>> {
    let mut lines: Vec<_> = doc
        .lines
        .iter()
        .filter(|l| !l.text.trim().is_empty())
        .collect();
    lines.sort_by_key(|l| l.bounds.y + l.bounds.h / 2);
    let mut rows: Vec<Vec<&Line>> = Vec::new();
    for line in lines {
        let r = line.bounds;
        if let Some(last) = rows.last_mut() {
            let a = last[0].bounds;
            if r.bottom().min(a.bottom()).saturating_sub(r.y.max(a.y)) * 2 >= a.h.min(r.h) {
                last.push(line);
                continue;
            }
        }
        rows.push(vec![line]);
    }
    for cells in &mut rows {
        cells.sort_by_key(|l| l.bounds.x);
    }
    rows
}
/// Use the densest row as anchors. Empty columns survive short rows.
pub fn table(doc: &Document) -> Vec<Vec<String>> {
    let rows = rows(doc);
    let Some(seed) = rows.iter().max_by_key(|r| r.len()) else {
        return vec![];
    };
    let anchors = seed.iter().take(64).map(|l| l.bounds).collect::<Vec<_>>();
    let mut result = Vec::new();
    for row in rows {
        let mut cells = vec![String::new(); anchors.len()];
        let mut next = 0;
        let n = row.len();
        for (i, line) in row.iter().enumerate() {
            let x = line.bounds.x;
            let mid = x + line.bounds.w / 2;
            let index = anchors
                .iter()
                .enumerate()
                .skip(next)
                .take(
                    anchors
                        .len()
                        .saturating_sub(next + n.saturating_sub(i + 1))
                        .max(1),
                )
                .min_by_key(|(_, a)| x.abs_diff(a.x).min(mid.abs_diff(a.x + a.w / 2)))
                .map(|(j, _)| j)
                .unwrap_or(anchors.len() - 1);
            let value = &mut cells[index];
            if !value.is_empty() {
                value.push(' ');
            }
            value.push_str(line.text.trim());
            next = (index + 1).min(anchors.len() - 1);
        }
        result.push(cells);
    }
    result
}

pub fn tsv<'a>(rows: impl IntoIterator<Item = &'a Vec<String>>) -> String {
    rows.into_iter()
        .map(|row| {
            row.iter()
                .map(|s| {
                    let clean = s.replace(['\r', '\n', '\t'], " ");
                    let value = clean.trim_start_matches(|c: char| {
                        c.is_whitespace() || c.is_control() || c == '\u{feff}'
                    });
                    if value.starts_with(['=', '@', '+', '-'])
                        || (value.len() > 10 || value.len() > 1 && value.starts_with('0'))
                            && value.bytes().all(|c| c.is_ascii_digit())
                    {
                        format!("'{clean}")
                    } else {
                        clean
                    }
                })
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}

pub fn outline(doc: &Document) -> String {
    let mut heights = doc.lines.iter().map(|l| l.bounds.h).collect::<Vec<_>>();
    heights.sort_unstable();
    let median = heights.get(heights.len() / 2).copied().unwrap_or(1).max(1);
    let mut output = vec![];
    for line in &doc.lines {
        let text = line.text.trim();
        let prefix = if line.bounds.h * 4 >= median * 5 && text.chars().count() <= 52 {
            "## "
        } else if text.starts_with(['•', '·', '●', '◦', '▪', '-']) {
            "- "
        } else {
            ""
        };
        let body = if prefix == "- " {
            text.chars()
                .next()
                .map_or(text, |c| text[c.len_utf8()..].trim_start())
        } else {
            text
        };
        output.push(format!("{prefix}{body}"));
    }
    output.join("\n")
}
pub fn columns(doc: &Document) -> String {
    let mut lines = doc.lines.iter().collect::<Vec<_>>();
    if lines.len() < 4 {
        return doc.flow(super::Layout::Lines).text;
    }
    let mut lefts = lines.iter().map(|l| l.bounds.x).collect::<Vec<_>>();
    lefts.sort_unstable();
    let height = (lines.iter().map(|l| l.bounds.h).sum::<u32>() / lines.len() as u32).max(2);
    let split = lefts
        .windows(2)
        .enumerate()
        .filter(|(i, _)| *i > 0 && i + 2 < lines.len())
        .max_by_key(|(_, w)| w[1] - w[0])
        .filter(|(_, w)| w[1] - w[0] > height * 4)
        .map(|(_, w)| w[1]);
    let Some(mid) = split else {
        return doc.flow(super::Layout::Paragraphs).text;
    };
    let spans = |l: &&Line| l.bounds.x < mid && l.bounds.right() > mid + height;
    let mut out = Vec::new();
    let mut start = 0;
    lines.sort_by_key(|l| l.bounds.y + l.bounds.h / 2);
    for i in 0..=lines.len() {
        if i < lines.len() && !spans(&lines[i]) {
            continue;
        }
        for right in [false, true] {
            let col = lines[start..i]
                .iter()
                .filter(|l| (l.bounds.x >= mid) == right)
                .map(|l| (*l).clone())
                .collect::<Vec<_>>();
            if !col.is_empty() {
                out.push(
                    Document::from_lines(col)
                        .flow(super::Layout::Paragraphs)
                        .text,
                );
            }
        }
        if i < lines.len() {
            out.push(lines[i].text.clone());
        }
        start = i + 1;
    }
    out.join("\n\n")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub kind: &'static str,
    pub text: String,
    pub zone: Zone,
    pub mask: bool,
}
static RULES: LazyLock<Vec<(&str, Regex, bool)>> = LazyLock::new(|| {
    [
        (
            "证件号",
            r"(?i)[1-9]\d{5}(?:18|19|20)\d{2}(?:0[1-9]|1[0-2])(?:[012]\d|3[01])\d{3}[\dx]",
            true,
        ),
        (
            "手机",
            r"(?:\+?86[- ]?)?1[3-9][0-9][- ]?[0-9]{4}[- ]?[0-9]{4}",
            true,
        ),
        ("邮箱", r"(?i)[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,20}", true),
        (
            "网址",
            r#"(?i)(?:https?://|www\.)[a-z0-9._~:/?#@!$&'()*+,;=%-]+"#,
            false,
        ),
        (
            "日期",
            r"(?:19|20)[0-9]{2}[-./年][01]?[0-9][-./月][0-3]?[0-9]日?",
            false,
        ),
        (
            "金额",
            r"(?:[￥¥$€]\s*[0-9,]+(?:\.[0-9]+)?|[0-9,]+(?:\.[0-9]+)?\s*(?:元|万元|美元))",
            false,
        ),
    ]
    .into_iter()
    .map(|(kind, pat, mask)| (kind, Regex::new(pat).unwrap(), mask))
    .collect()
});

pub fn extract(doc: &Document) -> Vec<Finding> {
    let mut out = vec![];
    for line in &doc.lines {
        let offsets = line.text.char_indices().map(|(i, _)| i).collect::<Vec<_>>();
        let mut used = Vec::<std::ops::Range<usize>>::new();
        for (kind, re, mask) in RULES.iter() {
            for hit in re.find_iter(&line.text) {
                if used
                    .iter()
                    .any(|r| r.start < hit.end() && hit.start() < r.end)
                {
                    continue;
                }
                let start = offsets.partition_point(|&p| p < hit.start());
                let end = offsets.partition_point(|&p| p < hit.end());
                let Some(zone) = line
                    .glyphs
                    .get(start..end)
                    .and_then(|g| g.iter().copied().reduce(Zone::union))
                else {
                    continue;
                };
                used.push(hit.range());
                let margin = (zone.h / 6).max(3);
                out.push(Finding {
                    kind,
                    text: hit.as_str().to_owned(),
                    zone: Zone::new(
                        zone.x.saturating_sub(margin),
                        zone.y.saturating_sub(margin),
                        zone.w + margin * 2,
                        zone.h + margin * 2,
                    ),
                    mask: *mask,
                });
                if out.len() >= 512 {
                    return out;
                }
            }
        }
    }
    out
}

pub fn cover(source: &Pixels, regions: &[Zone], token: &Cancellation) -> Result<Pixels> {
    if regions.is_empty() {
        return Err(invalid("请先勾选需要遮盖的项目"));
    }
    let mut res = memory::reserve(memory::rgba_bytes(source.width(), source.height()))?;
    let mut image = (**source).clone();
    for area in regions {
        let area = area
            .clipped(image.dimensions().into())
            .ok_or_else(|| invalid("遮盖范围无效"))?;
        for y in area.y..area.bottom() {
            token.check()?;
            for x in area.x..area.right() {
                image.put_pixel(x, y, image::Rgba([20, 22, 24, 255]));
            }
        }
    }
    Pixels::from_reserved(image, &mut res)
}

pub fn qr(text: &str, size: u32) -> Result<Pixels> {
    use rxing::{BarcodeFormat, EncodeHints, Writer, qrcode::QRCodeWriter};
    if text.trim().is_empty() || text.len() > 2200 || !(188..=2048).contains(&size) {
        return Err(invalid("请填写内容，最多 2200 个 UTF-8 字节"));
    }
    let hints = EncodeHints {
        CharacterSet: Some("UTF-8".into()),
        ..Default::default()
    };
    let code = QRCodeWriter
        .encode_with_hints(
            text,
            &BarcodeFormat::QR_CODE,
            size as i32,
            size as i32,
            &hints,
        )
        .map_err(|_| invalid("无法生成二维码，请缩短内容"))?;
    let image = image::RgbaImage::from_fn(code.getWidth(), code.getHeight(), |x, y| {
        let l = if code.get(x, y) { 0 } else { 255 };
        image::Rgba([l, l, l, 255])
    });
    Pixels::from_image(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plain(text: &str, x: u32, y: u32) -> Line {
        Line::plain(text, Zone::new(x, y, 100, 20))
    }
    #[test]
    fn tsv_protects_leading_zeros_and_retains_decimal_amounts() {
        let data = [vec![
            "00356".into(),
            "0".into(),
            "0.125".into(),
            "12345678901".into(),
            " =A1".into(),
        ]];
        assert_eq!(tsv(&data), "'00356\t0\t0.125\t'12345678901\t' =A1");
    }

    #[test]
    fn table_preserves_empty_cells_and_escapes_sheet_formulas() {
        let doc = Document::from_lines(vec![
            plain("名称", 0, 0),
            plain("数量", 180, 1),
            plain("总价", 360, 0),
            plain("仪器", 0, 30),
            plain(" =SUM(C3)", 360, 31),
        ]);
        assert_eq!(tsv(&table(&doc)), "名称\t数量\t总价\r\n仪器\t\t'=SUM(C3)");
    }
    #[test]
    fn finds_private_fields_without_exposing_source_pixels_in_covered_copy() {
        let doc = Document::from_lines(vec![
            plain("电话 13812345678", 5, 5),
            plain("2026-11-23", 5, 30),
            plain("a@b.com", 4, 60),
        ]);
        let findings = extract(&doc);
        assert_eq!(findings.iter().filter(|f| f.mask).count(), 2);
        let src = Pixels::from_image(image::RgbaImage::new(105, 84)).unwrap();
        let dst = cover(&src, &[findings[0].zone], &Cancellation::default()).unwrap();
        assert_eq!(dst.get_pixel(72, 12).0, [20, 22, 24, 255]);
        assert_eq!(src.get_pixel(72, 12).0, [0; 4]);
        assert_eq!(dst.get_pixel(3, 73).0, [0; 4]);
    }
    #[test]
    fn qr_round_trip_handles_chinese_and_never_opens_urls() {
        let value = "选字 / Image 2026";
        let img = qr(value, 512).unwrap();
        assert!(
            super::super::codes::scan(&img)
                .codes
                .iter()
                .any(|c| c.value == value)
        );
        assert!(qr("", 512).is_err());
    }
}
