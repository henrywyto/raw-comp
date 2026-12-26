; iscc /DVersion=0.4.1 /DSource=folder /DOut=name packaging\windows.iss
[Setup]
AppId={{6D0E2C5B-7B1E-4B0B-9E55-3C1A0C4F7C31}
AppName=cr3pack
AppVersion={#Version}
AppPublisher=henrywyto
AppPublisherURL=https://github.com/henrywyto/raw-comp
DefaultDirName={autopf}\cr3pack
DisableProgramGroupPage=yes
; installs for one person, so no administrator password is needed
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..
OutputBaseFilename={#Out}
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\icon.ico
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
ChangesEnvironment=yes
CloseApplications=yes

[Tasks]
Name: desktop; Description: "Put a shortcut on the desktop"; Flags: unchecked
Name: path; Description: "Let me type cr3pack in a terminal"

[Files]
Source: "{#Source}\cr3pack.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\cr3pack-app.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\icon.ico"; DestDir: "{app}"
Source: "..\README.md"; DestDir: "{app}"
Source: "..\LICENSE"; DestDir: "{app}"
Source: "..\licenses\*"; DestDir: "{app}\licenses"

[Icons]
Name: "{autoprograms}\cr3pack"; Filename: "{app}\cr3pack-app.exe"; IconFilename: "{app}\icon.ico"
Name: "{autodesktop}\cr3pack"; Filename: "{app}\cr3pack-app.exe"; IconFilename: "{app}\icon.ico"; Tasks: desktop

[Run]
Filename: "{app}\cr3pack-app.exe"; Description: "Open cr3pack"; Flags: nowait postinstall skipifsilent

[Code]
const Env = 'Environment';

function Without(List, Dir: String): String;
var
  P: Integer;
  Part: String;
begin
  Result := '';
  while List <> '' do begin
    P := Pos(';', List);
    if P = 0 then P := Length(List) + 1;
    Part := Copy(List, 1, P - 1);
    Delete(List, 1, P);
    if (Part <> '') and (CompareText(RemoveBackslash(Part), RemoveBackslash(Dir)) <> 0) then begin
      if Result <> '' then Result := Result + ';';
      Result := Result + Part;
    end;
  end;
end;

procedure SetPath(Add: Boolean);
var
  Old, New: String;
begin
  if not RegQueryStringValue(HKCU, Env, 'Path', Old) then begin
    if RegValueExists(HKCU, Env, 'Path') then exit; { unreadable: leave it alone }
    Old := '';
  end;
  New := Without(Old, ExpandConstant('{app}'));
  if Add then begin
    if New <> '' then New := New + ';';
    New := New + ExpandConstant('{app}');
  end;
  if New <> Old then RegWriteExpandStringValue(HKCU, Env, 'Path', New);
end;

procedure CurStepChanged(Step: TSetupStep);
begin
  if (Step = ssPostInstall) and WizardIsTaskSelected('path') then SetPath(True);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usUninstall then SetPath(False);
end;
