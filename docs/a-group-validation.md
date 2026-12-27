# A-group validation and entry points

All Cargo commands on this Windows host require `vcvars64.bat`. Build and test
outputs must use the verified data volume and the resource guard described in the
workspace instructions. The repository's static CRT configuration is unchanged.

## COM thumbnail regression

Build the `gloamere-image` launcher, `gloamere-image-ui`, and the `gloamere-shell` cdylib in the same
Cargo target directory, then run `cargo test -p gloamere-shell`. The integration
test stages both files in a temporary directory and compiles a small C++ probe
against the local Windows SDK. It calls COM directly and requires no Explorer or
registry registration. `GLOAMERE_THUMBNAIL_APP` can explicitly select the launcher
artifact when it is built elsewhere.

The probe uses `IInitializeWithFile::QueryInterface(IID_IThumbnailProvider)` on the
initialized instance. It checks a 96x72 32-bit DIB section, actual BGRA pixels,
`WTSAT_ARGB` (SDK value **2**), IUnknown identity, reference release and server locks.
It also covers a 512-pixel request and uninitialized/missing/invalid image failures.
Large requests return at most 256 pixels, matching the existing bounded decoder;
the COM API permits thumbnails smaller than the requested maximum. The probe runs
in a child process so access violations become test failures. The upgrade fixture
also verifies that an older stable launcher can coexist with a new runtime. The
thumbnail provider prefers the runtime's headless decoder when present.

## PDF worker

`gloamere-pdf-worker.exe <input.pdf> <page> <edge> <output.bgra>`

Pages are one-based, and the longest output edge is 16..8192. Rendering preserves
aspect ratio. The output is an eight-byte header (`width`, `height`, little-endian
u32), followed by top-down BGRA8 with straight alpha. Existing output files are
refused. A parent must use `supervisor::run` with a deadline, check process success,
and validate the dimensions and payload with `validate_output` before consuming it.
The helper owns WinRT initialization and closes the page before exiting.

The viewer passes an additional `--page-info` or `--reload` argument. This
extends the header with two more little-endian u32 values (page and page count).
Only reload may fall back to page one when the old page is now out of range.
The viewer checks dimensions, page selection and payload size. Cancellation and
timeout terminate and reap the helper. Build the whole workspace first, then run
`cargo test --test pdf_viewer -- --include-ignored` with the same target and profile.
This exercises actual rendering, colors, thumbnails, paging, reload and PNG export.

`cargo test -p gloamere-pdf-worker` includes real landscape/portrait PDF rendering,
channel checks, invalid document/page rejection, and the existing timeout tests.

## UI probe

Start the viewer with `--ui-probe` to enable `\\.\pipe\gloamere-ui-probe`. Only one
instance can own the endpoint. Normal startup leaves it disabled. The transport
accepts local clients, UTF-8 commands delimited by newlines, and at most 16 KiB per
command. Each command returns one JSON line. Disconnects and shutdown do not block
the UI thread.

For unattended window checks, use a separate test desktop and add
`--isolated-input` to the `--smoke` arguments. This keeps the test window
from requesting activation and filters interactive input while retaining probe
commands. Use a disposable test profile, fixtures and output directory. The
desktop alone does not isolate user settings or the system clipboard.

Examples:

```text
state viewer
tree
widget zoom_in
click zoom_in
wheel viewer -120
key ctrl+shift+s
type example text
click_at 100 200
move 120 220
menu 3/0
screenshot F:\CodexData\gloamere-image\probe.png
quit
```

`state viewer` returns pyramid levels, tile size, zoom, pan, image dimensions,
page and folder position, loading and editor state, and generation. It omits file paths. `tree` lists visible
instrumented viewer controls with IDs, bounds, enabled states and menu paths;
query it before addressing a menu, and open ancestor groups before addressing a
child. IDs such as `zoom_in`, `zoom_out`, `open`, `fit`, `actual` and `more` identify
toolbar controls. Other controls have IDs in the returned tree. Screenshot capture
requires a visible rendered window. Missing, disabled or unsupported targets return
an error, rather than acknowledging an input that was not injected.

Probe tests exercise the real named pipe, reconnect/idle shutdown, egui click and
keyboard processing, and the pipe-to-viewer zoom/state path without a desktop.

## Thumbnail settings

Open More → Advanced and settings → Explorer thumbnails. Each extension has its
own checkbox. Changes are written only after Apply; failures stay on their own
rows, retain the requested state, and can be retried. Refresh rereads the registry.
An unchecked handler owned by another application is preserved.

The settings require `gloamere_shell.dll` beside `gloamere-image.exe`. They also
recognize the installed layout where `gloamere-image-ui.exe` is in `runtime/` and
the stable launcher/DLL are in its parent directory. Missing components produce
per-extension errors. No settings-page test registers the actual thumbnail CLSID:
the registry regression uses and removes a unique isolated test key.

The file-initialized COM class sets `DisableProcessIsolation=1`, as required by
the [Windows SDK guidance](https://learn.microsoft.com/en-us/windows/win32/shell/building-thumbnail-providers).
The DLL only launches the decoder child; it never decodes inside Explorer.

## Delivery and acceptance

The Setup payload includes `gloamere_shell.dll` next to the stable launcher and
`runtime/gloamere-pdf-worker.exe` next to the UI. Check both fresh-install and
upgrade payload validation. The bootstrap, snapshot, rollback and uninstall
paths need to account for both files.

The optional thumbnail list covers DNG, NEF, ARW, CR2, HEIC, HEIF, AVIF, APNG
and PDF. Previously registered design formats are offered for removal only.
Uninstall checks both handler identity and the DLL's installation path. Leave
unrelated registrations intact. A direct COM test does not establish Explorer
activation or successful decoding of every format.

For native QA, use a separate settings directory and disposable fixtures.
Check a same-size file replacement preserving mtime across processes and F5.
Open a 24 MP PNG and a 48 MP JPEG and verify preview and exported dimensions.
Check a two-page PDF, bulk conversion and rename conflicts after preflight,
annotation undo/redo, slideshow pause and stop, and narrow layouts. A Windows
smoke run with `--gpu-fallback-test` simulates a missing hardware adapter. Verify
the software adapter and screenshot in the smoke report. The existing
`--gpu-init-failure` switch still tests complete initialization failure.
