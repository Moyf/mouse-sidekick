#ifndef AppVersion
  #error Pass the Cargo package version with /DAppVersion=...
#endif

[Setup]
AppId=io.github.moyf.tinyhand-windows
AppName=TinyHand Windows
AppVersion={#AppVersion}
AppPublisher=Moyf
AppPublisherURL=https://github.com/Moyf/tinyhand-windows
DefaultDirName={localappdata}\Programs\TinyHand Windows
DefaultGroupName=TinyHand Windows
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=..\assets\app.ico
UninstallDisplayIcon={app}\tinyhand-windows.exe
OutputDir=..\dist
OutputBaseFilename=TinyHand-Windows-{#AppVersion}-x64-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
RestartApplications=no

[Files]
Source: "..\dist\portable\tinyhand-windows.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\portable\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\portable\LICENSE-TinyHand"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\portable\THIRD-PARTY-NOTICES.html"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\TinyHand Windows"; Filename: "{app}\tinyhand-windows.exe"
Name: "{group}\Third-party notices"; Filename: "{app}\THIRD-PARTY-NOTICES.html"

[Run]
Filename: "{app}\tinyhand-windows.exe"; Description: "{cm:LaunchProgram,TinyHand Windows}"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
begin
  if CurUninstallStep = usUninstall then
    if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run',
      'TinyHandWindows', Command) and
      (CompareText(Command, '"' + ExpandConstant('{app}\tinyhand-windows.exe') + '"') = 0) then
      RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'TinyHandWindows');
end;
