# Folder names and listed times of an unmodified release build in a zone that has daylight saving
# time in December, with the Windows setting off and on.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$AE = [System.Windows.Automation.AutomationElement]
$script:failed = 0
$culture = [cultureinfo]::InvariantCulture
$format = 'dd/MMM/yyyy hh:mm:ss tt'

function Check($ok, $text) { if ($ok) { "PASS $text" } else { $script:failed++; "FAIL $text" } }
function WaitFor([scriptblock]$test, $seconds = 30) {
  $end = (Get-Date).AddSeconds($seconds)
  do {
    try { $r = & $test } catch { $r = $null }
    if ($r) { return $r }
    Start-Sleep -Milliseconds 200
  } while ((Get-Date) -lt $end)
  throw "Timed out: $test"
}
function Prop($name, $value) { New-Object System.Windows.Automation.PropertyCondition ($AE::$name), $value }
# The listed times of the backup rows, top first.
function Times {
  $table = $script:win.FindFirst('Descendants', (Prop AutomationIdProperty 'backups-table'))
  @($table.FindAll('Descendants', [System.Windows.Automation.Condition]::TrueCondition) |
      ForEach-Object { $_.Current.Name } | Where-Object { $_ -match '^\d\d/\w{3}/\d{4} \d\d:\d\d:\d\d [AP]M$' })
}
# A new process, because .NET caches the zone.
function FileTime($file) {
  $text = pwsh -NoProfile -c "`$f = Get-Item -LiteralPath '$file'; `$f.LastWriteTimeUtc.ToString('o'); `$f.LastWriteTime.ToString('s')"
  [pscustomobject]@{
    Utc   = [datetime]::Parse($text[0], $culture, 'RoundtripKind')
    Local = [datetime]::Parse($text[1], $culture)
  }
}
function NameTime($folder) {
  [datetime]::ParseExact(($folder -replace '^Game \d+ - ' -replace ' \(\d+\)$'), 'dd-MMM-yyyy hh-mm-ss tt', $culture)
}
# Starts the app, waits until it lists `$count` backups, and returns the listed times.
function Run($count) {
  $app = Start-Process -FilePath $exe -PassThru
  try {
    $script:win = WaitFor { $AE::RootElement.FindFirst('Children', (Prop ProcessIdProperty $app.Id)) }
    $null = WaitFor { (Times).Count -eq $count } 60
    Times
  }
  finally {
    if (-not $app.HasExited) { $app.Kill(); $app.WaitForExit() }
    Start-Sleep 2
  }
}

# A temporary user profile.
$userDir = Join-Path $env:RUNNER_TEMP 'profile'
$env:USERPROFILE = $userDir
$env:APPDATA = "$userDir\AppData\Roaming"
$env:LOCALAPPDATA = "$userDir\AppData\Local"
New-Item -ItemType Directory -Force $env:APPDATA, $env:LOCALAPPDATA | Out-Null

$work = (New-Item -ItemType Directory -Force (Join-Path $env:RUNNER_TEMP 'zone')).FullName
$exe = "$work\ITD ODD Save Manager.exe"
Copy-Item 'src-tauri/target/release/ITD ODD Save Manager.exe' $exe

function NewSave($name) {
  $save = (New-Item -ItemType Directory -Force "$work\$name").FullName
  @{ save_path = $save; auto_launch_game = $false; auto_close = $false; max_backups_per_game = 100 } |
    ConvertTo-Json | Set-Content -LiteralPath "$work\ITD ODD Save Manager.config.json"
  $save
}
function Folders($save) { @(Get-ChildItem "$save\.backups" -Directory -Filter 'Game *') }

