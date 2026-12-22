# Starts the desktop app with an empty data directory, waits for its window
# and takes a picture of the screen. Fails when the app exits, shows no
# window within a minute, or shows one in which the words of the first page
# cannot be read. window.sh does the same on Linux and macOS.
#
#   pwsh tests\smoke\window.ps1 path\to\ferrite-ui.exe picture.png
param(
    [Parameter(Mandatory)][string]$App,
    [Parameter(Mandatory)][string]$Picture
)
$ErrorActionPreference = "Stop"

$work = Join-Path ([IO.Path]::GetTempPath()) "ferrite-smoke-$PID"
New-Item -ItemType Directory -Path $work | Out-Null
$log = Join-Path $work "app.log"
$env:FERRITE_ROOT = Join-Path $work "root"

function Save-Screen {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $area = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bitmap = [Drawing.Bitmap]::new($area.Width, $area.Height)
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size)
    # .NET resolves relative paths against the process, not the shell.
    $target = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Picture)
    $bitmap.Save($target, [Drawing.Imaging.ImageFormat]::Png)
}

$process = Start-Process -FilePath $App -PassThru -RedirectStandardError $log
$null = $process.Handle # keeps the exit code readable
try {
    $shown = $false
    foreach ($second in 1..60) {
        $process.Refresh()
        if ($process.HasExited) { break }
        if ($process.MainWindowHandle -ne 0) { $shown = $true; break }
        Start-Sleep -Seconds 1
    }
    if ($shown) {
        # Leave it time to draw and to load what it loads after the window shows.
        Start-Sleep -Seconds 5
        $process.Refresh()
    }
    Get-Content $log
    if ($process.HasExited) { throw "$App exited with code $($process.ExitCode)" }
    Save-Screen
    if (-not $shown) { throw "no window after a minute" }
    # Windows' own text recognition can only be reached from Windows PowerShell.
    $words = powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "read-picture.ps1") (Resolve-Path $Picture).Path
    if ($LASTEXITCODE -ne 0) { throw "the picture could not be read" }
    $words | Write-Host
    if (-not ($words -match "New profile")) { throw "the window shows no readable text; see $Picture" }
    Write-Host "The window showed and is in $Picture."
} finally {
    if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
