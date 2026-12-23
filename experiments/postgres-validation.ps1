# Run from the repository root with Docker Desktop using Linux containers.
param([switch]$SkipTls, [switch]$Core, [switch]$Engine, [switch]$Desktop, [switch]$Development, [switch]$Load, [switch]$Renderer, [switch]$ParentLoss, [switch]$DisconnectChecks, [switch]$Interactive, [switch]$DialogProbe, [switch]$Benchmark, [switch]$BenchmarkSmoke,
    [ValidateSet('Cancel','Invalid')][string]$InteractiveCase,
    [ValidateSet('frame-limit','concurrency')][string]$SmokeFocus,
    [switch]$Workspace, [switch]$Explorer, [switch]$Measure, [switch]$Narrator, [switch]$Cycles, [switch]$Reopen,
    [switch]$InstalledFixture)

$ErrorActionPreference = 'Stop'
if ($InstalledFixture -and $PSBoundParameters.Count -ne 1) { throw 'Use InstalledFixture alone.' }
if ($Engine -and ($SkipTls -or $Core -or $Benchmark -or $BenchmarkSmoke)) {
    throw 'Engine validation requires its own TLS fixture run.'
}
if (($Desktop -and ($Engine -or $SkipTls -or $Core -or $Benchmark -or $BenchmarkSmoke)) -or ($Development -and !$Desktop)) {
    throw 'Desktop validation requires its own TLS fixture run.'
}
if ($Load -and (!$Desktop -or $Development)) { throw 'Load requires the embedded desktop fixture.' }
if ($Renderer -and (!$Desktop -or $Development -or $Load)) { throw 'Renderer requires the embedded desktop fixture.' }
if ($Workspace -and (!$Desktop -or $Development -or $Load -or $Renderer -or $ParentLoss -or $DisconnectChecks -or $Interactive -or $DialogProbe)) {
    throw 'Workspace requires the embedded desktop fixture alone.'
}
if ($Explorer -and (!$Desktop -or $Development -or $Load -or $Renderer -or $ParentLoss -or $DisconnectChecks -or $Interactive -or $DialogProbe -or $Workspace)) {
    throw 'Explorer requires the embedded desktop fixture alone.'
}
if ($Measure -and !$Explorer) { throw 'Measure requires Explorer.' }
if ($Reopen -and !$ParentLoss) { throw 'Reopen requires ParentLoss.' }
if ($Cycles -and (!$Explorer -or $Measure -or $Narrator)) { throw 'Cycles requires Explorer alone.' }
if ($Narrator -and (!$Explorer -or $Measure)) { throw 'Narrator requires Explorer without Measure.' }
if ($DisconnectChecks -and (!$Desktop -or $Development -or $Load -or $Renderer)) {
    throw 'DisconnectChecks requires the protected desktop lifecycle fixture.'
}
if ($ParentLoss -and (!$Desktop -or $Development -or $Load -or $Renderer)) {
    throw 'ParentLoss requires the protected desktop lifecycle fixture.'
}
if (($Interactive -or $DialogProbe) -and (!$Desktop -or $Development -or $Load -or $Renderer -or $ParentLoss -or $DisconnectChecks -or ($Interactive -and $DialogProbe))) {
    throw 'Choose Interactive or DialogProbe with the protected desktop fixture alone.'
}
if ($InteractiveCase -and !$Interactive) { throw 'InteractiveCase requires Interactive.' }
$nativeFixture = $Engine -or $Desktop
function Read-BenchmarkLine($Process, [string]$Prefix) {
    for ($i = 0; $i -lt 20; $i++) {
        $read = $Process.StandardOutput.ReadLineAsync()
        if (!$read.Wait(120000)) { throw 'Benchmark output timed out.' }
        $line = $read.Result
        if ($null -eq $line) { break }
        if ($line.StartsWith($Prefix)) { return $line }
    }
    throw 'Missing benchmark barrier.'
}

