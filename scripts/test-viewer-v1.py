"""Exercise the viewer using generated fixtures and isolated disposable settings.

The native pin test requires an interactive Windows session and a primary work
area of at least 1496 x 984 physical pixels. No actual desktop is captured.
"""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sqlite3
import time

from PIL import Image, ImageChops, ImageDraw, ImageFont


PAGES = "Office Find Privacy Translate Qr Markup Tone Scan Matte Watermark Arrange Pdf History Components".split()
LAYERS = ("compare", "wipe", "blend", "diff")
CASES = tuple("""
    main main.dark main.smallhigh fallback idle more more.smallhigh capture capture.dark capture.smallhigh
    capture-history capture-history.dark capture-history.smallhigh capture-settings capture-settings.smallhigh
    overlay overlay.smallhigh overlay-mark overlay-mark.dark overlay-mark.smallhigh lens lens.dark
    overlay-text overlay-text.highdark overlay-copy overlay-codes overlay-codes.smallhigh overlay-no-code.smallhighdark
    brush brush.smallhighdark overlay-brush overlay-brush.smallhighdark
    roll roll.dark roll.smallhigh roll-x native-pin native-pin.highdark pin-limit pin-limit.smallhigh
    sticker sticker-menu sticker-menu.highdark sticker-read sticker-read.dark sticker-select sticker-select.highdark
    sticker-zoom sticker-zoom.dark sticker-zoom.highdark tray
    sticker-zoom.nw-highdark sticker-zoom.ne-highdark sticker-zoom.sw-highdark sticker-zoom.se-highdark
    commands commands.dark keys keys.smallhigh help help.smallhigh
    export.small formats library library.smallhigh library.dark tabs peek.dark reading
    reading.smallhigh animation animation.smallhigh compare wipe.dark blend.smallhigh
    diff detail.jpg detail.png Office.smallhigh Privacy.smallhigh Markup.dark
    Scan.small Translate.dark History.smallhigh
""".split() + PAGES)


def font(size, bold=False):
    name = "msyhbd.ttc" if bold else "msyh.ttc"
    return ImageFont.truetype(str(Path(os.environ["WINDIR"]) / "Fonts" / name), size)


def fixtures(root):
    folder = root / "fixtures"
    folder.mkdir()
    path = folder / "演示表格.png"
    image = Image.new("RGB", (1440, 920), "#edf1f4")
    draw = ImageDraw.Draw(image)
    draw.rounded_rectangle((90, 50, 1350, 870), radius=30, fill="white")
    draw.rounded_rectangle((173, 124, 225, 176), radius=14, fill="#157666")
    for i in range(3):
        draw.rounded_rectangle((184 + i*11, 160 - 7*i, 189 + i*11, 165), radius=2, fill="white")
    draw.text((251, 124), "图片素材清单", font=font(36, True), fill="#1d353f")
    draw.text((1125, 141), "2026-12-29", font=font(20), fill="#798d9c")
    draw.rounded_rectangle((171, 237, 1265, 314), radius=10, fill="#e8f4ef")
    rows = (
        ("项目名称", "数量", "类别", "价格"),
        ("彩色插画", "32", "矢量", "125.00 元"),
        ("城市风景", "16", "摄影", "225.00 元"),
        ("风格样片", "25", "摄影", "160.00 元"),
        ("中文字体", "12", "字体", "320.00 元"),
    )
    for i, row in enumerate(rows):
        for x, text in zip((215, 519, 778, 1040), row):
            draw.text((x, 258 + 86*i), text, font=font(26, i == 0), fill="#293448" if i else "#17735f")
        if i:
            draw.line((182, 321 + 86*i, 1265, 321 + 86*i), fill="#e5ebed")
    draw.text((214, 749), "demo@example.com", font=font(24), fill="#627683")
    draw.text((1035, 749), "13800138000", font=font(24), fill="#627683")
    image.save(path)
    # A deliberately different B image for an exact pixel-count assertion.
    draw.rectangle((1024, 331, 1223, 370), fill="#ed5338")
    image.save(folder / "表格修订.png")
    motion = folder / "逐帧样本.gif"
    frames = []
    for i in range(16):
        frame = Image.new("RGB", (960, 620), "#183234")
        draw = ImageDraw.Draw(frame)
        draw.ellipse((76 + i*43, 94 + i*10, 254 + i*43, 272 + i*10), fill="#4fcfb1")
        draw.text((72, 465), f"FRAME   {i+1:02d} / 16", font=font(48, True), fill="#eff9fa")
        frames.append(frame)
    frames[0].save(motion, save_all=True, append_images=frames[1:], duration=150, loop=0)
    for i in range(1, 4):
        frames[i].save(folder / f"视图 {i}.png")
    return path, motion


