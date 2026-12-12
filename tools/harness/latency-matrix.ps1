# Click-to-frame sessions for each paintSimple presenter configuration,
# plus the psh.Target GDI reference, on DISPLAY2 (100%) and DISPLAY1
# (200% portrait). Each session runs 900 clicks, one composition-clock
# cycle on this PC (see README.md, Limits).
#
#   & .\latency-matrix.ps1 -Out C:\path\latency.txt [-Monitor DISPLAY1] [-Config gdi,flip]
#
# Opens topmost windows without activating them, one at a time, for about
# 75 s each. The displays must stay on: Desktop Duplication gets no frames
# from a sleeping display, and every run then misses.
param(
  [Parameter(Mandatory)][string]$Out,
  [string[]]$Monitor = @('DISPLAY2', 'DISPLAY1'),
  [string[]]$Config = @('gdi', 'flip-int1', 'flip-int0', 'flip-tear', 'target'),
  [int]$Runs = 900
)
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
$psh = Join-Path $PSScriptRoot 'target\release\psh.exe'
$app = Join-Path $root 'target\release\paintSimple.exe'
$dir = Split-Path $Out
# Settings of the sessions' own, so the owner's theme or window place
# changes nothing; --unattended lets the close after each session discard
# its strokes instead of waiting on "Save changes?".
$data = (New-Item -ItemType Directory -Force (Join-Path $dir 'paintSimple-data')).FullName
$monitors = @{
  DISPLAY2 = '100,100,1000,700'
  DISPLAY1 = '2100,200,1600,1200'
}
$configs = [ordered]@{
  'gdi'       = '--presenter gdi'
  'flip-int1' = '--presenter flip --interval 1'
  'flip-int0' = '--presenter flip --interval 0 --no-tearing'
  'flip-tear' = '--presenter flip --tearing'
  'target'    = $null
}
"started $(Get-Date -Format o)" | Out-File -LiteralPath $Out -Encoding utf8
foreach ($m in $Monitor) {
  foreach ($name in $Config) {
    $pos = $monitors[$m]
    $log = Join-Path $dir "lat-$m-$name.timing"
    Remove-Item -LiteralPath $log -ErrorAction SilentlyContinue
    if ($configs[$name]) {
      $p = Start-Process -FilePath $app -ArgumentList "--noactivate --topmost --pos $pos $($configs[$name]) --unattended --data-dir `"$data`" --timing-log `"$log`"" -PassThru
      $class = 'paintSimple.View'
    } else {
      $p = Start-Process -FilePath $psh -ArgumentList "target --pos $pos --seconds 600 --no-transitions" -PassThru -WindowStyle Hidden
      $class = 'psh.Target'
    }
    # Long enough for the swap chain to take over from GDI.
    Start-Sleep -Milliseconds 1500
    "===== $m $name" | Out-File -LiteralPath $Out -Append -Encoding utf8
    & $psh latency --class $class --runs $Runs 2>&1 | Select-Object -Last 16 | Out-File -LiteralPath $Out -Append -Encoding utf8
    if ($configs[$name]) { [void]$p.CloseMainWindow() } else { & $psh target --close | Out-Null }
    if (-not $p.WaitForExit(5000)) { Stop-Process -Id $p.Id; "killed $($p.Id)" | Out-File -LiteralPath $Out -Append -Encoding utf8 }
    # The timing log lists the present-mode changes (composed, overlay,
    # independent flip) during the session.
    if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log | Out-File -LiteralPath $Out -Append -Encoding utf8 }
  }
}
"finished $(Get-Date -Format o)" | Out-File -LiteralPath $Out -Append -Encoding utf8