function Invoke-BenchmarkSample([string]$Case, [int]$Iteration) {
    $process = New-Object System.Diagnostics.Process
    $info = $process.StartInfo
    $info.FileName = $testBinary
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.Arguments = "--ignored --exact $benchmarkTest --nocapture"
    $info.EnvironmentVariables['OXIDEX_BENCH_CASE'] = $Case
    $started = $false
    try {
        $started = $process.Start()
        if (!$started) { throw 'Cannot start benchmark.' }
        $inputPipe = $process.StandardInput.BaseStream
        $writer = [IO.StreamWriter]::new($inputPipe, [Text.UTF8Encoding]::new($false))
        $writer.AutoFlush = $true
        if (!$BenchmarkSmoke) {
            $writer.WriteLine([string]$port)
            $writer.WriteLine($caPath)
            docker exec $fixture cat /run/oxidex/password | ForEach-Object { $writer.WriteLine($_) }
            if ($LASTEXITCODE -ne 0) { throw 'Could not read fixture password.' }
        }
        [void](Read-BenchmarkLine $process 'OXIDEX_READY')
        $process.Refresh()
        $baseline = $process.WorkingSet64
        $writer.WriteLine('continue')
        $result = Read-BenchmarkLine $process 'OXIDEX_RESULT '
        $process.Refresh()
        $peak = $process.PeakWorkingSet64
        $writer.WriteLine('continue')
        if (!$process.WaitForExit(10000) -or $process.ExitCode -ne 0) { throw 'Benchmark failed.' }
        if ($Iteration -gt 0) {
            $metrics = $result.Substring('OXIDEX_RESULT '.Length)
            Write-Output "$Case,$Iteration,$metrics,$baseline,$peak"
        }
    } finally {
        if ($started -and !$process.HasExited) { $process.Kill(); $process.WaitForExit() }
        $process.Dispose()
    }
}

function Invoke-BenchmarkMatrix {
    Write-Output 'case,iteration,first_us,terminal_us,delivered_rows,delivered_bytes,delivered_rows_s,cancel_us,cleanup_us,first_samples,first_min_us,first_median_us,first_max_us,terminal_samples,terminal_min_us,terminal_median_us,terminal_max_us,baseline_ws_bytes,peak_ws_bytes'
    $cases = @('rows100','rows1000','rows10000','rows100000','rows1000000',
        'field64k','field1m','field16m','parallel5','parallel10','parallel20',
        'slow','pause','cancel-execute','cancel-stream')
    if ($BenchmarkSmoke) { $cases = @('smoke-rows100','smoke-frame-limit','smoke-field16m','smoke-cancel-stream') }
    if ($SmokeFocus -eq 'frame-limit') { $cases = @('smoke-frame-limit') }
    if ($SmokeFocus -eq 'concurrency') { $cases = @('smoke-rows100','smoke-parallel5','smoke-parallel10','smoke-parallel20','smoke-slow','smoke-pause') }
    foreach ($case in $cases) {
        $samples = if ($SmokeFocus -eq 'frame-limit') { 10 } else { 3 }
        foreach ($iteration in 0..$samples) { Invoke-BenchmarkSample $case $iteration }
    }
}