# One new backup of a fresh save: the folder name and the listed time against the Windows clock.
function Compare-NewBackup($label, $zone, $save, $offsetHours) {
  tzutil /s $zone
  "== $label) tzutil /g: $(tzutil /g)"
  Set-Content "$save\gamesave_0.sav" $label
  $time = FileTime "$save\gamesave_0.sav"
  $listed = @(Run 1)
  $folder = (Folders $save)[0].Name
  $want = $time.Local.ToString($format, $culture)
  "UTC file time:      $($time.Utc.ToString('o'))"
  "Windows local time: $want"
  "folder name:        $folder"
  "listed time:        $($listed[0])"
  Check ((NameTime $folder).ToString($format, $culture) -eq $want) 'the folder name matches the Windows clock'
  Check ($listed[0] -eq $want) 'the listed time matches the Windows clock'
  $utcSeconds = $time.Utc.AddTicks(-($time.Utc.Ticks % 10000000))
  Check (((NameTime $folder) - $utcSeconds).TotalHours -eq $offsetHours) "the folder name has the offset +$offsetHours"
}

$off = NewSave 'save-off'
Compare-NewBackup 'a' 'AUS Eastern Standard Time_dstoff' $off 10

$mixed = NewSave 'save-mixed'
Compare-NewBackup 'b' 'AUS Eastern Standard Time' $mixed 11

tzutil /s 'AUS Eastern Standard Time_dstoff'
"== c) tzutil /g: $(tzutil /g)"
Set-Content "$mixed\gamesave_0.sav" 'c, the newer save'
$listed = @(Run 2)
# The +11 folder is the one of b), so its local name time is the later one although it is older.
$folders = Folders $mixed
$times = $folders | ForEach-Object {
  $time = FileTime "$($_.FullName)\gamesave_0.sav"
  [pscustomobject]@{ Folder = $_.Name; Utc = $time.Utc; Want = $time.Local.ToString($format, $culture) }
} | Sort-Object Utc -Descending
foreach ($t in $times) {
  $fraction = $t.Utc.Ticks % 100000
  "folder: $($t.Folder) | UTC file time: $($t.Utc.ToString('o')) | Windows local time: $($t.Want) | ticks past 10 ms: $fraction"
  Check ($fraction -ne 0) 'the file time is finer than 10 ms'
}
"listed, top first: $($listed -join ' ; ')"
Check ((NameTime $times[0].Folder) -lt (NameTime $times[1].Folder)) 'the order by name is the wrong order'
Check (($listed -join '|') -eq (($times.Want) -join '|')) 'the app lists them newest first, at the Windows clock'

# d) Two backups that the system-zone rule names around the end of daylight saving time, with file
# times in whole seconds, then listed with the setting off.
$old = NewSave 'save-old'
tzutil /s 'AUS Eastern Standard Time'
"== d) names made with tzutil /g: $(tzutil /g)"
$count = 0
foreach ($utc in '2026-04-04T15:50:00Z', '2026-04-04T16:10:00Z') {
  $count++
  Set-Content "$old\gamesave_0.sav" "d$count"
  (Get-Item "$old\gamesave_0.sav").LastWriteTimeUtc = [datetime]::Parse($utc, $culture, 'RoundtripKind')
  "listed with the setting on: $(@(Run $count) -join ' ; ')"
}
tzutil /s 'AUS Eastern Standard Time_dstoff'
"listed with tzutil /g: $(tzutil /g)"
$listed = @(Run 2)
$times = Folders $old | ForEach-Object {
  $time = FileTime "$($_.FullName)\gamesave_0.sav"
  [pscustomobject]@{ Folder = $_.Name; Utc = $time.Utc; Want = $time.Local.ToString($format, $culture) }
} | Sort-Object Utc -Descending
foreach ($t in $times) {
  "folder: $($t.Folder) | UTC file time: $($t.Utc.ToString('o')) | Windows local time: $($t.Want)"
  Check ($t.Utc.Ticks % 10000000 -eq 0) 'the file time is in whole seconds'
}
"listed, top first: $($listed -join ' ; ')"
Check (($times.Folder -join '|') -eq 'Game 1 - 05-Apr-2026 02-10-00 AM|Game 1 - 05-Apr-2026 02-50-00 AM') 'the names are those of the system-zone rule'
Check (($listed -join '|') -eq (($times.Want) -join '|')) 'the app lists them newest first, at the Windows clock'

"failed checks: $script:failed"
exit [int]($script:failed -gt 0)
