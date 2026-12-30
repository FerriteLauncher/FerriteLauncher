# Builds Ferrite for Windows: a portable zip (the two programs and
# WinDivert, nothing to install) and, when Inno Setup's iscc is on PATH, an installer.
#
#   powershell -ExecutionPolicy Bypass -File packaging\windows\package.ps1
#   ... package.ps1 -NoBuild     # package existing release builds
#
# The results go to dist\windows. Without a code-signing certificate,
# SmartScreen warns on first start; sign both .exe files and the installer
# with signtool before handing them out.
param([switch]$NoBuild)
$ErrorActionPreference = "Stop"

$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$out = Join-Path $repo "dist\windows"
$version = (Select-String -Path (Join-Path $repo "ui\Cargo.toml") -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value

if (-not $NoBuild) {
    cargo build --release --manifest-path (Join-Path $repo "ui\Cargo.toml")
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo build --release --manifest-path (Join-Path $repo "Cargo.toml") -p ferrite-cli
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

function Find-Binary($name) {
    $dirs = @($env:CARGO_TARGET_DIR, (Join-Path $repo "ui\target"), (Join-Path $repo "target"))
    foreach ($dir in $dirs) {
        if ($dir) {
            $path = Join-Path $dir "release\$name"
            if (Test-Path $path) { return $path }
        }
    }
    throw "no release build of $name found; build it first or drop -NoBuild"
}
$ui = Find-Binary "ferrite-ui.exe"
$cli = Find-Binary "ferrite.exe"

New-Item -ItemType Directory -Force -Path $out | Out-Null
$stage = Join-Path $out "Ferrite"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Path $stage | Out-Null
Copy-Item $ui, $cli $stage

# WinDivert, with which the sandbox's network helper tells what a game
# connects to. Its license (LGPLv3 or GPLv2) goes with it.
$divertZip = Join-Path $out "WinDivert-2.2.2-A.zip"
if (-not (Test-Path $divertZip)) {
    Invoke-WebRequest "https://github.com/basil00/WinDivert/releases/download/v2.2.2/WinDivert-2.2.2-A.zip" -OutFile $divertZip
}
if ((Get-FileHash $divertZip -Algorithm SHA256).Hash -ne "63CB41763BB4B20F600B6DE04E991A9C2BE73279E317D4D82F237B150C5F3F15") {
    Remove-Item $divertZip
    throw "WinDivert-2.2.2-A.zip is not the one expected"
}
$divert = Join-Path $out "WinDivert"
Remove-Item -Recurse -Force $divert -ErrorAction SilentlyContinue
Expand-Archive $divertZip $divert
$divert = Join-Path $divert "WinDivert-2.2.2-A"
Copy-Item (Join-Path $divert "x64\WinDivert.dll"), (Join-Path $divert "x64\WinDivert64.sys") $stage
Copy-Item (Join-Path $divert "LICENSE") (Join-Path $stage "WinDivert-LICENSE.txt")
$zip = Join-Path $out "Ferrite-$version-windows-portable.zip"
Remove-Item $zip -ErrorAction SilentlyContinue
Compress-Archive -Path $stage -DestinationPath $zip
Write-Host "Built $zip"

$iscc = Get-Command iscc -ErrorAction SilentlyContinue
if ($iscc) {
    & $iscc.Source "/DAppVersion=$version" "/DBinDir=$stage" "/DOutDir=$out" (Join-Path $PSScriptRoot "ferrite.iss")
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} else {
    Write-Host "iscc (Inno Setup) not found; skipped the installer."
}