if ($SmokeFocus -and !$BenchmarkSmoke) { throw 'SmokeFocus requires BenchmarkSmoke.' }
if ($Benchmark -or $BenchmarkSmoke) {
    if ($Core -or $SkipTls -or ($Benchmark -and $BenchmarkSmoke)) { throw 'Choose one benchmark mode alone.' }
    $benchmarkTest = 'session::tests::execution::benchmark::release_measurement'
    $testBinary = cargo test --locked -p oxidex-core --lib --release --no-run --message-format=json |
        ForEach-Object {
            $artifact = $_ | ConvertFrom-Json
            if ($artifact.target.name -eq 'oxidex_core' -and $artifact.profile.test) { $artifact.executable }
        }
    if ($LASTEXITCODE -ne 0 -or !$testBinary) { throw 'Release benchmark build failed.' }
    $tests = & $testBinary --list --ignored
    if ($LASTEXITCODE -ne 0 -or $tests -notcontains "${benchmarkTest}: test") { throw 'Missing benchmark.' }
    if ($BenchmarkSmoke) {
        Invoke-BenchmarkMatrix
        return
    }
}
if ($Core -and $SkipTls) { throw 'Core validation requires TLS.' }
if ($nativeFixture) {
    $features = @()
    if ($Desktop -and !$Development) { $features = @('--features', 'custom-protocol') }
    if ($Interactive -or $DialogProbe) { $features = @('--features', 'profile-review') }
    if ($Load -or $Renderer -or $Measure -or $Cycles -or $ParentLoss -or $DialogProbe) { $features += '--release' }
    $testBinary = cargo test --locked -p oxidex-desktop --test engine --no-run --message-format=json @features |
        ForEach-Object {
            $artifact = $_ | ConvertFrom-Json
            if ($artifact.target.name -eq 'engine' -and $artifact.target.kind -contains 'test') {
                $artifact.executable
            }
        }
    if ($LASTEXITCODE -ne 0 -or !$testBinary) { throw 'Engine test build failed.' }
    $testNames = if ($Interactive) {
        switch ($InteractiveCase) {
            'Cancel' { 'desktop::postgres_17_native_dialog_cancel' }
            'Invalid' { 'desktop::postgres_17_native_dialog_invalid' }
            default {
                @('desktop::postgres_17_native_dialog_allow', 'desktop::postgres_17_native_dialog_cancel',
                  'desktop::postgres_17_native_dialog_invalid')
            }
        }
    } elseif ($DialogProbe) {
        @('desktop::postgres_17_native_dialog_codec_tls',
          'desktop::postgres_17_native_dialog_codec_without_ca',
          'desktop::postgres_17_native_saved_profile_tls',
          'desktop::native_shutdown_before_controller')
    } elseif ($Engine) { @('postgres_17_engine_sessions', 'csv::postgres_17_csv_transfer') } elseif ($Reopen) {
        @('desktop::postgres_17_desktop_parent_loss', 'desktop::postgres_17_desktop_window_close') * 5
    } elseif ($ParentLoss) {
        @('desktop::postgres_17_desktop_parent_loss', 'desktop::postgres_17_desktop_renderer')
    } elseif ($Renderer) {
        @('desktop::postgres_17_desktop_renderer') * 4
    } elseif ($Workspace) {
        @('desktop::postgres_17_desktop_renderer', 'desktop::postgres_17_desktop_read_only', 'desktop::postgres_17_desktop_consumer_loss')
    } elseif ($Narrator) {
        @('desktop::postgres_17_desktop_narrator')
    } elseif ($Cycles) {
        'desktop::postgres_17_desktop_catalog_cycles'
    } elseif ($Explorer) {
        @('desktop::postgres_17_desktop_catalog') * $(if ($Measure) { 4 } else { 1 }) + 'desktop::postgres_17_desktop_catalog_restricted'
    } elseif ($Load) {
        @('desktop::postgres_17_desktop_load') * 4
    } else {
        @('desktop::postgres_17_desktop_explicit_exit',
          'desktop::postgres_17_desktop_window_close',
          'desktop::postgres_17_desktop_engine_loss')
    }
    if ($Desktop -and !$Development -and !$Load -and !$Renderer -and !$Workspace -and !$Explorer -and !$ParentLoss -and !$Interactive -and !$DialogProbe) {
        $testNames += @('desktop::postgres_17_desktop_browser_loss',
          'desktop::postgres_17_desktop_consumer_loss', 'desktop::postgres_17_desktop_renderer_loss',
          'desktop::postgres_17_desktop_parent_loss', 'desktop::postgres_17_desktop_renderer', 'desktop::postgres_17_desktop_read_only')
    }
} elseif ($Core) {
    $testBinary = cargo test --locked -p oxidex-core --lib --no-run --message-format=json |
        ForEach-Object {
            $artifact = $_ | ConvertFrom-Json
            if ($artifact.target.name -eq 'oxidex_core' -and $artifact.profile.test) {
                $artifact.executable
            }
        }
    if ($LASTEXITCODE -ne 0 -or !$testBinary) { throw 'Core test build failed.' }
    $testNames = @(
        'connection::tests::postgres_17_fixture'
        'session::tests::postgres_17_sessions'
        'session::tests::postgres_17_lifecycle'
        'session::tests::execution::postgres_17_execution'
        'session::tests::execution::streaming::postgres_17_streaming'
        'session::tests::execution::cancellation::postgres_17_cancellation'
        'session::tests::execution::audit::postgres_17_audit'
        'session::tests::execution::safeguards::postgres_17_safeguards'
    )
    $tests = & $testBinary --list --ignored
    if ($LASTEXITCODE -ne 0) { throw 'Core test discovery failed.' }
    foreach ($testName in $testNames) {
        if ($tests -notcontains "${testName}: test") { throw "Missing test $testName." }
    }
} elseif (!$Benchmark -and !$InstalledFixture) {
    cargo build --locked --example postgres_driver
    if ($LASTEXITCODE -ne 0) { throw 'Driver example build failed.' }
}
if (!$Benchmark -and !$Core -and !$nativeFixture -and !$SkipTls -and !$InstalledFixture) {
    cargo build --locked --manifest-path experiments/postgres-tls/Cargo.toml
    if ($LASTEXITCODE -ne 0) { throw 'TLS experiment build failed.' }
}

