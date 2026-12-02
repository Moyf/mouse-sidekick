#ifndef AppVersion
  #error Pass the Cargo package version with /DAppVersion=...
#endif

[Setup]
AppId=io.github.moyf.tinyhand-windows
AppName=Mouse Sidekick
AppVersion={#AppVersion}
AppPublisher=Moyf
AppPublisherURL=https://github.com/Moyf/mouse-sidekick
DefaultDirName={localappdata}\Programs\Mouse Sidekick
DefaultGroupName=Mouse Sidekick
UsePreviousGroup=no
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=..\assets\app.ico
UninstallDisplayIcon={app}\mouse-sidekick.exe
OutputDir=..\dist
OutputBaseFilename=Mouse-Sidekick-{#AppVersion}-x64-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
RestartApplications=no

[Files]
Source: "..\dist\portable\mouse-sidekick.exe"; DestDir: "{app}"; Flags: ignoreversion
; Replace the old executable only on upgrades, so any old shortcuts and
; launch-at-login commands still run the fixed version.
Source: "..\dist\portable\mouse-sidekick.exe"; DestDir: "{app}"; DestName: "tinyhand-windows.exe"; Flags: ignoreversion; Check: FileExists(ExpandConstant('{app}\tinyhand-windows.exe'))
Source: "..\dist\portable\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\portable\LICENSE-TinyHand"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\portable\THIRD-PARTY-NOTICES.html"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Mouse Sidekick"; Filename: "{app}\mouse-sidekick.exe"
Name: "{group}\Third-party notices"; Filename: "{app}\THIRD-PARTY-NOTICES.html"

[Run]
Filename: "{app}\mouse-sidekick.exe"; Description: "{cm:LaunchProgram,Mouse Sidekick}"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
begin
  if CurUninstallStep = usUninstall then
    if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run',
      'TinyHandWindows', Command) and
      ((CompareText(Command, '"' + ExpandConstant('{app}\mouse-sidekick.exe') + '"') = 0) or
       (CompareText(Command, '"' + ExpandConstant('{app}\tinyhand-windows.exe') + '"') = 0)) then
      RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'TinyHandWindows');
end;
