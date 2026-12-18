# Run from the repository root. This fixture uses the existing locked COM bindings.
param([switch]$Development, [switch]$Check)
$ErrorActionPreference = 'Stop'
$features = if ($Development) { @() } else { @('--features', 'custom-protocol') }
$libraries = @('tauri','windows','webview2_com','oxidex_desktop')
$externs = @()
$paths = @()
cargo build --offline --locked -p oxidex-desktop --lib --message-format=json @features |
    ForEach-Object {
        $item = $_ | ConvertFrom-Json
        if ($item.reason -eq 'build-script-executed' -and $item.package_id -like '*#oxidex-desktop@*') {
            $env:OUT_DIR = $item.out_dir
        }
        if ($item.target.name -in $libraries) {
            $lib = $item.filenames | Where-Object { $_ -like '*.rlib' }
            if ($lib) { $externs += @('--extern', "$($item.target.name)=$lib") }
        }
        foreach ($file in $item.filenames) {
            if ($file -match '.(rlib|dll)$') { $paths += "-Ldependency=$(Split-Path $file)" }
        }
        foreach ($path in $item.linked_paths) { $paths += "-L$path" }
    }
if ($LASTEXITCODE -or !$env:OUT_DIR -or $externs.Count -ne 2 * $libraries.Count) { throw 'Missing Cargo artifacts.' }
$env:CARGO_MANIFEST_DIR = (Resolve-Path src-tauri).Path
$env:CARGO_PKG_NAME = 'oxidex-desktop'
$env:CARGO_PKG_AUTHORS = 'Oxidex'
$env:CARGO_PKG_DESCRIPTION = 'Shared buffer contract fixture'
$env:CARGO_PKG_VERSION = '0.0.0'
$compiler = if ($Check) { 'clippy-driver' } else { 'rustc' }
$target = (Resolve-Path target).Path
$mode = if ($Development) { 'dev' } else { 'embedded' }
$binary = Join-Path $target "webview2-shared-buffer-$mode.exe"
$argsFile = "$binary.args"
[IO.File]::WriteAllLines($argsFile, [string[]]($paths | Sort-Object -Unique))
& $compiler --edition 2024 -D warnings "@$argsFile" @externs experiments/webview2-shared-buffer.rs -o $binary
if ($LASTEXITCODE -or $Check) { exit $LASTEXITCODE }

foreach ($control in @('disabled','enabled')) {
    $dir = Join-Path $target ("shared-buffer-" + [guid]::NewGuid().ToString('N'))
    [void](New-Item -ItemType Directory -Path $dir)
    $info = [Diagnostics.ProcessStartInfo]::new($binary, $control)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.EnvironmentVariables['OXIDEX_SHARED_FIXTURE_DIR'] = $dir
    try {
        $process = [Diagnostics.Process]::Start($info)
        $output = $process.StandardOutput.ReadToEndAsync()
        $errors = $process.StandardError.ReadToEndAsync()
        if (!$process.WaitForExit(15000)) {
            $process.Kill()
            $process.WaitForExit()
            $output.Result
            $errors.Result
            throw 'Shared buffer fixture timed out.'
        }
        Write-Output "$mode / $control"
        $output.Result
        $errors.Result
        if ($process.ExitCode -ne 0) { throw "Shared buffer fixture failed: $($process.ExitCode)." }
    } finally {
        $resolved = Get-Item -LiteralPath $dir
        if ($resolved.FullName -ne $dir -or $resolved.Parent.FullName -ne $target -or
            $resolved.Name -notmatch '^shared-buffer-[0-9a-f]{32}$' -or
            ($resolved.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Unexpected fixture profile path.'
        }
        Start-Sleep -Seconds 1
        Remove-Item -LiteralPath $dir -Recurse -Force
    }
}
