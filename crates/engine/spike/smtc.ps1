# Windows PowerShell 5.1: reads the media sessions as the system panel does and presses the five buttons.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime]
$null = [Windows.Storage.Streams.IRandomAccessStreamWithContentType, Windows.Storage.Streams, ContentType = WindowsRuntime]
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
        $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($op, [type]$type) { $t = $asTask.MakeGenericMethod($type).Invoke($null, @($op)); if (-not $t.Wait(5000)) { throw 'timeout' }; $t.Result }
$mgrType = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]
$mgr = Await ($mgrType::RequestAsync()) $mgrType
$all = @($mgr.GetSessions())
$mine = @($all | Where-Object { $_.SourceAppUserModelId -match 'mixtape-engine' })
"sessions: $($all.Count) total, $($mine.Count) of the engine: $(($mine | ForEach-Object SourceAppUserModelId) -join ',')"
if ($mine.Count -ne 1) { exit 1 }
$s = $mine[0]
$propsType = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties]
function Show($what) {
    Start-Sleep -Milliseconds 700
    $p = Await ($s.TryGetMediaPropertiesAsync()) $propsType
    "$what -> status=$($s.GetPlaybackInfo().PlaybackStatus) title='$($p.Title)' artist='$($p.Artist)' album='$($p.AlbumTitle)' position=$([int]$s.GetTimelineProperties().Position.TotalMilliseconds)/$([int]$s.GetTimelineProperties().EndTime.TotalMilliseconds) ms"
}
Show 'start'
$p = Await ($s.TryGetMediaPropertiesAsync()) $propsType
if ($p.Thumbnail) {
    $st = Await ($p.Thumbnail.OpenReadAsync()) ([Windows.Storage.Streams.IRandomAccessStreamWithContentType])
    $read = ([System.IO.WindowsRuntimeStreamExtensions].GetMethods() | Where-Object {
            $_.Name -eq 'AsStreamForRead' -and $_.GetParameters().Count -eq 1 })[0]
    $m = New-Object IO.MemoryStream
    $read.Invoke($null, @($st)).CopyTo($m)
    $b = $m.ToArray()
    Add-Type -AssemblyName System.Drawing
    $img = [Drawing.Image]::FromStream((New-Object IO.MemoryStream(, $b)))
    $px = (New-Object Drawing.Bitmap($img)).GetPixel(10, 10)
    "cover: $($b.Length) bytes, $($img.Width)x$($img.Height), pixel rgb $($px.R),$($px.G),$($px.B) (orange is 255,165,0)"
} else { 'cover: none' }
$c = $s.GetPlaybackInfo().Controls
"enabled: play=$($c.IsPlayEnabled) pause=$($c.IsPauseEnabled) next=$($c.IsNextEnabled) previous=$($c.IsPreviousEnabled) stop=$($c.IsStopEnabled)"
"pause sent=$(Await ($s.TryPauseAsync()) ([bool]))"; Show 'pause'
"play sent=$(Await ($s.TryPlayAsync()) ([bool]))"; Show 'play'
"next sent=$(Await ($s.TrySkipNextAsync()) ([bool]))"; Show 'next'
"previous sent=$(Await ($s.TrySkipPreviousAsync()) ([bool]))"; Show 'previous'
"stop sent=$(Await ($s.TryStopAsync()) ([bool]))"; Show 'stop'
