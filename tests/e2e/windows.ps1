# End-to-end test of the sandbox on Windows, with the command as it is
# packaged, a real Java and the fake game: the account's token stays with
# Ferrite, and rules about a name and about a path of https are followed.
#
#   pwsh tests\e2e\windows.ps1 path\to\ferrite.exe path\to\java-home...
#
# It installs the sandbox's network helper and removes it, so it needs an
# administrator, and it puts a password into the Credential Manager and takes
# it out again: it is for the CI. The first Java is a JDK, which builds the
# fake game. It asks one.one.one.one and example.com, since what goes to this
# computer itself does not come by the helper.
param(
    [Parameter(Mandatory)][string]$App,
    [Parameter(Mandatory, ValueFromRemainingArguments)][string[]]$JavaHomes
)
$ErrorActionPreference = "Stop"
$here = $PSScriptRoot
$work = Join-Path ([IO.Path]::GetTempPath()) "ferrite-e2e-$PID"
$jdk = Join-Path $JavaHomes[0] "bin"
$port = 8811
$services = 8815
$uuid = "069a79f444e94726a5befca90e38aaf5"
$env:FERRITE_ROOT = Join-Path $work "root"
$env:FERRITE_MANIFEST_URL = "http://127.0.0.1:$port/manifest.json"
$env:FERRITE_ASSETS_URL = "http://127.0.0.1:$port/resources/"
$env:FERRITE_RUNTIME_INDEX_URL = "http://127.0.0.1:$port/runtime/all.json"
$env:FERRITE_SERVICES_URL = "http://127.0.0.1:$services"
$script:out = ""

