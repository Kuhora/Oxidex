param([switch]$Desktop)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$image = 'mongo@sha256:409c6c0c62512e19f2b24460e17d5114ed147d555ef4b782d72c902cb816c81c'
$label = [Guid]::NewGuid().ToString('N')
$tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$fixture = Join-Path $tempRoot "oxidex-mongo-$label"
$openssl = 'C:\Program Files\Git\usr\bin\openssl.exe'
# Run from the repository root with Docker Desktop in Linux container mode.
$binary = cargo test --locked -p oxidex-desktop --features custom-protocol --test engine --no-run --message-format=json |
    ForEach-Object {
        $artifact = ConvertFrom-Json -InputObject $_
        if ($artifact.target.name -eq 'engine' -and $artifact.target.kind -contains 'test') {
            $artifact.executable
        }
    }
if ($LASTEXITCODE -ne 0 -or !$binary) { throw 'MongoDB fixture test build failed.' }
$container = $null
$probe = $null

function Invoke-OpenSsl {
    & $openssl @args 2>$null | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Fixture certificate generation failed.' }
}

try {
    if (!(Test-Path -LiteralPath $binary -PathType Leaf)) { throw 'The engine test executable is missing.' }
    [IO.Directory]::CreateDirectory($fixture) | Out-Null
    $ca = Join-Path $fixture 'ca.pem'
    $caKey = Join-Path $fixture 'ca-key.pem'
    $serverKey = Join-Path $fixture 'server-key.pem'
    $serverReq = Join-Path $fixture 'server.csr'
    $serverCert = Join-Path $fixture 'server-cert.pem'
    $serverPem = Join-Path $fixture 'server.pem'
    $extension = Join-Path $fixture 'server.ext'
    Set-Content -LiteralPath $extension -Value 'subjectAltName=IP:127.0.0.1','extendedKeyUsage=serverAuth' -Encoding ascii
    Invoke-OpenSsl req -new -x509 -nodes -newkey rsa:2048 -days 1 -subj '/CN=Oxidex Mongo Fixture CA' -addext 'basicConstraints=critical,CA:TRUE' -keyout $caKey -out $ca
    Invoke-OpenSsl req -new -nodes -newkey rsa:2048 -subj '/CN=fixture.invalid' -keyout $serverKey -out $serverReq
    Invoke-OpenSsl x509 -req -in $serverReq -CA $ca -CAkey $caKey -CAcreateserial -days 1 -extfile $extension -out $serverCert
    $der = Join-Path $fixture 'ca.der'
    Invoke-OpenSsl x509 -in $ca -outform DER -out $der
    [IO.File]::WriteAllText($serverPem, [IO.File]::ReadAllText($serverCert) + [IO.File]::ReadAllText($serverKey))

    $rootSecret = [Guid]::NewGuid().ToString('N') + [Guid]::NewGuid().ToString('N')
    $readSecret = [Guid]::NewGuid().ToString('N') + [Guid]::NewGuid().ToString('N')
    [IO.File]::WriteAllText((Join-Path $fixture 'root-pass'), $rootSecret)
    [IO.File]::WriteAllText((Join-Path $fixture 'read-pass'), $readSecret)
    Set-Content -LiteralPath (Join-Path $fixture 'setup.js') -Encoding ascii -Value @'
const fs = require('fs');
const admin = db.getSiblingDB('admin');
const root = fs.readFileSync('/fixture/root-pass', 'utf8');
const reader = fs.readFileSync('/fixture/read-pass', 'utf8');
admin.createUser({user: 'fixture_admin', pwd: root, roles: ['root']});
admin.auth('fixture_admin', root);
admin.createUser({user: 'fixture_read', pwd: reader, roles: [{role: 'read', db: 'probe'}]});
db.getSiblingDB('probe').items.insertMany(Array.from({length: 12}, (_, _id) => ({_id, value: 'fixture'})));
db.getSiblingDB('probe').large.insertOne({value: 'x'.repeat(70000)});
db.getSiblingDB('probe').stress.insertOne({value: 'x'.repeat(12 * 1024 * 1024)});
db.getSiblingDB('probe').typed.insertOne({value: NumberLong('9007199254740993'), text: '<b>inert</b>'});
db.getSiblingDB('probe').budget.insertMany(Array.from({length: 10}, () => ({value: 'x'.repeat(50000)})));
db.getSiblingDB('invisible').items.insertOne({fixture: true});
'@

    $container = docker run --detach --label "oxidex.mongo-proof=$label" --publish '127.0.0.1::27017' `
        --tmpfs /data/db --tmpfs /data/configdb --mount "type=bind,source=$fixture,target=/fixture,readonly" `
        --entrypoint mongod $image --bind_ip_all --auth --tlsMode requireTLS `
        --tlsCertificateKeyFile /fixture/server.pem --tlsCAFile /fixture/ca.pem `
        --tlsAllowConnectionsWithoutCertificates --setParameter enableTestCommands=1
    if ($LASTEXITCODE -ne 0 -or $container -notmatch '^[a-f0-9]{64}$') { throw 'Could not start the MongoDB fixture.' }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        $logs = docker logs $container 2>&1
        $ready = $logs | Select-String 'Waiting for connections'
        if ($ready) { break }
        if ((docker inspect --format '{{.State.Status}}' $container) -eq 'exited') {
            $logs | Select-Object -Last 10 | Out-Host
            throw 'The MongoDB fixture exited.'
        }
        Start-Sleep -Milliseconds 250
    } while ($watch.Elapsed.TotalSeconds -lt 20)
    if (!$ready) { throw 'The MongoDB fixture did not become ready.' }
    docker exec $container mongosh --quiet --norc --host 127.0.0.1 --tls --tlsCAFile /fixture/ca.pem --file /fixture/setup.js
    if ($LASTEXITCODE -ne 0) { throw 'MongoDB setup failed.' }
    $null = docker exec $container mongosh --quiet --norc 'mongodb://127.0.0.1:27017/?serverSelectionTimeoutMS=1000' --eval 'db.adminCommand({ping:1})' 2>&1
    if ($LASTEXITCODE -eq 0) { throw 'The fixture accepted plaintext connections.' }
    Write-Output 'Fixture rejected plaintext transport'
    $endpoint = docker port $container 27017/tcp
    if ($LASTEXITCODE -ne 0 -or $endpoint -notmatch '^127\.0\.0\.1:(\d+)$') { throw 'The fixture is not bound to loopback.' }
    $env:OX_MONGO_PROOF_PORT = $Matches[1]
    $env:OX_MONGO_PROOF_CA = $ca
    $env:OX_MONGO_PROOF_CA_DER = $der
    $env:OX_MONGO_PROOF_ROOT = $rootSecret
    $env:OX_MONGO_PROOF_PASSWORD = $readSecret
    docker image inspect $image --format '{{index .RepoDigests 0}}'
    $stdout = Join-Path $fixture 'probe.stdout'
    $stderr = Join-Path $fixture 'probe.stderr'
    $probe = Start-Process -FilePath $binary -ArgumentList '--ignored', '--exact', 'mongo::mongodb_engine_sessions', '--nocapture' -WindowStyle Hidden -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    if (!$probe.WaitForExit(90000)) {
        Stop-Process -Id $probe.Id
        throw 'The MongoDB probe exceeded its 90-second fixture watchdog.'
    }
    Get-Content -LiteralPath $stdout, $stderr
    if ($probe.ExitCode -ne 0) { throw "MongoDB probe exited with code $($probe.ExitCode)." }
    if ($Desktop) {
        Invoke-OpenSsl x509 -in $ca -outform DER -out $der
        $env:OX_MONGO_PROOF_PORT, $der, $readSecret | & $binary --ignored --exact desktop::mongodb_desktop --nocapture
        if ($LASTEXITCODE -ne 0) { throw 'MongoDB WebView2 integration failed.' }
    }
} finally {
    Remove-Item Env:OX_MONGO_PROOF_PORT,Env:OX_MONGO_PROOF_CA,Env:OX_MONGO_PROOF_CA_DER,Env:OX_MONGO_PROOF_ROOT,Env:OX_MONGO_PROOF_PASSWORD -ErrorAction SilentlyContinue
    if ($container -match '^[a-f0-9]{64}$') {
        $owner = docker inspect --format '{{index .Config.Labels "oxidex.mongo-proof"}}' $container
        if ($LASTEXITCODE -ne 0 -or $owner -ne $label) { throw 'Fixture container ownership could not be confirmed.' }
        docker rm --force --volumes $container | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'MongoDB fixture cleanup failed.' }
        Write-Output 'Disposable MongoDB container removed'
    }
    if (Test-Path -LiteralPath $fixture) {
        $resolved = (Resolve-Path -LiteralPath $fixture).ProviderPath
        if ($resolved -ne (Join-Path $tempRoot "oxidex-mongo-$label")) { throw 'Fixture directory ownership could not be confirmed.' }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
