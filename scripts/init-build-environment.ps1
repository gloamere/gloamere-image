param(
    [Parameter(Mandatory=$true)][string]$WorkspaceRoot,
    [string]$ToolchainRoot
)
$ErrorActionPreference = "Stop"
$selectedToolchain = if ($ToolchainRoot) {
    [IO.Path]::GetFullPath($ToolchainRoot)
} else {
    Join-Path $WorkspaceRoot 'toolchain'
}
if (($IsWindows -or $env:OS -eq "Windows_NT") -and -not (Get-Command link.exe -ErrorAction SilentlyContinue)) {
    $scopedVs = if ($ToolchainRoot) {
        Join-Path ([IO.Path]::GetFullPath($ToolchainRoot)) 'msvc'
    } else {
        Join-Path $WorkspaceRoot 'toolchain\msvc'
    }
    $vsWhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vsRoot = if (Test-Path -LiteralPath (Join-Path $scopedVs 'Common7\Tools\Launch-VsDevShell.ps1')) {
        $scopedVs
    } elseif (Test-Path -LiteralPath $vsWhere) {
        & $vsWhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    } else { $null }
    if (-not $vsRoot) { throw 'MSVC C++ Build Tools with Windows SDK is required' }
    & (Join-Path $vsRoot 'Common7\Tools\Launch-VsDevShell.ps1') -VsInstallationPath $vsRoot -SkipAutomaticLocation -Arch amd64 -HostArch amd64 | Out-Null
}
foreach ($bundledTool in @(
    @{ Name = 'cmake.exe'; Relative = 'msvc\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe' },
    @{ Name = 'ninja.exe'; Relative = 'msvc\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja\ninja.exe' },
    @{ Name = 'nasm.exe'; Relative = 'nasm-3.02\package\nasm-3.02\nasm.exe' }
)) {
    if (-not (Get-Command $bundledTool.Name -CommandType Application -ErrorAction SilentlyContinue)) {
        $bundledPath = Join-Path $selectedToolchain $bundledTool.Relative
        if (Test-Path -LiteralPath $bundledPath -PathType Leaf) {
            $env:PATH = (Split-Path -Parent $bundledPath) + ';' + $env:PATH
        }
    }
}
