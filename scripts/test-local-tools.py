"""Black-box checks for a staged UI executable. Synthetic inputs only."""
import argparse
from io import BytesIO
import json
import os
from pathlib import Path
import struct
import subprocess
import time

from PIL import Image, ImageDraw, ImageFont


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def run(exe, flag, data, profile, expected=0):
    start = time.monotonic()
    result = subprocess.run(
        [exe, flag], input=data, capture_output=True, timeout=180,
        env=dict(os.environ, LIGHT_IMAGE_SETTINGS_DIR=str(profile)),
    )
    require(result.returncode == expected, f"{flag} exited with {result.returncode}, expected {expected}")
    print(flag, round(time.monotonic() - start, 2), "seconds", f"exit={expected}", flush=True)
    return result.stdout


def check_models(exe, profile):
    def infer(data):
        output = run(exe, "--local-model-worker", data, profile)
        if not output or output[0] != 0:
            raise RuntimeError(output[1:].decode("utf-8", "replace"))
        return output[1:]

    image = Image.new("RGBA", (320, 320), "#ffffff")
    draw = ImageDraw.Draw(image)
    draw.ellipse((60, 65, 255, 255), fill="#ed4307")
    draw.ellipse((100, 100, 139, 136), fill="#ffefed")
    mask = infer(bytes([0]) + image.tobytes())
    require(len(mask) == 320 * 320, "Incorrect matte size")
    print("matte", mask[160 * 320 + 160], mask[0])
    require(mask[160 * 320 + 160] > 200 and mask[0] < 64, "Incorrect matte")

    cases = [
        (2, ["Hello, world!", "Please select an image.", "The weather is very good today.", "123.45"]),
        (1, ["你好，世界！", "请打开图片。", "今天天气很好。", "123.45"]),
    ]
    for lang, lines in cases:
        data = bytes([lang]) + json.dumps(lines, ensure_ascii=False).encode()
        translated = json.loads(infer(data))
        print(translated)
        require(len(translated) == len(lines) and translated[-1] == lines[-1], translated)
        if lang == 2:
            require("图片" in translated[1] or "图像" in translated[1], translated)
        else:
            require("open" in translated[1].lower(), translated)


def check_ocr(exe, profile, font):
    def page(value, contrast, angle):
        paper = (235, 235, 235, 255)
        im = Image.new("RGBA", (800, 186), paper)
        draw = ImageDraw.Draw(im)
        ink = (contrast,) * 3 + (255,)
        draw.text((48, 44), value, font=ImageFont.truetype(str(font), 38), fill=ink)
        draw.text((49, 113), "Image 12345", font=ImageFont.truetype(str(font), 22), fill=ink)
        if angle:
            im = im.rotate(angle, resample=Image.Resampling.BICUBIC, fillcolor=paper)
        return struct.pack("<4sBII", b"GLR1", 0, *im.size) + im.tobytes()

    tests = [("复制文字", 25, 0), ("识别测试", 167, 0), ("图片工具", 20, 4)]
    data = b"".join(page(*args) for args in tests)
    # Detector padding can put the O in Office inside the previous numeric
    # cell, where a recognizer may silently turn it into a trailing zero.
    mixed = Image.new("RGBA", (440, 178), "#fafafa")
    draw = ImageDraw.Draw(mixed)
    face = ImageFont.truetype(str(font), 25)
    for i, row in enumerate(["表格 03    Office 2026", "Sample-08 / 00138", "demo@example.com"]):
        draw.text((42, 26 + i * 38), row, font=face, fill="#222c35")
    data += struct.pack("<4sBII", b"GLR1", 0, *mixed.size) + mixed.tobytes()
    out = run(exe, "--recognition-stream", data, profile)
    checks = [(value + "Image12345", (800, 186)) for value, _, _ in tests]
    checks.append(("表格03Office2026Sample-08/00138demo@example.com", mixed.size))
    for expected, (width, height) in checks:
        size = struct.unpack("<I", out[:4])[0]
        doc = json.loads(out[4:4 + size])
        out = out[4 + size:]
        require("Ok" in doc, doc)
        lines = doc["Ok"]["lines"]
        text = " ".join(item["text"] for item in lines)
        print("OCR", text)
        require("".join(text.split()) == expected, (expected, text))
        for item in lines:
            require(len(item["text"]) == len(item["glyphs"]), item)
            for g in item["glyphs"]:
                require(0 < g["w"] <= width - g["x"] and 0 < g["h"] <= height - g["y"], g)
    require(not out, "Unexpected bytes after the last page")


def check_image_workers(exe, profile):
    # An asymmetric region with distinctive corners catches swapped axes and
    # incorrect row strides even when the worker returns the correct byte count.
    image = Image.new("RGB", (512, 256), "#423846")
    draw = ImageDraw.Draw(image)
    draw.rectangle((96, 64, 191, 159), fill="#efa842")
    draw.rectangle((192, 64, 319, 159), fill="#ce3565")
    draw.rectangle((96, 160, 191, 223), fill="#12af58")
    draw.rectangle((192, 160, 319, 223), fill="#5798fb")
    with BytesIO() as sink:
        image.save(sink, format="JPEG", quality=96, subsampling=0)
        data = sink.getvalue()
    header = struct.pack("<7I", len(data), *image.size, 105, 72, 198, 131)
    output = run(exe, "--jpeg-region", header + data, profile)
    require(len(output) == 198 * 131 * 4, "JPEG region byte count")
    decoded = Image.frombytes("RGBA", (198, 131), output)
    for x, y in [(0, 0), (197, 0), (0, 130), (197, 130), (86, 87), (87, 88)]:
        ref = image.getpixel((105 + x, 72 + y)) + (255,)
        got = decoded.getpixel((x, y))
        require(max(abs(a - b) for a, b in zip(ref, got)) < 8, (x, y, got, ref))

    bad_region = struct.pack("<7I", len(data), *image.size, 501, 72, 198, 131)
    require(not run(exe, "--jpeg-region", bad_region + data, profile, 2), "Unexpected region data")
    bad_avif = struct.pack("<IIB", 0, 800, 95)
    require(not run(exe, "--avif-encoder", bad_avif, profile, 2), "Unexpected AVIF data")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--profile", type=Path, required=True)
    parser.add_argument("--font", type=Path, default=Path("C:/Windows/Fonts/msyh.ttc"))
    parser.add_argument("--models", action="store_true")
    args = parser.parse_args()
    check_image_workers(args.exe, args.profile)
    check_ocr(args.exe, args.profile, args.font)
    if args.models:
        check_models(args.exe, args.profile)
