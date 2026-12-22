"""Build a synthetic contract scan with a signature, for testing remove-signature.py."""
from pathlib import Path

import cv2
import numpy as np

OUT = Path("test-output/signature-removal")
OUT.mkdir(parents=True, exist_ok=True)

H, W = 1200, 900
rng = np.random.default_rng(3)

paper = np.full((H, W, 3), 246, np.uint8).astype(np.float32)
paper += rng.normal(0, 2.6, (H, W, 3)).astype(np.float32)          # grain
yy = np.linspace(-1, 1, H)[:, None, None]
xx = np.linspace(-1, 1, W)[None, :, None]
paper += 6 * yy + 4 * xx                                            # uneven light
paper = np.clip(paper, 0, 255).astype(np.uint8)

img = paper.copy()

# printed contract body
lines = [
    "SERVICE AGREEMENT",
    "",
    "Party A: ____________________      Party B: ____________________",
    "Address: ___________________      Address: ___________________",
    "",
    "1. Scope of work: the supplier shall deliver the agreed services.",
    "2. Payment terms: 30 days after the invoice date.",
    "3. Confidentiality: both parties shall keep this agreement secret.",
    "4. Term: effective from the date of signature below.",
    "",
    "Signed by Party A:                             Signed by Party B:",
]
y = 90
for line in lines:
    cv2.putText(img, line, (70, y), cv2.FONT_HERSHEY_SIMPLEX, 0.62, (28, 28, 32), 1, cv2.LINE_AA)
    y += 34

# hand-written signature (blue-black pen, curved strokes)
sig = np.zeros((H, W), np.uint8)
pts = []
for i, t in enumerate(np.linspace(0, 6.2 * np.pi, 420)):
    x = 120 + i * 1.05 + 26 * np.sin(1.7 * t) + 9 * np.sin(5.3 * t)
    yv = 1105 + 34 * np.sin(t * 1.15) + 13 * np.cos(3.1 * t)
    pts.append((int(x), int(yv)))
for a, b in zip(pts, pts[1:]):
    cv2.line(sig, a, b, 255, 3, cv2.LINE_AA)
cv2.line(sig, (150, 1112), (470, 1096), 255, 2, cv2.LINE_AA)       # underline flourish

ink = (sig > 0) & (rng.random((H, W)) > 0.06)                       # pen skip
img[ink] = np.array([96, 52, 30], np.uint8)                          # dark blue pen
soft = cv2.GaussianBlur(sig, (0, 0), 1.1) / 255.0
blend = (soft * 0.35)[:, :, None]
img = np.clip(img.astype(np.float32) * (1 - blend) +
              np.array([96, 52, 30], np.float32) * blend, 0, 255).astype(np.uint8)

cv2.imwrite(str(OUT / "contract.png"), img)
cv2.imwrite(str(OUT / "contract.jpg"), img, [int(cv2.IMWRITE_JPEG_QUALITY), 88])
print("fixture:", OUT / "contract.png", img.shape)
print("signature bbox: x=100..500 y=1060..1150")