def large_fixture(root, kind):
    target = root / ("2000万像素.jpg" if kind == "jpg" else "2000万像素.png")
    surface = Image.new("RGBA", (5500, 3700), "#ebf4f3")
    draw = ImageDraw.Draw(surface)
    for x in range(0, 5500, 4):
        draw.line((x, 0, x, 3700), fill="#c7d7d3")
    draw.rounded_rectangle((2450, 1702, 3050, 1998), radius=18, fill="white")
    draw.text((2492, 1743), "原图细节测试 · 5500 × 3700", font=font(29, True), fill="#166455")
    for i in range(10, 22):
        draw.text((2498 + i%4*118, 1816 + (i-10)//4*38), f"字号 {i} px", font=font(i), fill="#23363f")
    if kind == "jpg":
        surface.convert("RGB").save(target, quality=94)
    else:
        surface.save(target)
    return target


def require(valid, description):
    if not valid:
        raise RuntimeError(description)


def evidence(path):
    with Image.open(path) as image:
        image.verify()
    with Image.open(path) as image:
        require(min(image.size) > 100, f"Invalid screenshot dimensions {path}")
        extrema = image.convert("RGB").getextrema()
        require(any(high - low > 24 for low, high in extrema), f"Empty screenshot {path}")
        return image.size


def verify_zoom_path(window, record, corner):
    trace = window["zoom_trace"]
    require(len(trace) > 5 and window["zoom_smoke_inputs"] == 6, "Incomplete zoom gesture")
    _, x, y, w, h, width, height = trace[0]
    scale = record["pixels_per_point"]
    initial = (x, y, x + w, y + h)
    for a, b in zip(initial, record["image_rect"]):
        require(abs(a - b) * scale < 1, "Zoom did not restore the original bounds")
    if corner:
        wanted = (0 if "w" in corner else width - w, 0 if "n" in corner else height - h)
        require(max(abs(x - wanted[0]), abs(y - wanted[1])) * scale < 1, "Wrong work-area corner")
    require(max(row[3] for row in trace) > w * 1.06, "Zoom never reached the enlarged scale")

    def verify_frame(left, top, frame_w, frame_h):
        for axis, origin, center, extent, limit in (
            ("x", left, x + w / 2, frame_w, width),
            ("y", top, y + h / 2, frame_h, height),
        ):
            expected = min(max(center - extent / 2, 0), limit - extent)
            error = abs(origin - expected) * scale
            require(error < 1, f"Zoom anchor drifted by {error:.2f} physical pixels on {axis}")

    for _, left, top, frame_w, frame_h, canvas_w, canvas_h in trace:
        require((canvas_w, canvas_h) == (width, height), "Zoom changed the native canvas")
        verify_frame(left, top, frame_w, frame_h)
    return verify_frame


def verify_pin(out, report, tool, corner):
    pins = report["viewer_ui"]["stickers"]
    require(not pins["error"] and pins["screenshot_ready"], pins["error"] or "Missing pin")
    window, = pins["windows"]
    record = json.loads((out / "sticker-1.json").read_bytes())
    require(record["native"] and record["borderless"] and record["content_only"], "Pin has window chrome")
    require(record["screenshot_saved"] and not window["error"], "Pin did not settle")
    require(evidence(out / "sticker-1.png") == tuple(record["size"]), "Incorrect pin surface")
    if tool == "native-pin":
        captured = report["screen_pin"]
        require(all(captured[k] for k in ("main_hidden", "overlay_aligned_and_pinned", "main_restored")), captured)
        rect = [round(v * record["pixels_per_point"]) for v in record["image_rect"]]
        require(rect == [236, 179, 1316, 869], f"Pin shifted in physical pixels {rect}")
        # The probe places the 1440 × 920 synthetic surface at (56, 64).
        # Compare the actual GPU surface with the middle 3/4 of the source.
        with Image.open(out / "sticker-1.png") as pin, Image.open(out.parent / "fixtures/演示表格.png") as src:
            require(pin.getbbox() == tuple(rect), "Rendered pin edges do not match placement")
            actual = pin.crop(tuple(rect))
            require(actual.getchannel("A").getextrema() == (255, 255), "Unexpected pin transparency")
            expected = src.crop((180, 115, 1260, 805))
            diff = ImageChops.difference(actual.convert("RGB"), expected.convert("RGB"))
            require(all(hi <= 2 for _, hi in diff.getextrema()), "Pin pixels differ from the selected source region")
    if tool == "sticker-menu":
        require(window["context_menu_open"], "Pin menu did not open")
        # The demo is opaque. Only a thin antialiased edge should have intermediate alpha.
        with Image.open(out / "sticker-1.png") as pin:
            alpha = pin.getchannel("A").histogram()
            require(sum(alpha[96:246]) * 50 < sum(alpha[246:]), "Pin menu is still fading in")
    if tool in {"sticker-read", "sticker-select"}:
        reader = window["reader"]
        require(reader["open"] and not reader["error"] and reader["chars"] > 40, reader)
        if tool == "sticker-select":
            require(reader["direct"] and not reader["panel"] and reader["selection"], reader)
            require(reader["receipt"] == [2, [0, 0]], reader)
            require(reader["isolated_sha256"] == hashlib.sha256("素材".encode()).hexdigest(), reader)
            require(window["move_requests"] == 0, "Selecting text moved the sticker")
    if tool == "sticker-zoom":
        require(pins["zoom_smoke_ready"] and window["motion_screenshots_ready"], "Missing motion")
        verify_frame = verify_zoom_path(window, record, corner)
        for stage in ("zoom-in", "zoom-out"):
            stem = out / f"sticker-1-motion-{stage}"
            metadata = json.loads(stem.with_suffix(".json").read_bytes())
            require(metadata["animation_active"] and metadata["motion_stage"] == stage, stage)
            require(evidence(stem.with_suffix(".png")) == tuple(record["size"]), "Pin canvas resized mid-zoom")
            require((metadata["resize_current_scale"] < metadata["resize_target_scale"]) == (stage == "zoom-in"),
                    f"Wrong scale direction during {stage}")
            left, top, right, bottom = metadata["image_rect"]
            verify_frame(left, top, right - left, bottom - top)


def history_fixture(profile, image):
    # Seed only the isolated, newly created profile with three synthetic records.
    db = sqlite3.connect(profile / "screens.sqlite")
    try:
        db.executescript("""
            CREATE TABLE shots(id INTEGER PRIMARY KEY AUTOINCREMENT,stamp INTEGER NOT NULL DEFAULT(unixepoch()),
                name TEXT NOT NULL,pinned INTEGER DEFAULT 0,png BLOB NOT NULL);
            PRAGMA application_id=0x474c5348;
            PRAGMA user_version=1;
        """)
        for name, path, star in [
            ("逐帧样本 · 第 2 帧", image.with_name("视图 1.png"), 0),
            ("修改后的表格", image.with_name("表格修订.png"), 0),
            ("图片素材清单", image, 1),
        ]:
            with io.BytesIO() as data, Image.open(path) as img:
                img.convert("RGBA").save(data, format="PNG")
                db.execute("INSERT INTO shots(name,pinned,png) VALUES(?,?,?)", (name, star, data.getvalue()))
        db.commit()
    finally:
        db.close()


def alpha_fixture(folder):
    image = Image.new("RGBA", (640, 384), (232, 241, 246, 255))
    draw = ImageDraw.Draw(image)
    draw.rectangle((160, 96, 259, 287), fill=(201, 42, 35, 64))
    draw.rectangle((260, 96, 359, 287), fill=(13, 155, 122, 160))
    draw.rectangle((360, 96, 479, 287), fill=(46, 95, 153, 255))
    path = folder / "半透明样本.png"
    image.save(path)
    return path


def verify_formats(folder, source):
    report = json.loads((folder / "workflow.json").read_bytes())
    for name in ("success", "original_unchanged", "png_exact_pixels", "jpeg_dimensions_alpha_icc",
                 "previous_canvas_retained_during_navigation"):
        require(report.get(name), report)
    with Image.open(source) as image:
        ref = image.crop((160, 96, 480, 288))
    for suffix in ("png", "jpg", "webp", "avif"):
        with Image.open(folder / f"workflow-crop.{suffix}") as encoded:
            require(encoded.size == ref.size, f"{suffix} dimensions")
            decoded = encoded.convert("RGBA")
            if suffix in ("png", "webp"):
                require(decoded.tobytes() == ref.tobytes(), f"{suffix} lost RGBA pixels")
            elif suffix == "avif":
                for xy in ((50, 80), (150, 80), (260, 80)):
                    difference = [abs(a - b) for a, b in zip(decoded.getpixel(xy), ref.getpixel(xy))]
                    require(max(difference) < 10, f"AVIF changed RGBA {xy} {difference}")
            else:
                require(encoded.info.get("icc_profile") and encoded.mode == "RGB", "JPEG metadata")
    require(not list(folder.glob(".light-image-export-*")), "Uncommitted export file")


def run(exe, root, inputs, case):
    tool, _, kind = case.partition(".")
    corner = kind.partition("-")[0] if tool == "sticker-zoom" and "-" in kind else ""
    out = root / case
    profile = out / "profile"
    profile.mkdir(parents=True)
    source = inputs[1] if tool == "animation" else inputs[0]
    args = ["--small-window"] if "small" in kind else []
    if tool == "detail":
        source = large_fixture(out, kind)
    if tool == "capture-history":
        history_fixture(profile, source)
    if tool == "formats":
        source = alpha_fixture(out)
        args += ["--workflow-image", inputs[0], "--workflow-opens", "8"]
    if tool in LAYERS:
        args += ["--compare-image", source.with_name("表格修订.png")]
    if tool == "fallback":
        args.append("--gpu-fallback-test")
    elif tool == "idle":
        args += ["--idle-seconds", "5"]
    elif tool == "animation":
        args += ["--idle-seconds", "6"]
    elif tool == "export":
        args += ["--show-export", "--jpeg-preview"]
    elif tool == "more":
        args += ["--show-more", "--idle-seconds", "1"]
    elif tool in {"sticker", "sticker-read", "sticker-select", "sticker-zoom"}:
        args.append("--show-sticker")
        if tool != "sticker":
            args.append(f"--{tool}-smoke")
        if corner:
            args.append(corner)
    elif tool != "main":
        args += ["--show-tool", tool]
    theme = "dark" if "dark" in kind else "light"
    scale = "1.5" if "high" in kind else "1.0"
    proc = subprocess.run(
        [exe, "--smoke", out, source, scale, "--isolated-input", "--appearance", theme, *args],
        capture_output=True, timeout=65, env=dict(os.environ, LIGHT_IMAGE_SETTINGS_DIR=str(profile)),
    )
    (out / "result.log").write_bytes(proc.stderr)
    require(proc.returncode == 0, f"Viewer exited with {proc.returncode}")
    report = json.loads((out / "runtime.json").read_bytes())
    require(report["image_loaded"] and not report["error"], report["error"] or "Image not loaded")
    require(report["appearance"]["effective"].lower() == theme, "Unexpected theme")
    require(report["ui_scale"] == float(scale), "Unexpected scale")
    workspace = report["workspace"]
    if tool == "fallback":
        require("microsoft" in report["adapter"].lower(), report["adapter"])
    if tool == "idle":
        rect = report["canvas"]["image_rect"]
        size = report["canvas"]["scaled_preview"]
        require(size and all(abs(size[i] - (rect[i + 2] - rect[i]) * report["native_pixels_per_point"]) <= 1
                             for i in (0, 1)), "Static preview never settled at physical resolution")
        require(report["idle_seconds"] == 5 and report["idle_frame_delta"] is not None, report["idle_seconds"])
        require(report["idle_frame_delta"] < 30, f"Unnecessary idle frames {report['idle_frame_delta']}")
    if tool in ("reading", "library", "commands"):
        require(workspace[tool], "Missing workspace panel")
    if tool in ("keys", "help"):
        require(workspace["settings"] == ("Keyboard" if tool == "keys" else "Help"), workspace)
    if tool == "export":
        require(workspace["export_preview"], "No JPEG preview")
    if tool == "formats":
        verify_formats(out, source)
    if tool == "tabs":
        require(workspace["tabs"]["count"] >= 3, workspace)
    if tool == "peek":
        require(workspace["tabs"]["peek"] and not workspace["tabs"]["error"], workspace)
    if tool in PAGES:
        desk = report["tools"]
        require(desk["page"] == tool and not desk["failed"] and not desk["busy"], desk)
        if tool in ("Office", "Privacy", "Translate"):
            require(desk["lines"] >= 10 and desk["table_rows"] >= 4, desk)
        if tool == "Privacy":
            require(desk["fields"] >= 1, desk)
    if tool in LAYERS:
        require(report["viewer_ui"]["comparison"]["active"], "Comparison not active")
        require(report["comparison_mode"] == LAYERS.index(tool), "Incorrect comparison mode")
        if tool == "diff":
            require(report["comparison_changed_pixels"] == 8000, "Incorrect number of differing pixels")
    if tool == "detail":
        require(report["original_detail"]["shown"], report["original_detail"])
    if tool == "more":
        require(report["viewer_ui"]["more_menu_open"], "Menu did not open")
    if tool == "pin-limit":
        require(report["capture"]["held"], "Unplaced capture was lost")
    if tool in ("roll", "roll-x"):
        require(report["capture"]["scroll_exact"], "Did not stitch three samples")
    if tool == "brush":
        require(report["canvas"]["annotation"], "Brush panel did not open")
        x1, _, x2, _ = report["canvas"]["image_rect"]
        with Image.open(out / "window.png") as image:
            require((x2 - x1) * report["ui_scale"] < image.width - 218, "Brush panel is clipped")
    if tool == "overlay-no-code":
        selection = report["selection"]
        reader = selection["reader"]
        require(reader["open"] and not reader["pending"] and not reader["error"], selection)
        require(not reader["codes"] and not reader["receipt"] and selection["steps"] == 2, selection)
    if tool in ("overlay-text", "overlay-copy", "overlay-codes"):
        selection = report["selection"]
        reader = selection["reader"]
        expected = {
            "overlay-text": "素材", "overlay-copy": "图片素材清单", "overlay-codes": "Gloamere-选区-2026",
        }[tool]
        require(not reader["error"] and not reader["pending"], selection)
        require(reader["isolated_sha256"] == hashlib.sha256(expected.encode()).hexdigest(), selection)
        require(selection["finished"] == (tool == "overlay-copy"), selection)
        if tool == "overlay-codes":
            require(reader["codes"] == 1 and not reader["panel"] and selection["steps"] == 4, selection)
        else:
            require(reader["direct"] and not reader["panel"], selection)
            require(reader["bounds"] == selection["area"] == {"x": 232, "y": 98, "w": 316, "h": 104}, selection)
            require(reader["chars"] == 6, selection)
    if tool in ("overlay", "overlay-mark", "overlay-brush"):
        with Image.open(out / "window.png") as image:
            colors = image.convert("RGB").getcolors(image.width * image.height)
            green = sum(n for n, (r,g,b) in colors if r < 55 and g >= 180 and 130 < b < 200)
            red = sum(n for n, (r,g,b) in colors if r >= 220 and g < 92 and b < 86)
            require(green > image.width, f"Missing selection border ({green} pixels)")
            if tool in ("overlay-mark", "overlay-brush"):
                require(red > 750, f"Missing annotations ({red} pixels)")
    if tool.startswith("capture"):
        require(report["capture"]["page"] == tool, report["capture"])
        if tool == "capture-history":
            require(report["capture"]["entries"] == 3 and report["capture"]["thumbnails"] > 0, report["capture"])
    if tool == "tray":
        require(report["tray"]["hidden"] and report["tray"]["restored"], "Tray restore failed")
    if tool == "animation":
        playback = report["playback"]
        require(playback["frame_delay_ms"] == 150, "Animated file did not load")
        require(not playback["warning"] and playback["traversal"] >= 2, playback)
    if tool.startswith("sticker") or tool == "native-pin":
        verify_pin(out, report, tool, corner)
    return evidence(out / "window.png")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path, help="Fresh absolute directory")
    parser.add_argument("--cases", nargs="+", choices=CASES, default=CASES)
    options = parser.parse_args()
    exe = options.exe.resolve(strict=True)
    require(options.output.is_absolute(), "Use an absolute evidence path")
    root = options.output.resolve()
    root.mkdir(parents=True, exist_ok=False)
    inputs = fixtures(root)
    with exe.open("rb") as binary:
        digest = hashlib.file_digest(binary, "sha256").hexdigest()
    cases = {}
    report = {"ui_sha256": digest, "cases": cases, "isolated_input": True}
    for case in dict.fromkeys(options.cases):
        start = time.monotonic()
        try:
            cases[case] = {"window": run(exe, root, inputs, case), "passed": True}
        except Exception as error:
            cases[case] = {"error": repr(error), "passed": False}
        cases[case]["seconds"] = round(time.monotonic() - start, 2)
        print(case, cases[case], flush=True)
        (root / "summary.json").write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    failed = [key for key, item in cases.items() if not item["passed"]]
    print(f"{len(cases) - len(failed)}/{len(cases)} passed", flush=True)
    if failed:
        raise SystemExit(f"Failed cases {failed}")


if __name__ == "__main__":
    main()
