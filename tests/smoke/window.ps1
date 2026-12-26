# Starts the desktop app with an empty data directory, waits for its window
# and takes a picture of the screen. Fails when the app exits, shows no
# window within a minute, or shows one in which the words of the first page
# cannot be read. Then it starts the app once more, which has to end and
# leave the first one, closes the window to the system tray, and has a third
# start open it again. window.sh does the same on Linux and macOS, as far as
# it can.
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

# Closing the window leaves the app in the system tray, without the dialog
# that explains it the first time.
New-Item -ItemType Directory -Path $env:FERRITE_ROOT | Out-Null
Set-Content (Join-Path $env:FERRITE_ROOT "settings.json") '{"on_close": "stay", "tray_explained": true}'

# Starts the app while it runs already.
function Start-Again {
    $second = Start-Process -FilePath $App -PassThru
    $null = $second.Handle
    if (-not $second.WaitForExit(30000)) { $second.Kill(); throw "a second start did not end" }
    if ($second.ExitCode -ne 0) { throw "a second start ended with code $($second.ExitCode)" }
    $process.Refresh()
    if ($process.HasExited) { throw "a second start ended the first one" }
}

function Wait-Window([bool]$Open) {
    foreach ($try in 1..60) {
        $process.Refresh()
        if ($process.HasExited) { throw "$App exited with code $($process.ExitCode)" }
        if (($process.MainWindowHandle -ne 0) -eq $Open) { return }
        Start-Sleep -Milliseconds 250
    }
    if ($Open) { throw "the window did not open again" } else { throw "the window did not close" }
}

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

    Start-Again
    Write-Host "A second start ended and left the first one."
    $process.Refresh()
    if (-not $process.CloseMainWindow()) { throw "the window could not be closed" }
    Wait-Window $false
    # It must still be there after a while.
    Start-Sleep -Seconds 3
    Wait-Window $false
    Write-Host "The window closed and the app stayed."
    Start-Again
    Wait-Window $true
    Write-Host "Another start opened the window again."
} finally {
    if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
