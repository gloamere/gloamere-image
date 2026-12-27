#!/usr/bin/env python3
"""Remove a signature (or any ink/annotation) from a scanned document.

Pipeline
--------
1. build a stroke mask  (--mask file | --rect x,y,w,h | --auto inside a ROI)
2. structural fill      (cv2.inpaint: TELEA / NS / mixed)
3. paper flattening     (local paper colour estimate replaces the fill)
4. grain matching       (Gaussian noise with sigma measured on untouched paper)
5. feathered composite back into the original

Examples
--------
# auto-detect dark ink inside the signature box
python scripts/remove-signature.py in.png -o out.png --rect 820,1180,420,160 --auto

# hand-drawn mask produced in any editor (white = erase)
python scripts/remove-signature.py in.png -o out.png --mask sigmask.png

# several boxes, keep output as lossless PNG, write a debug mask + preview
python scripts/remove-signature.py in.png -o out.png \
    --rect 100,200,300,80 --rect 150,900,320,90 --debug-mask mask.png --preview cmp.png
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

import cv2
import numpy as np


# --------------------------------------------------------------------------- #
# io
# --------------------------------------------------------------------------- #
def load_image(path: Path) -> tuple[np.ndarray, np.ndarray | None]:
    raw = cv2.imread(str(path), cv2.IMREAD_UNCHANGED)
    if raw is None:
        sys.exit(f"cannot read image: {path}")
    if raw.dtype == np.uint16:
        raw = (raw / 257.0).round().astype(np.uint8)
    if raw.ndim == 3 and raw.shape[2] == 4:
        return raw[:, :, :3].copy(), raw[:, :, 3].copy()
    if raw.ndim == 2:
        raw = cv2.cvtColor(raw, cv2.COLOR_GRAY2BGR)
    return raw, None


def save_image(path: Path, bgr: np.ndarray, alpha: np.ndarray | None, quality: int) -> None:
    out = bgr if alpha is None else np.dstack([bgr, alpha])
    path.parent.mkdir(parents=True, exist_ok=True)
    ext = path.suffix.lower()
    jpeg = ext in (".jpg", ".jpeg")
    params = [int(cv2.IMWRITE_JPEG_QUALITY), quality] if jpeg else []
    try:
        ok, encoded = cv2.imencode(ext, bgr if jpeg else out, params)
        if not ok:
            sys.exit(f"cannot encode image: {path}")
        with path.open("xb") as dest:
            dest.write(encoded.tobytes())
    except (cv2.error, OSError) as error:
        sys.exit(f"cannot save {path}: {error}")


# --------------------------------------------------------------------------- #
# mask building
# --------------------------------------------------------------------------- #
def parse_rects(values: list[str], shape: tuple[int, int]) -> np.ndarray:
    h, w = shape
    mask = np.zeros((h, w), np.uint8)
    for v in values:
        try:
            x, y, rw, rh = (int(float(n)) for n in v.split(","))
        except (ValueError, OverflowError):
            sys.exit(f"bad --rect '{v}', expected x,y,w,h")
        x0, y0 = max(0, x), max(0, y)
        x1, y1 = min(w, x + rw), min(h, y + rh)
        if x1 <= x0 or y1 <= y0:
            sys.exit(f"empty or out-of-bounds rectangle: {v}")
        mask[y0:y1, x0:x1] = 255
    return mask


def load_mask(path: Path, shape: tuple[int, int]) -> np.ndarray:
    m = cv2.imread(str(path), cv2.IMREAD_GRAYSCALE)
    if m is None:
        sys.exit(f"cannot read mask: {path}")
    if m.shape != shape:
        m = cv2.resize(m, (shape[1], shape[0]), interpolation=cv2.INTER_NEAREST)
    return np.where(m > 127, 255, 0).astype(np.uint8)


def ink_mask(bgr: np.ndarray, roi: np.ndarray, delta: int, colored: bool) -> np.ndarray:
    """Dark and/or saturated pixels relative to the local paper colour."""
    roi_px = roi > 0
    if not roi_px.any():
        return np.zeros(roi.shape, np.uint8)

    lab = cv2.cvtColor(bgr, cv2.COLOR_BGR2LAB).astype(np.int16)
    l_chan = lab[:, :, 0]

    paper_l = float(np.median(l_chan[roi_px]))
    ink = (l_chan < paper_l - delta) & roi_px

    if colored:  # blue / red pen
        chroma = np.abs(lab[:, :, 1] - np.median(lab[:, :, 1][roi_px])) + np.abs(
            lab[:, :, 2] - np.median(lab[:, :, 2][roi_px])
        )
        ink |= (chroma > 18) & roi_px

    return (ink.astype(np.uint8)) * 255


def refine_mask(mask: np.ndarray, grow: int) -> np.ndarray:
    if grow > 0:
        mask = cv2.dilate(mask, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (grow * 2 + 1,) * 2))
    # close pin-holes inside the stroke so the fill never keeps ink dots
    mask = cv2.morphologyEx(mask, cv2.MORPH_CLOSE,
                            cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (5, 5)))
    return mask


# --------------------------------------------------------------------------- #
# reconstruction
# --------------------------------------------------------------------------- #
def estimate_sigma(gray: np.ndarray, valid: np.ndarray) -> float:
    """Paper grain sigma from the untouched area (robust MAD estimate)."""
    sample = gray[valid]
    if sample.size < 4096:
        return 2.0
    sample = sample[np.random.default_rng(0).choice(sample.size, 200_000, replace=False)] \
        if sample.size > 200_000 else sample
    resid = sample.astype(np.float32) - np.median(sample)
    mad = np.median(np.abs(resid - np.median(resid)))
    return float(np.clip(1.4826 * mad, 0.4, 8.0))


def local_paper(bgr: np.ndarray, mask: np.ndarray, fallback: np.ndarray,
                ksize: int = 41) -> np.ndarray:
    """Smooth paper-colour field sampled only from pixels outside the mask."""
    m = (mask == 0).astype(np.uint8)
    src = bgr.astype(np.float32) * m[:, :, None]
    wgt = m.astype(np.float32)
    k = (ksize | 1, ksize | 1)
    num = cv2.blur(src, k)
    den = cv2.blur(wgt, k)[:, :, None]
    # A wide selection can hide every paper sample in a neighbourhood.
    return np.divide(num, den, out=fallback.copy(), where=den > 1e-6)


def reconstruct(bgr: np.ndarray, mask: np.ndarray, method: str, radius: int,
                flatten: bool, grain: bool) -> np.ndarray:
    flag = {"telea": cv2.INPAINT_TELEA, "ns": cv2.INPAINT_NS,
            "mixed": cv2.INPAINT_NS}[method]
    base_mask = (mask > 0).astype(np.uint8) * 255
    out = cv2.inpaint(bgr, base_mask, radius, flag).astype(np.float32)
    if method == "mixed":
        out = 0.5 * (out + cv2.inpaint(bgr, base_mask, radius, cv2.INPAINT_TELEA))

    if flatten:
        paper = local_paper(bgr, base_mask, out, ksize=max(31, radius * 6 + 1))
        # keep the inpainted low-frequency structure, force the paper colour
        blend = cv2.GaussianBlur(out, (0, 0), max(2.0, radius * 0.8))
        out = np.where((base_mask > 0)[:, :, None], 0.75 * paper + 0.25 * blend, out)

    if grain:
        valid = base_mask == 0
        sigma = estimate_sigma(cv2.cvtColor(bgr, cv2.COLOR_BGR2GRAY), valid)
        noise = np.random.default_rng(7).normal(0.0, sigma, out.shape).astype(np.float32)
        noise = cv2.GaussianBlur(noise, (0, 0), 0.8) * 1.6
        soft = cv2.GaussianBlur((base_mask > 0).astype(np.float32), (0, 0), 1.2)[:, :, None]
        out = out + noise * soft

    return np.clip(out, 0, 255).astype(np.uint8)


def composite(original: np.ndarray, filled: np.ndarray, mask: np.ndarray,
              feather: float) -> np.ndarray:
    a = cv2.GaussianBlur((mask > 0).astype(np.float32), (0, 0), max(feather, 0.1))[:, :, None]
    out = filled.astype(np.float32) * a + original.astype(np.float32) * (1.0 - a)
    return np.clip(out, 0, 255).astype(np.uint8)


def preview(original: np.ndarray, result: np.ndarray, mask: np.ndarray) -> np.ndarray:
    vis = original.copy()
    vis[mask > 0] = (0.35 * vis[mask > 0] + 0.65 * np.array([60, 60, 240])).astype(np.uint8)
    return np.vstack([vis, result])


# --------------------------------------------------------------------------- #
def main() -> int:
    ap = argparse.ArgumentParser(description="Remove a signature from a scanned document")
    ap.add_argument("image", type=Path)
    ap.add_argument("-o", "--out", type=Path, help="output path (.png recommended)")
    ap.add_argument("--mask", type=Path, help="external mask, white = erase")
    ap.add_argument("--rect", action="append", default=[], metavar="X,Y,W,H",
                    help="bounding box, repeatable")
    ap.add_argument("--auto", action="store_true",
                    help="inside the ROI(s), detect dark / coloured ink automatically")
    ap.add_argument("--ink-delta", type=int, default=38,
                    help="how much darker than paper counts as ink (default 38)")
    ap.add_argument("--colored-ink", action="store_true", help="also catch blue/red pen")
    ap.add_argument("--grow", type=int, default=3, help="grow mask by N px (default 3)")
    ap.add_argument("--method", choices=["telea", "ns", "mixed"], default="telea")
    ap.add_argument("--radius", type=int, default=6, help="inpaint radius (default 6)")
    ap.add_argument("--no-flatten", action="store_true", help="skip paper flattening")
    ap.add_argument("--no-grain", action="store_true", help="skip grain matching")
    ap.add_argument("--feather", type=float, default=1.2)
    ap.add_argument("--quality", type=int, default=98, help="JPEG quality")
    ap.add_argument("--debug-mask", type=Path, help="write the final mask")
    ap.add_argument("--preview", type=Path, help="write mask-overlay vs result stack")
    args = ap.parse_args()
    if not (0 <= args.grow <= 128 and 1 <= args.radius <= 128
            and 0 <= args.feather <= 128 and 1 <= args.quality <= 100
            and 0 <= args.ink_delta <= 255):
        ap.error("invalid grow, radius, feather, quality or ink threshold")
    if args.mask and args.rect:
        ap.error("choose --mask or --rect, not both")
    out = args.out or args.image.with_name(f"{args.image.stem}-clean.png")
    if args.debug_mask:
        args.debug_mask = args.debug_mask.with_suffix(".png")
    outputs = [p.resolve() for p in (out, args.debug_mask, args.preview) if p]
    if len(set(outputs)) != len(outputs) or any(p.exists() for p in outputs):
        ap.error("output paths must be distinct new files")

    bgr, alpha = load_image(args.image)
    h, w = bgr.shape[:2]

    if args.mask:
        mask = load_mask(args.mask, (h, w))
    elif args.rect:
        mask = parse_rects(args.rect, (h, w))
    else:
        ap.error("give --mask or at least one --rect")

    if args.auto:
        roi = mask
        ink = ink_mask(bgr, roi, args.ink_delta, args.colored_ink)
        mask = cv2.bitwise_and(roi, refine_mask(ink, args.grow))
    else:
        mask = refine_mask(mask, args.grow)
    if not mask.any():
        sys.exit("empty mask: no marks selected")
    if mask.all():
        sys.exit("the mask covers the entire image; no background is available")

    ys, xs = np.where(mask > 0)
    print(f"mask: {int((mask > 0).sum())} px  bbox x={xs.min()}..{xs.max()} y={ys.min()}..{ys.max()}")

    filled = reconstruct(bgr, mask, args.method, args.radius,
                         not args.no_flatten, not args.no_grain)
    result = composite(bgr, filled, mask, args.feather)

    if args.auto:
        result[roi == 0] = bgr[roi == 0]
    save_image(out, result, alpha, args.quality)
    print(f"wrote {out}")

    if args.debug_mask:
        save_image(args.debug_mask.with_suffix(".png"), cv2.cvtColor(mask, cv2.COLOR_GRAY2BGR),
                   None, 98)
        print(f"wrote {args.debug_mask}")
    if args.preview:
        save_image(args.preview, preview(bgr, result, mask), None, 95)
        print(f"wrote {args.preview}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
