use super::{Code, Document, Zone};
use image::{GrayImage, RgbaImage, imageops};
use rxing::{BarcodeFormat, RXingResult, helpers};

pub fn scan(img: &RgbaImage) -> Document {
    let mut gray = imageops::grayscale(img);
    if gray.width().max(gray.height()) > 3400 {
        let scale = 3400. / gray.width().max(gray.height()) as f32;
        gray = imageops::thumbnail(
            &gray,
            ((gray.width() as f32 * scale) as u32).max(1),
            ((gray.height() as f32 * scale) as u32).max(1),
        );
    }
    let mut doc = Document::default();
    for inverted in [false, true] {
        if inverted {
            if !doc.codes.is_empty() {
                break;
            }
            imageops::invert(&mut gray);
        }
        let (w, h) = gray.dimensions();
        let mut hits =
            helpers::detect_multiple_in_luma(gray.as_raw().clone(), w, h).unwrap_or_default();
        // A wide barcode can cross the recursive reader's split. Look for each
        // symbology independently when the first pass found only one family.
        if !hits
            .iter()
            .any(|v| *v.getBarcodeFormat() == BarcodeFormat::QR_CODE)
            && let Ok(hit) =
                helpers::detect_in_luma_slice(gray.as_raw(), w, h, Some(BarcodeFormat::QR_CODE))
        {
            hits.push(hit);
        }
        if !hits
            .iter()
            .any(|v| *v.getBarcodeFormat() != BarcodeFormat::QR_CODE)
            && let Some(hit) = linear(&gray)
        {
            hits.push(hit);
        }
        for hit in hits {
            let value = hit.getText().trim_matches('\0');
            if value.is_empty() || doc.codes.iter().any(|c| c.value == value) {
                continue;
            }
            if doc.codes.len() >= 32 {
                doc.truncated = true;
                break;
            }
            let format = match hit.getBarcodeFormat() {
                BarcodeFormat::QR_CODE => "二维码".to_owned(),
                BarcodeFormat::CODE_128 => "Code 128".to_owned(),
                BarcodeFormat::CODE_39 => "Code 39".to_owned(),
                other => format!("{other:?}").replace('_', "-"),
            };
            doc.codes.push(Code {
                format,
                value: value.into(),
                bounds: bounds(&hit, &gray, img.dimensions()),
            });
        }
    }
    doc.codes.sort_by_key(|c| (c.bounds.y, c.bounds.x));
    doc
}

fn linear(gray: &GrayImage) -> Option<RXingResult> {
    use BarcodeFormat::*;
    let mut hints = rxing::DecodeHints {
        PossibleFormats: Some(
            [
                EAN_8, EAN_13, UPC_A, UPC_E, CODE_39, CODE_93, CODE_128, ITF, CODABAR,
            ]
            .into(),
        ),
        ..Default::default()
    };
    helpers::detect_in_luma_slice_with_hints(
        gray.as_raw(),
        gray.width(),
        gray.height(),
        None,
        &mut hints,
    )
    .ok()
}

fn bounds(hit: &RXingResult, gray: &GrayImage, (w, h): (u32, u32)) -> Zone {
    let all = Zone::new(0, 0, w, h);
    let Some(r) = hit
        .getPoints()
        .iter()
        .map(|p| {
            Zone::new(
                (p.x * w as f32 / gray.width() as f32) as u32,
                (p.y * h as f32 / gray.height() as f32) as u32,
                1,
                1,
            )
        })
        .reduce(Zone::union)
    else {
        return all;
    };
    // A 1D decoder reports points on one successful scanline, which may
    // be near an edge. Trace the bars before drawing the selection frame.
    if r.h < 3 && r.w > 16 {
        let (gw, gh) = gray.dimensions();
        let sx = |x: u32| (u64::from(x) * u64::from(gw) / u64::from(w)) as u32;
        let band = |y: u32| {
            let lo = sx(r.x).min(gw - 1);
            let hi = sx(r.right()).min(gw);
            let transitions = (lo + 1..hi)
                .filter(|&x| (gray.get_pixel(x, y)[0] < 128) != (gray.get_pixel(x - 1, y)[0] < 128))
                .count();
            transitions >= 12
        };
        let mut top = ((r.y as u64 * gh as u64 / h as u64) as u32).min(gh - 1);
        let mut end = top;
        let limit = sx(r.w).max(64);
        while top > 0 && end - top < limit && band(top - 1) {
            top -= 1;
        }
        while end < gh && end - top < limit && band(end) {
            end += 1;
        }
        if end > top + 2 {
            let pad = r.w / 10;
            let x = r.x.saturating_sub(pad);
            let y = (top * h / gh).saturating_sub(7);
            return Zone::new(x, y, r.w + 2 * pad, end * h / gh - y + 7)
                .clipped([w, h])
                .unwrap_or(all);
        }
    }
    let pad = (r.w.max(r.h) / 6).max(3);
    let x =
        r.x.saturating_sub(pad.min(if r.h < 3 { r.w / 20 } else { pad }));
    let y = r.y.saturating_sub(pad);
    Zone::new(
        x,
        y,
        r.w.saturating_add((r.x - x) * 2),
        r.h.saturating_add(pad * 2),
    )
    .clipped([w, h])
    .unwrap_or(all)
}
