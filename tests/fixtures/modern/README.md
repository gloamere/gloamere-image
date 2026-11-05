# Synthetic AVIF/HEIC fixtures

These small test images were generated for this repository. They contain only colored rectangles and a vertical alpha gradient; no third-party photograph or user material is included. They use the repository's MIT OR Apache-2.0 license.

- `opaque.avif`, `alpha.avif`: Pillow 12.2.0 AVIF writer, quality 100, YUV 4:4:4, RGB/RGBA, LittleCMS-generated sRGB ICC.
- `orientation.avif`: the same RGB pattern, EXIF orientation 6. The expected display is 48 x 64 after applying orientation once.
- `sequence.avif`: two synthetic frames, used to check explicit rejection of animation rather than silent flattening.
- `gray-icc.avif`: a synthetic 64 x 48 seven-step grayscale pattern, encoded losslessly as YUV400 by official libavif 1.4.2 (`avifenc --jobs 1 --speed 10 --lossless --yuv 400`). Its self-generated 392-byte ICC v2.4 display profile has GRAY color space, D50 white point, and a `kTRC` gamma of 1.8 (rounded to ICC u8Fixed8), plus description/copyright tags. The native decoder preserves that profile byte-for-byte; independent LittleCMS 2 conversion maps source sample 24 to sRGB 32. The regression requires both viewer and thumbnail to apply the valid profile and change the source gray samples, so disabling ICC cannot pass it. Fixture SHA-256: `8bcee4bd11eafa1c777a8d831f4c8b0f2f349ee666e74d978ca115f5f9bec1b8`; embedded ICC SHA-256: `5fb846142f6a0d8998120b8c2e2bc1735f8736234309be270ece13ce49c6d0b3`.
- `own.heic`: one HEVC intra picture created by FFmpeg 8.1.1/libx265 from `own-source.png`, lossless 10-bit YUV 4:4:4. The HEVC `hvcC` configuration and one length-prefixed sample were wrapped in a minimal static primary-image HEIF container. Its NCLX is BT.709 primaries, sRGB transfer, BT.601 matrix and limited range. No FFmpeg program or library is distributed with the application.

AVIF pixel references were decoded independently using Pillow. The oriented reference used `ImageOps.exif_transpose`. The HEIC pixel reference was also decoded with a separate libheif 1.23.2/libde265 1.1.1 build and matched the original synthetic PNG exactly. The production helper uses libheif 1.23.6/libde265 1.1.3, with bounded allocation and a private child-process protocol.

Frozen RGBA SHA-256 references:

| Input | Display dimensions | RGBA SHA-256 |
| --- | --- | --- |
| opaque.avif | 64 x 48 | 67e70b05d4d44009a423e01338fafc3c9a32b4288620495de2ce2a7a7a88fc65 |
| alpha.avif | 64 x 48 | c915bf5894ffcc096cd7112d007efdaddf6e6b42b1f12da8d7e5520d9b277ce9 |
| orientation.avif | 48 x 64 | f06ebc7d162048b00b25715782f231c01134464f7ea53a3418cece53be52232e |
| own.heic | 64 x 48 | 8aaf68e5dec79145a0d0674214c0289d6e53992c2ffb55e3b5755a1bb9acfeef |

The real-codec regression requires the complete hash-pinned runtime staged beside the test binaries under `third-party-notices/codecs/runtime`. Metadata-only tests do not execute native codecs. Test fixture creation and decoder execution do not constitute installation, foreground interaction, HDR, or arbitrary HEIF/AVIF sequence support.