function Invoke-Tool([string]$Program) {
    & $Program @args
    if ($LASTEXITCODE -ne 0) { throw "$Program ended with code $LASTEXITCODE" }
}
function Invoke-Ferrite {
    $script:out = (& $App @args 2>&1 | ForEach-Object { "$_" }) -join "`n"
    Write-Host $script:out
    if ($LASTEXITCODE -ne 0) { throw "ferrite $args ended with code $LASTEXITCODE" }
}
function Assert-Said([string]$Text) {
    if (-not $script:out.Contains($Text)) { throw "expected output to contain: $Text" }
}
function Assert-NotSaid([string]$Text) {
    if ($script:out.Contains($Text)) { throw "expected output not to contain: $Text" }
}
function Start-Server([int]$Port, [string]$Log) {
    $server = Start-Process python -ArgumentList $args -PassThru -WindowStyle Hidden `
        -RedirectStandardOutput "$Log.out" -RedirectStandardError $Log
    foreach ($try in 1..300) {
        try { [Net.Sockets.TcpClient]::new("127.0.0.1", $Port).Dispose(); return $server } catch { }
        if ($server.HasExited) { throw "the server on port $Port has ended: $(Get-Content $Log)" }
        Start-Sleep -Milliseconds 100
    }
    throw "nothing answers on port $Port"
}

$servers = @()
$installed = $false
try {
    Write-Host "== building the fake game"
    foreach ($d in "classes", "authlib", "natives", "jars", "www", "root") {
        New-Item -ItemType Directory -Path (Join-Path $work $d) | Out-Null
    }
    Set-Content "$work\natives\fake.txt" "natives"
    Invoke-Tool "$jdk\javac.exe" -d "$work\classes" "$here\fake-game\com\example\Lib.java" "$here\fake-game\net\minecraft\client\main\Main.java"
    Invoke-Tool "$jdk\javac.exe" -d "$work\authlib" "$here\fake-authlib\com\mojang\authlib\EnvironmentParser.java"
    Invoke-Tool "$jdk\jar.exe" cf "$work\jars\lib.jar" -C "$work\classes" com
    Invoke-Tool "$jdk\jar.exe" cf "$work\jars\client.jar" -C "$work\classes" net
    Copy-Item "$work\jars\lib.jar" "$work\jars\lib2.jar"
    Invoke-Tool "$jdk\jar.exe" cf "$work\jars\authlib.jar" -C "$work\authlib" com
    Invoke-Tool "$jdk\jar.exe" cf "$work\jars\natives.jar" -C "$work\natives" .
    Invoke-Tool python -I "$here\make_mirror.py" "$jdk\java.exe" "$work\www" "http://127.0.0.1:$port" "$work\jars"
    $servers += Start-Server $port "$work\http.log" -m http.server $port --bind 127.0.0.1 --directory "$work\www"
    $servers += Start-Server $services "$work\services.log" -I "$here\fake_services.py" $services

    # Alex, who owns the game, by hand, as in owner.sh.
    Set-Content "$work\root\accounts.json" @"
{"accounts":[{"kind":"microsoft","session":{"name":"Alex","uuid":"$uuid","expires_at":4000000000},
"client_id":"test","ownership_service":"https://api.minecraftservices.com"}],"selected":"$uuid"}
"@
    # cmdkey writes UTF-16 and Ferrite reads UTF-8, so these are the five
    # characters whose bytes are "test-token".
    $token = [Text.Encoding]::Unicode.GetString([Text.Encoding]::ASCII.GetBytes("test-token"))
    Invoke-Tool cmdkey "/generic:$uuid/access-token.ferrite" "/user:$uuid/access-token" "/pass:$token"

    Write-Host "== a sandboxed game reaches Ferrite, but has no token"
    Invoke-Ferrite profile create Kept e2e-authlib --sandbox-files on --no-real-token --java "$jdk\java.exe" "--jvm-arg=-Dferrite.e2e.services=$env:FERRITE_SERVICES_URL"
    Invoke-Ferrite profile launch Kept
    Assert-Said "FAKE-GAME started"
    Assert-Said "token.isReal=false"
    Assert-Said "token.join=204"
    Assert-Said "token.attributes=200"
    Assert-Said "token.skin=403"
    Assert-NotSaid "test-token"

    Write-Host "== only the token is kept from a game"
    Invoke-Ferrite profile launch Kept --sandbox-files off
    Assert-NotSaid "Sandbox: "
    Assert-Said "token.isReal=false"
    Assert-Said "token.join=204"
    Assert-Said "token.skin=403"
    Assert-NotSaid "test-token"

    Write-Host "== only what the sandbox refused is told as refused"
    Invoke-Ferrite profile create Files e2e-1.0 --sandbox-files on --java "$jdk\java.exe" "--jvm-arg=-Dferrite.e2e.open=repo\.git,free,fixed,linked,maps\a"
    $game = "$work\root\instances\files"
    foreach ($d in "$game\repo\.git", "$work\maps") { New-Item -ItemType Directory -Path $d | Out-Null }
    foreach ($f in "$work\maps\a", "$work\linked", "$game\fixed", "$game\free") { Set-Content $f "x" }
    Set-ItemProperty "$game\fixed" IsReadOnly $true
    New-Item -ItemType HardLink -Path "$game\linked" -Target "$work\linked" | Out-Null
    New-Item -ItemType Junction -Path "$game\maps" -Target "$work\maps" | Out-Null
    Invoke-Ferrite profile launch Files
    Assert-Said "open.room of repo\.git=true"
    Assert-Said "open.free=ok"
    Assert-Said "java.nio.file.AccessDeniedException: $game\fixed"
    Invoke-Ferrite profile sandbox-log Files
    Assert-Said "$game\linked"
    Assert-Said "\maps\a"
    foreach ($own in "repo", "free", "fixed", "maps") { Assert-NotSaid "$game\$own" }

    $site = "https://one.one.one.one"
    $path = "$site/cdn-cgi/trace"
    $other = "$site/other"
    Invoke-Ferrite profile create Rules e2e-1.0 --sandbox-files on --no-real-token --java "$jdk\java.exe"
    Invoke-Ferrite profile edit Rules --sandbox-others block --sandbox-allow $path

    Write-Host "== without the helper such a profile does not start"
    & $App profile launch Rules *> "$work\none.log"
    if ($LASTEXITCODE -eq 0) { throw "a game with rules started without the helper" }
    Get-Content "$work\none.log"

    Write-Host "== with an allowed network it does, and nothing is in between"
    Invoke-Ferrite profile launch Rules --sandbox-network allowed --sandbox-files off
    Assert-Said "FAKE-GAME started"
    Assert-NotSaid "Sandbox: "

    Write-Host "== the helper is installed"
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    Invoke-Tool $App --ferrite-network-install $me
    $installed = $true
    Start-Sleep -Seconds 2

    foreach ($javaHome in $JavaHomes) {
        Write-Host "== a path of an encrypted site, with $javaHome"
        Invoke-Ferrite profile edit Rules --java "$javaHome\bin\java.exe" --jvm-arg "-Dferrite.e2e.fetch=$path,$other,https://example.com/"
        Invoke-Ferrite profile launch Rules
        Assert-Said ".ferrite\sandbox\trusted"
        Assert-Said "fetch.$path=200"
        Assert-Said "fetch.$other=403"
        Assert-Said "fetch.https://example.com/=failed"
        Assert-Said "Sandbox: refused a connection to $other"
    }
    Invoke-Ferrite profile sandbox-log Rules
    Assert-Said $path
    Assert-Said "example.com"

    Write-Host "== the same with open files"
    Invoke-Ferrite profile launch Rules --sandbox-files off
    Assert-Said "Sandbox: the network follows the rules"
    Assert-Said "fetch.$path=200"
    Assert-Said "fetch.$other=403"
    Assert-Said "fetch.https://example.com/=failed"
    Invoke-Ferrite profile launch Kept --sandbox-files off --sandbox-network rules
    Assert-Said "token.isReal=false"
    Assert-Said "token.join=204"

    Write-Host "== a blocked network, with and without the files"
    foreach ($files in "on", "off") {
        Invoke-Ferrite profile launch Rules --sandbox-files $files --sandbox-network blocked
        Assert-Said "fetch.$path=failed"
        Assert-Said "fetch.https://example.com/=failed"
    }

    Write-Host "== an allowed network, with and without the files"
    foreach ($files in "on", "off") {
        Invoke-Ferrite profile launch Rules --sandbox-files $files --sandbox-network allowed
        # Whatever the site itself answers.
        Assert-Said "fetch.$other="
        Assert-NotSaid "fetch.$other=403"
        Assert-NotSaid "fetch.$other=failed"
        Assert-Said "fetch.https://example.com/=200"
    }

    Write-Host "== https is no longer opened, also for a game that runs"
    Invoke-Ferrite profile edit Rules --jvm-arg "-Dferrite.e2e.fetch=$path,$path`?until=failed"
    $live = Start-Process $App -ArgumentList "profile", "launch", "Rules" -PassThru -WindowStyle Hidden `
        -RedirectStandardOutput "$work\live.log" -RedirectStandardError "$work\live.err"
    foreach ($try in 1..300) {
        if ((Get-Content "$work\live.log" -Raw) -match "fetch\.https") { break }
        Start-Sleep -Milliseconds 100
    }
    Invoke-Ferrite profile edit Rules --sandbox-https-paths off
    if (-not $live.WaitForExit(120000)) { $live.Kill(); throw "the game did not end" }
    $script:out = Get-Content "$work\live.log" -Raw
    Write-Host $script:out
    Assert-Said "fetch.$path=200"
    Assert-Said "fetch.$path=failed"

    Write-Host "== without a certificate"
    Invoke-Ferrite profile edit Rules --jvm-arg "-Dferrite.e2e.fetch=$path,$other"
    Invoke-Ferrite profile launch Rules
    Assert-Said "fetch trusts Java's usual list"
    Assert-Said "fetch.$path=failed"
    Assert-Said "fetch.$other=failed"

    Write-Host "== all names below one, whose encrypted connections stay closed"
    Invoke-Ferrite profile edit Rules --clear-sandbox-rules
    Invoke-Ferrite profile edit Rules --sandbox-others block --sandbox-allow "*.one.one.one" --jvm-arg "-Dferrite.e2e.fetch=$path,https://example.com/"
    Invoke-Ferrite profile launch Rules
    Assert-Said "fetch trusts Java's usual list"
    Assert-Said "fetch.$path=200"
    Assert-Said "fetch.https://example.com/=failed"
    Write-Host "== OK"
} catch {
    foreach ($log in Get-ChildItem $work -File -Filter "*.log") {
        Write-Host "== the end of $($log.Name):"
        Get-Content $log.FullName -Tail 40
    }
    throw
} finally {
    if ($installed) { & $App --ferrite-network-uninstall }
    & cmdkey "/delete:$uuid/access-token.ferrite" | Out-Null
    foreach ($server in $servers) { $server.Kill() }
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
