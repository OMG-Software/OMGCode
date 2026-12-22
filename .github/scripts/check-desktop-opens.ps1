# Start the release desktop on Windows and require a WebView2 page process.
#
# The library search limit applies to the whole process, WebView2's libraries
# included (ADR-0180). A renderer process shows that a window loaded a page. It
# does not show that the page is right.
$ErrorActionPreference = 'Stop'
$data = Join-Path $env:RUNNER_TEMP 'desktop-smoke'
$desktop = Start-Process -FilePath .\target\release\omgcode-desktop.exe `
  -ArgumentList '--data-dir', $data -PassThru
try {
  $deadline = (Get-Date).AddSeconds(60)
  do {
    Start-Sleep -Seconds 1
    if ($desktop.HasExited) { throw "omgcode-desktop exited with $($desktop.ExitCode)" }
    $views = @(Get-CimInstance Win32_Process -Filter "Name = 'msedgewebview2.exe'")
    $browser = $views | Where-Object ParentProcessId -EQ $desktop.Id
    $page = $views | Where-Object {
      $_.ParentProcessId -in $browser.ProcessId -and $_.CommandLine -match '--type=renderer'
    }
  } until ($page -or (Get-Date) -gt $deadline)
  if (-not $page) { throw 'no WebView2 page process started within 60 seconds' }
  'The desktop started a WebView2 page.'
} finally {
  if (-not $desktop.HasExited) { taskkill /PID $desktop.Id /T /F | Out-Null }
}
