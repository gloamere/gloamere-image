# A-group validation and entry points

All Cargo commands on this Windows host require `vcvars64.bat`. Build and test
outputs must use the verified data volume and the resource guard described in the
workspace instructions. The repository's static CRT configuration is unchanged.

## COM thumbnail regression

Build the real `gloamere-image` launcher and the `gloamere-shell` cdylib in the same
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
in a child process so access violations become test failures.

## PDF worker

`gloamere-pdf-worker.exe <input.pdf> <page> <edge> <output.bgra>`

Pages are one-based, and the longest output edge is 16..8192. Rendering preserves
aspect ratio. The output is an eight-byte header (`width`, `height`, little-endian
u32), followed by top-down BGRA8 with straight alpha. Existing output files are
refused. A parent must use `supervisor::run` with a deadline, check process success,
and validate the dimensions and payload with `validate_output` before consuming it.
The helper owns WinRT initialization and closes the page before exiting.

`cargo test -p gloamere-pdf-worker` includes real landscape/portrait PDF rendering,
channel checks, invalid document/page rejection, and the existing timeout tests.

## UI probe

Start the viewer with `--ui-probe` to enable `\\.\pipe\gloamere-ui-probe`. Only one
instance can own the endpoint. Normal startup leaves it disabled. The transport
accepts local clients, UTF-8 commands delimited by newlines, and at most 16 KiB per
command. Each command returns one JSON line. Disconnects and shutdown do not block
the UI thread.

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

`state viewer` returns `{levels, tile_size, zoom, pan, level}`. `tree` lists visible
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

## Delivery boundaries

This task changes the A-group code and tests. The existing Setup payload manifest
still packages the original executables; it does **not** yet include the shell DLL
or PDF helper. The bundle checks above describe a manually staged component
directory. Building a new installer or publishing those components is a separate
release change.

Registration success is not decoder acceptance. The pre-existing extension list
contains PSD/PSB/EPS/AI/TGA, whose thumbnail decoding is not connected in this build.
RAW and modern formats also depend on the existing preview/codec support. Real
Explorer activation, the installed component layout, and each target format need
their own acceptance; the COM regression validates its explicit BMP fixture.
