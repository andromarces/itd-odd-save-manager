# Prints the file times that a round trip through a FAT32 volume and through an Explorer ZIP gives.
$ErrorActionPreference = 'Stop'
$culture = [cultureinfo]::InvariantCulture
$work = (New-Item -ItemType Directory -Force (Join-Path $env:RUNNER_TEMP 'copies')).FullName
$source = (New-Item -ItemType Directory -Force "$work\source").FullName
$n = 0
foreach ($utc in '15:50:00.0000000', '15:50:00.5000000', '15:50:01.0000000', '15:50:01.5000000') {
  $n++
  Set-Content "$source\$n.sav" $n
  (Get-Item "$source\$n.sav").LastWriteTimeUtc = [datetime]::Parse("2026-04-04T${utc}Z", $culture, 'RoundtripKind')
}
function Times($dir) {
  (Get-ChildItem $dir -Filter *.sav | Sort-Object Name | ForEach-Object { $_.LastWriteTimeUtc.ToString('HH:mm:ss.fffffff') }) -join ', '
}
"original: $(Times $source)"

@"
create vdisk file="$work\fat.vhdx" maximum=200 type=expandable
select vdisk file="$work\fat.vhdx"
attach vdisk
create partition primary
format fs=fat32 quick
assign letter=Y
"@ | Set-Content "$work\dp.txt"
diskpart /s "$work\dp.txt" | Out-Null
Start-Sleep 3
Copy-Item "$source\*.sav" 'Y:\'
$back = (New-Item -ItemType Directory -Force "$work\from-fat").FullName
Copy-Item 'Y:\*.sav' $back
"through $((Get-Volume -DriveLetter Y).FileSystem): $(Times $back)"

# The same shell calls as "Send to compressed folder" and "Extract all" of Windows Explorer.
$zip = "$work\copies.zip"
[IO.File]::WriteAllBytes($zip, [byte[]](80, 75, 5, 6) + (New-Object byte[] 18))
$shell = New-Object -ComObject Shell.Application
$shell.NameSpace($zip).CopyHere($source)
Start-Sleep 15
$out = (New-Item -ItemType Directory -Force "$work\from-zip").FullName
$shell.NameSpace($out).CopyHere($shell.NameSpace($zip).Items(), 20)
Start-Sleep 15
"through an Explorer ZIP: $(Times "$out\source")"
