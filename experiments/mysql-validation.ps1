$ErrorActionPreference = 'Stop'
# Run from the repository root with Docker Desktop using Linux containers.
$binary = cargo test --locked -p oxidex-desktop --features custom-protocol --test engine --no-run --message-format=json |
    ForEach-Object {
        $artifact = ConvertFrom-Json -InputObject $_
        if ($artifact.target.name -eq 'engine' -and $artifact.target.kind -contains 'test') {
            $artifact.executable
        }
    }
if ($LASTEXITCODE -ne 0 -or !$binary) { throw 'MySQL fixture test build failed.' }
$mysqlProofId = [Guid]::NewGuid().ToString('N')
$mysqlProofTempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$mysqlProofTemp = Join-Path $mysqlProofTempRoot "oxidex-mysql-$mysqlProofId"
$mysqlProofOpenSsl = 'C:\Program Files\Git\usr\bin\openssl.exe'
$mysqlProofContainers = [Collections.Generic.List[string]]::new()
$mysqlProofExit = 0
function Invoke-ProofOpenSsl {
    $ErrorActionPreference = 'Continue'
    & $mysqlProofOpenSsl @args 2>$null | Out-Null
    if ($LASTEXITCODE) { throw 'Could not create fixture certificates.' }
}
function Start-ProofFixture([bool]$Tls) {
    $options = @(
        'run', '--detach', '--label', "oxidex.mysql-proof=$mysqlProofId",
        '--publish', '127.0.0.1::3306',
        '--tmpfs', '/var/lib/mysql',
        '--mount', "type=bind,source=$mysqlProofTemp,target=/fixture,readonly",
        '--mount', "type=bind,source=$mysqlProofTemp/init.sql,target=/docker-entrypoint-initdb.d/probe.sql,readonly",
        '--env', 'MYSQL_ROOT_PASSWORD_FILE=/fixture/root-pass',
        '--env', 'MYSQL_PASSWORD_FILE=/fixture/probe-pass',
        '--env', 'MYSQL_DATABASE=probe', '--env', 'MYSQL_USER=probe',
        'mysql:8.4', '--local-infile=ON', '--max-allowed-packet=8M'
    )
    if ($Tls) {
        $options += @('--require-secure-transport=ON', '--ssl-ca=/fixture/ca.pem', '--ssl-cert=/fixture/server.pem', '--ssl-key=/fixture/server-key.pem')
    } else {
        $options += @('--require-secure-transport=OFF', '--tls-version=')
    }
    $container = docker @options
    if ($LASTEXITCODE -ne 0 -or $container -notmatch '^[a-f0-9]{64}$') { throw 'Could not start disposable MySQL.' }
    $mysqlProofContainers.Add($container)
    $progress = [Diagnostics.Stopwatch]::StartNew()
    do {
        $ErrorActionPreference = 'Continue'
        $ready = docker logs $container 2>&1 | Select-String -Pattern 'port: 3306.*MySQL Community Server'
        $ErrorActionPreference = 'Stop'
        if ($ready) { break }
        $state = docker inspect --format '{{.State.Status}}' $container
        if ($state -eq 'exited') {
            docker logs $container 2>&1 | Select-String 'ERROR|ready for connections' | Select-Object -Last 12 | Out-Host
            throw 'Disposable MySQL exited.'
        }
        Start-Sleep -Milliseconds 500
    } while ($progress.Elapsed.TotalSeconds -lt 60)
    if (!$ready) { throw 'Disposable MySQL readiness timed out.' }
    $endpoint = docker port $container 3306/tcp
    if ($LASTEXITCODE -ne 0 -or $endpoint -notmatch '^127\.0\.0\.1:(\d+)$') { throw 'Could not resolve loopback port.' }
    return $Matches[1]
}
try {
    [IO.Directory]::CreateDirectory($mysqlProofTemp) | Out-Null
    $password = [Guid]::NewGuid().ToString('N') + [Guid]::NewGuid().ToString('N')
    [IO.File]::WriteAllText((Join-Path $mysqlProofTemp 'root-pass'), [Guid]::NewGuid().ToString('N'))
    [IO.File]::WriteAllText((Join-Path $mysqlProofTemp 'probe-pass'), $password)
    $init = "ALTER USER 'probe'@'%' IDENTIFIED WITH caching_sha2_password BY '$password';" +
        [Environment]::NewLine + "CREATE USER 'probe_read'@'%' IDENTIFIED WITH caching_sha2_password BY '$password';" +
        [Environment]::NewLine + "GRANT SELECT ON probe.* TO 'probe_read'@'%';" +
        [Environment]::NewLine + "CREATE DATABASE erexternal;" +
        [Environment]::NewLine + "CREATE TABLE erexternal.er_parent (a INT, b INT, PRIMARY KEY (b,a)) ENGINE=InnoDB;" +
        [Environment]::NewLine + "CREATE TABLE probe.er_child (id INT PRIMARY KEY, parent_a INT, parent_b INT, CONSTRAINT fk_er_fixture FOREIGN KEY (parent_b,parent_a) REFERENCES erexternal.er_parent(b,a)) ENGINE=InnoDB;" +
        [Environment]::NewLine + "GRANT SELECT ON erexternal.* TO 'probe'@'%';"
    Set-Content -LiteralPath (Join-Path $mysqlProofTemp 'init.sql') -Value $init -Encoding ascii
    $ca = Join-Path $mysqlProofTemp 'ca.pem'
    $key = Join-Path $mysqlProofTemp 'ca-key.pem'
    $extension = Join-Path $mysqlProofTemp 'server.ext'
    Set-Content -LiteralPath $extension -Value "subjectAltName=IP:127.0.0.1","extendedKeyUsage=serverAuth" -Encoding ascii
    Invoke-ProofOpenSsl req -new -x509 -nodes -newkey rsa:2048 -days 1 -subj '/CN=Oxidex Fixture CA' -addext 'basicConstraints=critical,CA:TRUE' -keyout $key -out $ca
    Invoke-ProofOpenSsl req -new -nodes -newkey rsa:2048 -subj '/CN=oxidex-fixture.invalid' -keyout (Join-Path $mysqlProofTemp 'server-key.pem') -out (Join-Path $mysqlProofTemp 'server.csr')
    Invoke-ProofOpenSsl x509 -req -in (Join-Path $mysqlProofTemp 'server.csr') -CA $ca -CAkey $key -CAcreateserial -days 1 -extfile $extension -out (Join-Path $mysqlProofTemp 'server.pem')
    $port = Start-ProofFixture $true

    docker exec $mysqlProofContainers[0] mysqld --version
    if ($LASTEXITCODE) { throw 'Could not obtain MySQL version.' }
    docker image inspect mysql:8.4 --format '{{index .RepoDigests 0}}'
    if ($LASTEXITCODE) { throw 'Could not obtain image digest.' }
    $der = Join-Path $mysqlProofTemp 'ca.der'
    Invoke-ProofOpenSsl x509 -in $ca -outform DER -out $der
    $encoding = $OutputEncoding
    try {
        $OutputEncoding = [Text.UTF8Encoding]::new($false)
        @($port, $der, $password) | & $binary --ignored --exact mysql::mysql_84_engine_sessions --nocapture
        if ($LASTEXITCODE) { throw 'MySQL engine integration failed.' }
        @($port, $der, $password) | & $binary --ignored --exact desktop::mysql_84_desktop --nocapture
    } finally {
        $OutputEncoding = $encoding
    }
    $mysqlProofExit = $LASTEXITCODE
    if ($mysqlProofExit -eq 0) {
        $remaining = "SELECT COUNT(*) FROM information_schema.PROCESSLIST WHERE USER IN ('probe','probe_read');" |
            docker exec -i $mysqlProofContainers[0] sh -c 'MYSQL_PWD=$(cat /fixture/root-pass) mysql -uroot --batch --skip-column-names'
        if ($LASTEXITCODE -ne 0 -or $remaining -ne "0") { throw 'MySQL fixture still has client sessions.' }
        Write-Output 'MySQL fixture client backends remaining: 0'
    }
} finally {
    foreach ($container in $mysqlProofContainers) {
        $inspected = docker inspect $container | ConvertFrom-Json
        $label = $inspected.Config.Labels.'oxidex.mysql-proof'
        if ($LASTEXITCODE -ne 0 -or $label -ne $mysqlProofId) { throw 'Fixture ownership check failed.' }
        docker rm --force --volumes $container | Out-Null
        if ($LASTEXITCODE) { throw 'Disposable MySQL cleanup failed.' }
    }
    if ($mysqlProofContainers.Count -gt 0) { Write-Output "CLEANUP removed $($mysqlProofContainers.Count) disposable container(s)" }
    if (Test-Path -LiteralPath $mysqlProofTemp) {
        $resolved = (Resolve-Path -LiteralPath $mysqlProofTemp).ProviderPath
        if ($resolved -ne (Join-Path $mysqlProofTempRoot "oxidex-mysql-$mysqlProofId")) { throw 'Temporary path ownership check failed.' }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
exit $mysqlProofExit
