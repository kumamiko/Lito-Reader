# Windows PowerShell 5.1 or PowerShell 7. Launches isolated copies only.
[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string] $Exe,
    [string] $Document,
    [ValidateRange(1,100)][int] $Runs = 5,
    [ValidateRange(1,3600)][int] $IdleSeconds = 60,
    [ValidateRange(1,300)][int] $SettleSeconds = 5
)
$ErrorActionPreference = 'Stop'
$binary = Get-Item -LiteralPath $Exe
if ($binary.Extension -ne '.exe') { throw 'Expected a Windows executable.' }
$inputArg = ''
if ($Document) {
    $book = Get-Item -LiteralPath $Document
    if ($book.Extension -notin '.pdf','.epub') { throw 'Expected PDF or EPUB.' }
    $inputArg = '"' + $book.FullName + '"'
}
for ($run=1; $run -le $Runs; $run++) {
    $scratch = Join-Path ([IO.Path]::GetTempPath()) ('lito-check-' + [Guid]::NewGuid().ToString('N'))
    $null = New-Item -Path $scratch -ItemType Directory
    $proc = $null
    try {
        $copy = Join-Path $scratch $binary.Name
        Copy-Item -LiteralPath $binary.FullName -Destination $copy
        $info = New-Object System.Diagnostics.ProcessStartInfo
        $info.FileName = $copy
        $info.Arguments = $inputArg
        $info.WorkingDirectory = $scratch
        $info.UseShellExecute = $false
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $proc = [Diagnostics.Process]::Start($info)
        if (-not $proc.WaitForInputIdle(30000)) { throw 'Input idle timeout.' }
        $proc.Refresh()
        while ($proc.MainWindowHandle -eq [IntPtr]::Zero) {
            if ($proc.HasExited -or $clock.Elapsed.TotalSeconds -gt 30) { throw 'No reader window.' }
            Start-Sleep -Milliseconds 10
            $proc.Refresh()
        }
        $startup = $clock.Elapsed.TotalMilliseconds
        Start-Sleep -Seconds $SettleSeconds
        $proc.Refresh()
        if ($proc.HasExited) { throw 'The reader exited before measurement.' }
        $cpu = $proc.TotalProcessorTime
        $clock.Restart()
        Start-Sleep -Seconds $IdleSeconds
        $proc.Refresh()
        if ($proc.HasExited) { throw 'The reader exited during measurement.' }
        $delta = ($proc.TotalProcessorTime - $cpu).TotalMilliseconds
        $elapsed = $clock.Elapsed.TotalMilliseconds
        [pscustomobject]@{
            Reader = $binary.Name
            Run = $run
            StartupToInputIdleMs = [Math]::Round($startup, 2)
            IdleCpuMs = [Math]::Round($delta, 2)
            IdlePercentOfOneCore = [Math]::Round(100 * $delta / $elapsed, 4)
            WorkingSetMiB = [Math]::Round($proc.WorkingSet64 / 1MB, 2)
            PrivateMiB = [Math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
            PeakWorkingSetMiB = [Math]::Round($proc.PeakWorkingSet64 / 1MB, 2)
            HandleCount = $proc.HandleCount
        }
    } finally {
        if ($null -ne $proc) {
            if (-not $proc.HasExited) {
                $null = $proc.CloseMainWindow()
                $null = $proc.WaitForExit(10000)
            }
            $closed = $proc.HasExited
            $proc.Dispose()
        } else {
            $closed = $true
        }
        if ($closed) {
            Remove-Item -LiteralPath $scratch -Recurse -Force
        } else {
            throw "Close the isolated reader window before removing $scratch"
        }
    }
}
