param(
    [Parameter(Mandatory=$true)][string]$ArchivesDirectory,
    [Parameter(Mandatory=$true)][string]$OutputRoot,
    [string]$ToolchainRoot='C:\Users\Administrator\Documents\Codex\2026-10-08\task\toolchain',
    [string]$Python='C:\Python314\python.exe',
    [string]$HelperSourceRoot=(Join-Path $PSScriptRoot '..\src\modern_formats')
)
$ErrorActionPreference='Stop'
# The caller holds the machine's resource-guard build lock. Every output is on
# this explicit data-volume root; a new CMake invocation never defaults to CWD.
if($OutputRoot -notmatch '^(?:[A-Za-z]:[\\/]|\\\\[^\\]+\\[^\\]+[\\/])') {throw 'OutputRoot must be an absolute data-volume path'}
$OutputRoot=[IO.Path]::GetFullPath($OutputRoot)
if([IO.Path]::GetPathRoot($OutputRoot).TrimEnd('\') -eq $env:SystemDrive) {throw 'Build outputs must not use the Windows system volume'}
$ArchivesDirectory=[IO.Path]::GetFullPath($ArchivesDirectory)
$HelperSourceRoot=[IO.Path]::GetFullPath($HelperSourceRoot)
$sourceRoot=Join-Path $OutputRoot 'native-src'
$nativeBuild=Join-Path $OutputRoot 'native'
$prefix=Join-Path $nativeBuild 'install'
$cmake=Join-Path $ToolchainRoot 'msvc\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ninja=Join-Path $ToolchainRoot 'msvc\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja\ninja.exe'
foreach($required in @($cmake,$ninja,$Python,(Join-Path $HelperSourceRoot 'heif_decoder.cpp'),(Join-Path $HelperSourceRoot 'extract_sources.py'))) {
    if(-not [IO.File]::Exists($required)) {throw "Required build input is missing: $required"}
}
$sources=@(
    @{Name='libde265-1.1.3';Sha256='554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905'},
    @{Name='libheif-1.23.6';Sha256='4484346dc5995319dbc11e3a1c35d0a2ec46511ce370900869337fd2c7033125'}
)
foreach($source in $sources) {
    $archive=Join-Path $ArchivesDirectory ($source.Name+'.tar.gz')
    if(-not [IO.File]::Exists($archive)) {throw "Required corresponding source archive is missing: $archive"}
    $stream=[IO.File]::OpenRead($archive)
    try {$hasher=[Security.Cryptography.SHA256]::Create();$actual=[BitConverter]::ToString($hasher.ComputeHash($stream)).Replace('-','').ToLowerInvariant()}
    finally {$stream.Dispose();if($hasher){$hasher.Dispose()}}
    if($actual -ne $source.Sha256) {throw "Source archive SHA-256 mismatch: $archive"}
    if(-not [IO.Directory]::Exists((Join-Path $sourceRoot $source.Name))) {
        & $Python -B (Join-Path $HelperSourceRoot 'extract_sources.py') $archive $sourceRoot
        if($LASTEXITCODE -ne 0) {throw 'Source extraction failed'}
    }
}
$env:TEMP=Join-Path $OutputRoot 'tmp'
$env:TMP=$env:TEMP
$env:VSLANG='1033'
New-Item -ItemType Directory -Path $env:TEMP,$nativeBuild -Force | Out-Null
& (Join-Path $ToolchainRoot 'msvc\Common7\Tools\Launch-VsDevShell.ps1') -VsInstallationPath (Join-Path $ToolchainRoot 'msvc') -SkipAutomaticLocation -Arch amd64 -HostArch amd64 | Out-Null
function Invoke-CMake([string[]]$Options) {
    & $cmake @Options
    if($LASTEXITCODE -ne 0) {throw "CMake failed ($LASTEXITCODE)"}
}
$common=@('-G','Ninja',('-DCMAKE_MAKE_PROGRAM='+$ninja),'-DCMAKE_BUILD_TYPE=Release',('-DCMAKE_INSTALL_PREFIX='+$prefix),'-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded','-DCMAKE_SHARED_LINKER_FLAGS=/Brepro','-DCMAKE_EXE_LINKER_FLAGS=/Brepro')
Invoke-CMake (@('-S',(Join-Path $sourceRoot 'libde265-1.1.3'),'-B',(Join-Path $nativeBuild 'de265'))+$common+@('-DENABLE_DECODER=OFF','-DENABLE_ENCODER=OFF','-DENABLE_SDL=OFF','-DENABLE_AVX2=OFF','-DENABLE_AVX512=OFF','-DBUILD_SHARED_LIBS=ON'))
Invoke-CMake (@('--build',(Join-Path $nativeBuild 'de265'),'--parallel','1'))
Invoke-CMake (@('--install',(Join-Path $nativeBuild 'de265')))
Invoke-CMake (@('-S',(Join-Path $sourceRoot 'libheif-1.23.6'),'-B',(Join-Path $nativeBuild 'heif'))+$common+@('-DBUILD_SHARED_LIBS=ON',('-DCMAKE_PREFIX_PATH='+$prefix),'-DWITH_LIBDE265=ON','-DWITH_LIBDE265_PLUGIN=OFF','-DENABLE_PLUGIN_LOADING=OFF','-DWITH_X265=OFF','-DWITH_X264=OFF','-DWITH_AOM_DECODER=OFF','-DWITH_AOM_ENCODER=OFF','-DWITH_DAV1D=OFF','-DWITH_OpenH264_DECODER=OFF','-DWITH_LIBSHARPYUV=OFF','-DWITH_EXAMPLES=OFF','-DWITH_GDK_PIXBUF=OFF','-DBUILD_TESTING=OFF','-DBUILD_DOCUMENTATION=OFF','-DBUILD_DEVELOPMENT_TOOLS=OFF','-DWITH_HEADER_COMPRESSION=OFF','-DENABLE_PARALLEL_TILE_DECODING=OFF'))
Invoke-CMake (@('--build',(Join-Path $nativeBuild 'heif'),'--parallel','1'))
Invoke-CMake (@('--install',(Join-Path $nativeBuild 'heif')))
Invoke-CMake (@('-S',$HelperSourceRoot,'-B',(Join-Path $nativeBuild 'helper'))+$common+@('-DCMAKE_POLICY_DEFAULT_CMP0091=NEW',('-DCMAKE_PREFIX_PATH='+$prefix)))
Invoke-CMake (@('--build',(Join-Path $nativeBuild 'helper'),'--parallel','1'))
Invoke-CMake (@('--install',(Join-Path $nativeBuild 'helper')))
& $Python -B -X utf8 -c 'from pathlib import Path; import hashlib,json,sys; p=Path(sys.argv[1]); print(json.dumps({f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in p.iterdir() if f.is_file()},indent=2))' (Join-Path $prefix 'bin')
if($LASTEXITCODE -ne 0) {exit $LASTEXITCODE}
# Rebuilt bytes are reported for review. This script never edits the compiled pins.
