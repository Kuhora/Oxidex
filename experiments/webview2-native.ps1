# Run from the repository root. Use the exact Cargo artifacts without changing the desktop manifest.
param([switch]$Check)
$ErrorActionPreference = 'Stop'
$libs = @('tauri','windows','webview2_com','oxidex_desktop','oxidex_core')
$externs = @()
$paths = @()
cargo build --offline --locked -p oxidex-desktop --features custom-protocol --lib --message-format=json-render-diagnostics |
    ForEach-Object {
        $item = $_ | ConvertFrom-Json
        if ($item.reason -eq 'build-script-executed' -and $item.package_id -like '*#oxidex-desktop@*') {
            $env:OUT_DIR = $item.out_dir
        }
        if ($item.target.name -in $libs) {
            $lib = $item.filenames | Where-Object { $_ -like '*.rlib' }
            if ($lib) { $externs += @('--extern', "$($item.target.name)=$lib") }
        }
        foreach ($file in $item.filenames) {
            if ($file -match '\.(rlib|dll)$') { $paths += "-Ldependency=$(Split-Path $file)" }
        }
        foreach ($path in $item.linked_paths) { $paths += "-L$path" }
    }
if ($LASTEXITCODE -or !$env:OUT_DIR -or $externs.Count -ne 2 * $libs.Count) { throw 'Missing Cargo artifacts.' }
$env:CARGO_MANIFEST_DIR = (Resolve-Path src-tauri).Path
$env:CARGO_PKG_NAME = 'oxidex-desktop'
$env:CARGO_PKG_AUTHORS = 'Oxidex'
$env:CARGO_PKG_DESCRIPTION = 'Native transport experiment'
$env:CARGO_PKG_VERSION = '0.0.0'
$compiler = if ($Check) { 'clippy-driver' } else { 'rustc' }
$binary = Join-Path (Resolve-Path target).Path 'webview2-native.exe'
$argsFile = "$binary.args"
[IO.File]::WriteAllLines($argsFile, [string[]]($paths | Sort-Object -Unique))
& $compiler --edition 2024 -D warnings "@$argsFile" @externs experiments/webview2-native.rs -o $binary
if ($LASTEXITCODE) { exit $LASTEXITCODE }
if (!$Check) {
    if ((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory -lt 2MB) { throw 'Need 2 GiB free RAM (reported in KiB).' }
    $info = [Diagnostics.ProcessStartInfo]::new($binary)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $dir = Join-Path (Resolve-Path target).Path ("native-" + [guid]::NewGuid().ToString('N'))
    [void](New-Item -ItemType Directory -Path $dir)
    $info.EnvironmentVariables['OXIDEX_PROBE_DIR'] = $dir
    try {
        $process = [Diagnostics.Process]::Start($info)
        $output = $process.StandardOutput.ReadToEndAsync()
        $errors = $process.StandardError.ReadToEndAsync()
        if (!$process.WaitForExit(35000)) { $process.Kill(); $process.WaitForExit(); throw 'Native probe timed out.' }
        $output.Result
        $errors.Result
        if ($process.ExitCode -ne 0) { throw "Probe failed with code $($process.ExitCode)." }
    } finally {
        if ((Resolve-Path -LiteralPath $dir).Path -ne $dir -or
            (Split-Path $dir) -ne (Resolve-Path target).Path -or
            (Split-Path $dir -Leaf) -notmatch '^native-[0-9a-f]{32}$' -or
            (Get-Item -LiteralPath $dir).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Unexpected profile path.'
        }
        Start-Sleep -Seconds 2
        Remove-Item -LiteralPath $dir -Recurse -Force
    }
}
