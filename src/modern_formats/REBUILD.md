# Rebuilding the offline modern-image components

The viewer communicates with independent decoder processes. `heif-decoder.exe` is the program dynamically linked to LGPL libheif/libde265; its complete application source is `heif_decoder.cpp` and `CMakeLists.txt` in this directory. The helper accepts only a local immutable input snapshot and a new local output path. It does not load plugins or access the network. The frontend validates the released component hashes in `codecs-lock.json` before starting them.

Exact upstream inputs:

| Component | Upstream source | SHA-256 |
| --- | --- | --- |
| libheif 1.23.6 | https://github.com/strukturag/libheif/releases/download/v1.23.6/libheif-1.23.6.tar.gz | 4484346dc5995319dbc11e3a1c35d0a2ec46511ce370900869337fd2c7033125 |
| libde265 1.1.3 | https://github.com/strukturag/libde265/releases/download/v1.1.3/libde265-1.1.3.tar.gz | 554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905 |
| Official libavif 1.4.2 Windows tools | https://github.com/AOMediaCodec/libavif/releases/download/v1.4.2/windows-artifacts.zip | cb2d9fea43dcbab1d0707e3b37eb7b08070ad2fb60a2c188c39ec12382c0484a |

The distribution includes the original HEIF/HEVC source archives and their license notices, plus this helper source. No HEVC encoder or FFmpeg program is part of the application payload.

The repository also provides `scripts/build-native-codecs.ps1`. It accepts explicit `-ArchivesDirectory`, `-OutputRoot`, `-ToolchainRoot`, `-Python`, and `-HelperSourceRoot` paths, verifies the two source-archive hashes, reuses existing source trees without overwriting local changes, and builds serially. Its caller must hold the resource-guard build lock and verify the actual output volume before starting. OutputRoot is mandatory and cannot select the Windows system volume. It prints rebuilt binary hashes for review and does not change `codecs-lock.json` automatically.

For an x64 Windows rebuild, open a Visual Studio Developer PowerShell with C++20 support and CMake/Ninja available. Extract the first two archives below `F:\codec-sources`. Choose an empty build directory on a data volume. These commands use a shared C runtime policy consistently and build serially:

```powershell
$sources = 'F:\codec-sources'
$build = 'F:\codec-build'
$prefix = "$build\install"
cmake -G Ninja -S "$sources\libde265-1.1.3" -B "$build\de265" -DCMAKE_BUILD_TYPE=Release "-DCMAKE_INSTALL_PREFIX=$prefix" -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded -DBUILD_SHARED_LIBS=ON -DENABLE_DECODER=OFF -DENABLE_ENCODER=OFF -DENABLE_SDL=OFF -DENABLE_AVX2=OFF -DENABLE_AVX512=OFF
cmake --build "$build\de265" --parallel 1
cmake --install "$build\de265"
cmake -G Ninja -S "$sources\libheif-1.23.6" -B "$build\heif" -DCMAKE_BUILD_TYPE=Release "-DCMAKE_INSTALL_PREFIX=$prefix" "-DCMAKE_PREFIX_PATH=$prefix" -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded -DBUILD_SHARED_LIBS=ON -DWITH_LIBDE265=ON -DWITH_LIBDE265_PLUGIN=OFF -DENABLE_PLUGIN_LOADING=OFF -DWITH_X265=OFF -DWITH_X264=OFF -DWITH_AOM_DECODER=OFF -DWITH_AOM_ENCODER=OFF -DWITH_DAV1D=OFF -DWITH_OpenH264_DECODER=OFF -DWITH_LIBSHARPYUV=OFF -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF -DBUILD_TESTING=OFF -DBUILD_DOCUMENTATION=OFF -DBUILD_DEVELOPMENT_TOOLS=OFF -DWITH_HEADER_COMPRESSION=OFF -DENABLE_PARALLEL_TILE_DECODING=OFF
cmake --build "$build\heif" --parallel 1
cmake --install "$build\heif"
cmake -G Ninja -S . -B "$build\helper" -DCMAKE_BUILD_TYPE=Release "-DCMAKE_INSTALL_PREFIX=$prefix" "-DCMAKE_PREFIX_PATH=$prefix" -DCMAKE_POLICY_DEFAULT_CMP0091=NEW -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded
cmake --build "$build\helper" --parallel 1
cmake --install "$build\helper"
```

Run the last configure command from this helper source directory. The result is `heif-decoder.exe`, `heif.dll`, and `libde265.dll` below `$prefix\bin`. Add `/Brepro` shared/executable linker flags to reproduce the release's deterministic-link configuration. Toolchain versions and other compiler inputs can still change the resulting hashes. A source build of the viewer can use rebuilt components by updating `codecs-lock.json` to the SHA-256 values of its chosen component files before rebuilding the Rust application; there is no hidden signer or runtime key involved in this lock.

For direct independent use of a rebuilt helper:

```powershell
& "$prefix\bin\heif-decoder.exe" 'F:\input.heic' 'F:\new-output.rgba'
```

The output is `GLOHEIF1` followed by five little-endian `u32` values: width, height, source sample depth, ICC byte length, and a color flag (1 = no ICC and decoder SDR-to-sRGB conversion; 0 = ICC-tagged source RGB). Then come ICC bytes and width × height straight RGBA8 pixels. Container crop/rotation/mirror operations have already been applied. The helper creates a new output and never changes the input. HDR PQ/HLG and sequences are outside this static SDR interface; the frontend performs the bounded sequence/container preflight and owns cancellation, process memory, timeout and temporary-output cleanup.

The upstream AVIF tool can be rebuilt using libavif's own tagged CMake configuration and `ext/*.cmd` dependency pins. Its official released executable has a separate Microsoft Visual C++ runtime dependency, supplied with the application under the Microsoft redistribution terms. The app uses AVIF decoding only; encoder tools are not distributed.
