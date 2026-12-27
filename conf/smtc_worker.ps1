# Persistent lightweight Windows SMTC (GlobalSystemMediaTransportControls) worker.
# Protocol: reads one command per line from stdin ("POLL" or "EXIT").
# Outputs one UTF-8 line per POLL: STATUS<TAB>ARTIST<TAB>TITLE
# Kept strictly ASCII for safe PowerShell 5.1 parsing.

$ErrorActionPreference = 'Stop'

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[Console]::InputEncoding = $utf8NoBom
[Console]::OutputEncoding = $utf8NoBom

function Clean-Field([string]$value) {
    if ([string]::IsNullOrEmpty($value)) { return '' }
    return ($value -replace '[\t\r\n]+', ' ').Trim()
}

try {
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $null = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime]
    $null = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties, Windows.Media.Control, ContentType = WindowsRuntime]

    $asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
        $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
    })[0]

    function Await-WinRT($winRtTask, $resultType) {
        $asTask = $asTaskGeneric.MakeGenericMethod($resultType)
        $netTask = $asTask.Invoke($null, @($winRtTask))
        if (-not $netTask.Wait(2000)) {
            return $null
        }
        return $netTask.Result
    }

    $manager = Await-WinRT ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])
} catch {
    # If WinRT SMTC is unavailable, keep loop responsive and report Stopped
    $manager = $null
}

while ($true) {
    $cmd = [Console]::In.ReadLine()
    if ($null -eq $cmd) { break }
    $trimmed = $cmd.Trim().ToUpperInvariant()
    if ($trimmed -eq 'EXIT') { break }
    if ($trimmed -ne 'POLL') { continue }

    if ($null -eq $manager) {
        [Console]::Out.WriteLine("Stopped`t`t")
        [Console]::Out.Flush()
        continue
    }

    try {
        $session = $manager.GetCurrentSession()
        if ($null -eq $session) {
            [Console]::Out.WriteLine("Stopped`t`t")
            [Console]::Out.Flush()
            continue
        }

        $playbackInfo = $session.GetPlaybackInfo()
        $status = 'Stopped'
        if ($null -ne $playbackInfo -and $null -ne $playbackInfo.PlaybackStatus) {
            $status = $playbackInfo.PlaybackStatus.ToString()
        }

        $artist = ''
        $title = ''
        $props = Await-WinRT ($session.TryGetMediaPropertiesAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])
        if ($null -ne $props) {
            $artist = Clean-Field $props.Artist
            $title = Clean-Field $props.Title
        }

        [Console]::Out.WriteLine("$status`t$artist`t$title")
        [Console]::Out.Flush()
    } catch {
        [Console]::Out.WriteLine("Stopped`t`t")
        [Console]::Out.Flush()
    }
}
