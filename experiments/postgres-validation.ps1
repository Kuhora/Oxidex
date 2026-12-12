# Run from the repository root with Docker Desktop using Linux containers.
param([switch]$SkipTls, [switch]$Core)

$ErrorActionPreference = 'Stop'
if ($Core -and $SkipTls) { throw 'Core validation requires TLS.' }
if ($Core) {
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
    )
    $tests = & $testBinary --list --ignored
    if ($LASTEXITCODE -ne 0) { throw 'Core test discovery failed.' }
    foreach ($testName in $testNames) {
        if ($tests -notcontains "${testName}: test") { throw "Missing test $testName." }
    }
} else {
    cargo build --locked --example postgres_driver
    if ($LASTEXITCODE -ne 0) { throw 'Driver example build failed.' }
}
if (!$Core -and !$SkipTls) {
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
    $address = docker port $fixture 5432/tcp
    if ($LASTEXITCODE -ne 0 -or $address -notmatch '^127\.0\.0\.1:(\d+)$') {
        throw 'Expected a loopback port mapping.'
    }
    $port = $Matches[1]
    if (!$Core) {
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
            if ($Core) {
                $previousEncoding = $OutputEncoding
                try {
                    $OutputEncoding = [System.Text.UTF8Encoding]::new($false)
                    foreach ($testName in $testNames) {
                        & {
                            $port
                            $caPath
                            docker exec $fixture cat /run/oxidex/password
                            if ($LASTEXITCODE -ne 0) { throw 'Could not read fixture password.' }
                        } | & $testBinary --ignored --exact $testName
                        if ($LASTEXITCODE -ne 0) { throw "Core validation failed for $testName." }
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
