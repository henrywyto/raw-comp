# Installs quietly, opens the app, takes a picture, then uninstalls
param($Setup)
$ErrorActionPreference = 'Stop'
$before = [Environment]::GetEnvironmentVariable('Path', 'User')
Start-Process $Setup '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -Wait
$dir = "$env:LOCALAPPDATA\Programs\cr3pack"
& "$dir\cr3pack.exe" --help
if ($LASTEXITCODE) { throw 'the command line tool does not start' }
if (([Environment]::GetEnvironmentVariable('Path', 'User') -split ';') -notcontains $dir) { throw 'not on the path' }
if (-not (Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\cr3pack.lnk")) { throw 'no Start menu entry' }
$p = Start-Process "$dir\cr3pack-app.exe" -PassThru
Start-Sleep 20
if ($p.HasExited) { throw "the app closed with code $($p.ExitCode)" }
$p.Refresh()
"window: '$($p.MainWindowTitle)'"
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
$b = [Windows.Forms.Screen]::PrimaryScreen.Bounds
$i = New-Object Drawing.Bitmap $b.Width, $b.Height
[Drawing.Graphics]::FromImage($i).CopyFromScreen(0, 0, 0, 0, $i.Size)
$i.Save("$PWD\screen.png")
if ($p.MainWindowTitle -ne 'cr3pack') { throw 'no window' }
Stop-Process $p
Start-Sleep 2
Start-Process "$dir\unins000.exe" '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -Wait
Start-Sleep 5
if (Test-Path "$dir\cr3pack.exe") { throw 'still installed' }
$after = [Environment]::GetEnvironmentVariable('Path', 'User')
if ("$after".Trim(';') -ne "$before".Trim(';')) { throw "path not restored: '$before' became '$after'" }
'installed, opened and uninstalled'
