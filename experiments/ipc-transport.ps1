# Run at the repository root after npm.cmd run build. Windows desktop only.
$ErrorActionPreference = 'Stop'
$testBinary = cargo test --release --locked --offline -p oxidex-desktop --lib --features custom-protocol --no-run --message-format=json-render-diagnostics |
    ForEach-Object {
        $item = $_ | ConvertFrom-Json
        if ($item.target.name -eq 'oxidex_desktop' -and $item.profile.test) { $item.executable }
    }
if ($LASTEXITCODE -or !$testBinary -or $testBinary -is [array]) { throw 'Expected one release test binary.' }

function Get-WebViewIds($RootId) {
    $rows = Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -Property ProcessId,ParentProcessId
    $parents = @($RootId)
    while ($parents.Count) {
        $parents = @($rows | Where-Object { $_.ParentProcessId -in $parents } | ForEach-Object { $_.ProcessId })
        $parents
    }
}

function Invoke-TransportSample([string]$Route, [int]$Bytes, [int]$Count) {
    if ((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory -lt 2MB) { throw 'Need 2 GiB free RAM (reported in KiB).' }
    $directory = Join-Path (Resolve-Path target).Path ("a21-" + [guid]::NewGuid().ToString('N'))
    [void](New-Item -ItemType Directory -Path $directory)
    $test = [Diagnostics.Process]::new()
    $info = $test.StartInfo
    $info.FileName = $testBinary
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.Arguments = '--ignored --exact ipc::tests::measurement::measure_ingress --nocapture'
    $info.EnvironmentVariables['OXIDEX_PROFILE'] = $directory
    $info.EnvironmentVariables['OXIDEX_ROUTE'] = $Route
    $info.EnvironmentVariables['OXIDEX_BYTES'] = "$Bytes"
    $info.EnvironmentVariables['OXIDEX_COUNT'] = "$Count"
    $started = $false
    $children = @()
    try {
        $started = $test.Start()
        if (!$started) { throw 'Failed to start test.' }
        $writer = [IO.StreamWriter]::new($test.StandardInput.BaseStream, [Text.UTF8Encoding]::new($false))
        $writer.AutoFlush = $true
        do {
            $read = $test.StandardOutput.ReadLineAsync()
            if (!$read.Wait(15000) -or $null -eq $read.Result) { throw "Missing READY for $Route $Bytes." }
        } until ($read.Result -match 'A21_READY')
        Start-Sleep -Milliseconds 250
        $ids = @(Get-WebViewIds $test.Id)
        if ($ids.Count -lt 2) { throw 'Expected isolated WebView2 descendants.' }
        $children = @($ids | ForEach-Object { [Diagnostics.Process]::GetProcessById($_) })
        $read = $test.StandardOutput.ReadLineAsync()
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $samples = 0
        $done = $null
        do {
            $test.Refresh()
            $rust = $test.WorkingSet64
            $web = 0L
            foreach ($child in $children) {
                $child.Refresh()
                $web += $child.WorkingSet64
            }
            if ($rust + $web -gt 1GB -or $timer.ElapsedMilliseconds -gt 20000) { throw 'Sample safety stop.' }
            if ($samples -eq 0) {
                $rustBase = $rust
                $webBase = $web
                $rustBefore = $test.PeakWorkingSet64
                $webMax = $web
                $writer.WriteLine('continue')
            }
            $webMax = [Math]::Max($webMax, $web)
            if ($null -eq $done) {
                $samples++
                if ($read.IsCompleted) {
                    if ($read.Result -notmatch 'A21_DONE') { throw "Missing DONE for $Route $Bytes." }
                    $done = $timer.ElapsedMilliseconds
                }
            }
            [Threading.Thread]::Sleep(5)
        } until ($null -ne $done -and $timer.ElapsedMilliseconds -ge $done + 1000)
        $rustPeak = $test.PeakWorkingSet64
        if (Compare-Object $ids @(Get-WebViewIds $test.Id)) { throw 'WebView2 process set changed.' }
        $writer.WriteLine('continue')
        if (!$test.WaitForExit(5000) -or $test.ExitCode -ne 0) { throw 'Test failed to exit cleanly.' }
        "$Route,$Bytes,$Count,$samples,$($ids.Count),$rustBase,$rustBefore,$rustPeak,$rust,$webBase,$webMax,$web"
    } finally {
        if ($started -and !$test.HasExited) { $test.Kill(); $test.WaitForExit() }
        $test.Dispose()
        foreach ($child in $children) {
            if (!$child.WaitForExit(5000)) { throw 'WebView2 still running.' }
            $child.Dispose()
        }
        if ((Resolve-Path -LiteralPath $directory).Path -ne $directory -or
            (Split-Path $directory) -ne (Resolve-Path target).Path -or
            (Split-Path $directory -Leaf) -notmatch '^a21-[0-9a-f]{32}$' -or
            (Get-Item -LiteralPath $directory).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Unexpected profile path.'
        }
        Remove-Item -LiteralPath $directory -Recurse -Force
    }
}

'route,bytes,count,samples,children,rust_base,rust_peak_before,rust_peak,rust_after,web_base,web_max,web_after'
foreach ($route in 'raw','json','fallback') {
    foreach ($size in 262144,262145,1MB,4MB,16MB) { Invoke-TransportSample $route $size 1 }
    Invoke-TransportSample $route 1MB 4
}
Invoke-TransportSample bytes 262144 1
Invoke-TransportSample override 4MB 1