# The image's entrypoint starts PostgreSQL after creating the private fixture.
$bootstrap = @'
set -eu
umask 077
cd /run/oxidex
openssl rand -hex 32 > password
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=OxidexTestCA -addext basicConstraints=critical,CA:TRUE -keyout ca.key -out ca.crt
openssl req -newkey rsa:2048 -nodes -subj /CN=localhost -keyout server.key -out server.csr
printf '%s\n' subjectAltName=DNS:localhost,IP:127.0.0.1 extendedKeyUsage=serverAuth basicConstraints=CA:FALSE > extensions
openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 1 -extfile extensions -out server.crt
openssl x509 -in ca.crt -outform DER -out ca.der
chown postgres:postgres server.crt server.key password
export POSTGRES_USER=oxidex_probe POSTGRES_DB=oxidex_probe POSTGRES_PASSWORD_FILE=/run/oxidex/password
exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/run/oxidex/server.crt -c ssl_key_file=/run/oxidex/server.key
'@

if ($DisconnectChecks) {
    $bootstrap = $bootstrap.Replace('exec docker-entrypoint.sh postgres -c ssl=on',
        'exec docker-entrypoint.sh postgres -c client_connection_check_interval=1000 -c ssl=on')
}
$fixture = docker create --publish 127.0.0.1::5432 --tmpfs /var/lib/postgresql/data --tmpfs /run/oxidex:mode=755 --entrypoint bash postgres:17-bookworm -c ($bootstrap.Replace("`r", ''))
if ($LASTEXITCODE -ne 0 -or $fixture -notmatch '^[a-f0-9]{64}$') {
    throw 'Could not create an isolated PostgreSQL 17 container.'
}
try {
    docker start $fixture | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Could not start the fixture.' }
    $ready = $false
    foreach ($attempt in 1..60) {
        docker exec $fixture pg_isready -q -h 127.0.0.1 -U oxidex_probe -d oxidex_probe
        if ($LASTEXITCODE -eq 0) {
            $ready = $true
            break
        }
        Start-Sleep -Seconds 1
    }
    if (!$ready) { throw 'The isolated database did not become ready.' }
    if ($Explorer) {
        $catalogEncoding = $OutputEncoding
        try {
            $OutputEncoding = [Text.UTF8Encoding]::new($false)
            Get-Content -Encoding UTF8 -Raw .\src-tauri\tests\engine\catalog-fixture.sql |
                docker exec -i $fixture psql -Xq -v ON_ERROR_STOP=1 -U oxidex_probe -d oxidex_probe
            if ($LASTEXITCODE -ne 0) { throw 'Could not provision catalog fixtures in the disposable database.' }
        } finally {
            $OutputEncoding = $catalogEncoding
        }
    }
    if ($testNames -contains 'desktop::postgres_17_desktop_read_only' -or $testNames -contains 'csv::postgres_17_csv_transfer') {
        Get-Content -Raw .\src-tauri\tests\engine\read-only-fixture.sql |
            docker exec -i $fixture psql -Xq -v ON_ERROR_STOP=1 -U oxidex_probe -d oxidex_probe
        if ($LASTEXITCODE -ne 0) { throw 'Could not provision a restricted login in the disposable fixture.' }
        $policy = Get-Content -Raw .\crates\oxidex-core\src\connection\read_only_role.sql |
            docker exec -i -e 'PGOPTIONS=-c default_transaction_read_only=on -c search_path=pg_catalog,public' $fixture psql -XAtq -v ON_ERROR_STOP=1 -U oxidex_reader -d oxidex_probe
        if ($LASTEXITCODE -ne 0 -or $policy -ne 't|t|t|t|t|t|t|t|t') {
            $criteria = if ($policy -match '^[tf](\|[tf]){8}$') { $policy } else { 'unavailable' }
            throw "Disposable login policy check failed (default, attributes, memberships, ownership, infrastructure, database, schemas, routines, relations): $criteria."
        }
    }
    $address = docker port $fixture 5432/tcp
    if ($LASTEXITCODE -ne 0 -or $address -notmatch '^127\.0\.0\.1:(\d+)$') {
        throw 'Expected a loopback port mapping.'
    }
    $port = $Matches[1]
    if (!$Core -and !$nativeFixture -and !$Benchmark -and !$InstalledFixture) {
        docker exec $fixture cat /run/oxidex/password | & .\target\debug\examples\postgres_driver.exe $port
        if ($LASTEXITCODE -ne 0) { throw 'Driver validation failed.' }
    }
    if (!$SkipTls) {
        $caPath = [System.IO.Path]::GetTempFileName()
        try {
            $encodedCa = docker exec $fixture base64 /run/oxidex/ca.der
            if ($LASTEXITCODE -ne 0) { throw 'Could not read the public test CA.' }
            $caBytes = [Convert]::FromBase64String(($encodedCa -join ''))
            if ($caBytes.Length -eq 0) { throw 'The public test CA is empty.' }
            [IO.File]::WriteAllBytes($caPath, $caBytes)
            if ($InstalledFixture) {
                docker exec $fixture postgres --version
                Write-Host "User name: ca:oxidex_probe@127.0.0.1:$port/oxidex_probe"
                Write-Host "Read the disposable password in a private terminal: docker exec $fixture cat /run/oxidex/password"
                Write-Host "Select All files and open this DER certificate: $caPath"
                Read-Host 'Run the installed query and keep its session open. Press Enter to check server TLS' | Out-Null
                $verified = docker exec $fixture psql -XAt -U oxidex_probe -d oxidex_probe -c "SELECT count(*) FROM pg_stat_ssl s JOIN pg_stat_activity a USING (pid) WHERE s.ssl AND a.usename='oxidex_probe' AND a.client_addr IS NOT NULL"
                if ($LASTEXITCODE -or [int]$verified -lt 1) { throw 'No verified fixture TLS session observed.' }
                Write-Host "Server reports $verified encrypted client session(s)."
                Read-Host 'Close Oxidex normally, restart for the privacy check and close it again. Press Enter to finish' | Out-Null
                $remaining = docker exec $fixture psql -XAt -U oxidex_probe -d oxidex_probe -c "SELECT count(*) FROM pg_stat_activity WHERE backend_type='client backend' AND pid<>pg_backend_pid()"
                if ($LASTEXITCODE -or $remaining -ne '0') { throw 'Backend release unconfirmed.' }
                Write-Host 'Fixture client backends after installed run: 0'
                return
            }
            if ($Benchmark) {
                $version = docker exec $fixture postgres --version
                if ($LASTEXITCODE -ne 0 -or $version -notmatch 'PostgreSQL\) 17\.') { throw 'Expected PostgreSQL 17.' }
                Write-Host $version
                docker inspect --format '{{.Image}}' $fixture | Out-Host
                if ($LASTEXITCODE -ne 0) { throw 'Image inspection failed.' }
                Invoke-BenchmarkMatrix
            } elseif ($Core -or $nativeFixture) {
                if ($nativeFixture) {
                    $version = docker exec $fixture postgres --version
                    if ($LASTEXITCODE -ne 0 -or $version -notmatch 'PostgreSQL\) 17\.') { throw 'Expected PostgreSQL 17.' }
                    Write-Host $version
                }
                $previousEncoding = $OutputEncoding
                try {
                    $OutputEncoding = [System.Text.UTF8Encoding]::new($false)
                    $testFlags = @('--ignored', '--exact')
                    if ($nativeFixture) { $testFlags += '--nocapture' }
                    $iteration = 0
                    $failedSamples = @()
                    foreach ($testName in $testNames) {
                        if ($Load -or $Renderer -or ($Measure -and $testName -eq 'desktop::postgres_17_desktop_catalog')) {
                            Write-Host "Desktop load sample $iteration (0 is warmup)"
                        }
                        if ($Interactive) {
                            switch ($testName) {
                                'desktop::postgres_17_native_dialog_allow' {
                                    Write-Host "Authorize oxidex_probe@127.0.0.1:$port/oxidex_probe in the native dialog."
                                    Write-Host "Read the disposable password in a separate local terminal: docker exec $fixture cat /run/oxidex/password"
                                }
                                'desktop::postgres_17_native_dialog_cancel' { Write-Host 'Cancel the authorization dialog.' }
                                'desktop::postgres_17_native_dialog_invalid' { Write-Host 'Submit invalid as User name and any disposable password.' }
                            }
                        }
                        & {
                            $port
                            $caPath
                            docker exec $fixture cat /run/oxidex/password
                            if ($LASTEXITCODE -ne 0) { throw 'Could not read fixture password.' }
                        } | & $testBinary @testFlags $testName
                        $hardLoss = $testName -match '_(engine_loss|parent_loss)$'
                        if ($LASTEXITCODE -ne 0) {
                            if (!$Renderer -and !$Measure -and !$hardLoss) { throw "Validation failed for $testName." }
                            $failedSamples += $iteration
                        }
                        if ($Reopen -and $hardLoss) {
                            $iteration++
                            continue
                        }
                        if ($nativeFixture) {
                            $recovery = [Diagnostics.Stopwatch]::StartNew()
                            $countSql = "SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend' AND pid <> pg_backend_pid()"
                            $deadlineMs = if ($hardLoss -or $Reopen) { 40000 } else { 5000 }
                            $reportedDelay = $false
                            do {
                                $count = docker exec $fixture psql -XAt -U oxidex_probe -d oxidex_probe -c $countSql
                                if ($LASTEXITCODE -ne 0) { throw 'Could not verify backend release.' }
                                if ($count -eq '0') { break }
                                if ($hardLoss -and !$reportedDelay -and $recovery.ElapsedMilliseconds -ge 5000) {
                                    Write-Host "Abrupt loss: $count remote client backends still active after five seconds; SQL outcome remains unknown."
                                    $reportedDelay = $true
                                }
                                Start-Sleep -Milliseconds 250
                            } while ($recovery.ElapsedMilliseconds -lt $deadlineMs)
                            if ($count -ne '0') { throw "Fixture backend release was unconfirmed for $testName." }
                            Write-Host "Fixture client backends after $($testName): 0 ($($recovery.ElapsedMilliseconds) ms after local test)"
                        }
                        $iteration++
                    }
                    if ($failedSamples.Count) {
                        throw "Local test failures at sample offsets $($failedSamples -join ', ')."
                    }
                } finally {
                    $OutputEncoding = $previousEncoding
                }
            } else {
                docker exec $fixture cat /run/oxidex/password | & .\experiments\postgres-tls\target\debug\postgres-tls.exe $port $caPath
                if ($LASTEXITCODE -ne 0) { throw 'TLS validation failed.' }
            }
        } finally {
            Remove-Item -LiteralPath $caPath -Force
        }
    }
} finally {
    docker rm --force --volumes $fixture | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Failed to remove fixture $fixture." }
}
