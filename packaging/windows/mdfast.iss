; Inno Setup script for mdfast (Windows x64)
; Build binary first: cargo build --release -p md-app
; Run packaging\windows\build-installers.ps1 to build the companion installer first.
#ifndef BinDir
#define BinDir "..\..\target\release"
#endif

#define AppName "mdfast"
#ifndef AppVersion
#define AppVersion "0.5.0"
#endif
#define AppExe "mdfast.exe"

[Setup]
AppId={{8F9F4A54-7D1B-49A1-9E2E-1B0D1D8D3001}
AppName={#AppName}
AppVersion={#AppVersion}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
OutputDir=..\..\target\installer
OutputBaseFilename=mdfast-{#AppVersion}-setup-x64
Compression=lzma2/max
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
SetupIconFile=..\..\assets\icon.ico
UninstallDisplayIcon={app}\{#AppExe}

[Tasks]
Name: "ai"; Description: "Install MDFast AI Bridge (optional, separately removable)"; GroupDescription: "Agent integrations:"; Flags: unchecked

[Files]
Source: "{#BinDir}\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\mdfast-updater.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\installer\mdfast-ai-{#AppVersion}-setup-x64.exe"; DestName: "bridge-setup.exe"; DestDir: "{tmp}"; Tasks: ai; Flags: deleteafterinstall

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"

[Registry]
Root: HKCU; Subkey: "Software\mdfast"; ValueType: string; ValueName: "InstallDir"; ValueData: "{app}"; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\mdfast.Markdown"; ValueType: string; ValueData: "Markdown Document"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\mdfast.Markdown\DefaultIcon"; ValueType: string; ValueData: """{app}\{#AppExe}"",0"
Root: HKA; Subkey: "Software\Classes\mdfast.Markdown\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExe}"" ""%1"""
Root: HKA; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: string; ValueName: "mdfast.Markdown"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: string; ValueName: "mdfast.Markdown"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.md\shell\OpenWithMdfast"; ValueType: string; ValueData: "Open with mdfast"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.md\shell\OpenWithMdfast"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#AppExe}"",0"
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.md\shell\OpenWithMdfast\command"; ValueType: string; ValueData: """{app}\{#AppExe}"" ""%1"""
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.markdown\shell\OpenWithMdfast"; ValueType: string; ValueData: "Open with mdfast"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.markdown\shell\OpenWithMdfast"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#AppExe}"",0"
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.markdown\shell\OpenWithMdfast\command"; ValueType: string; ValueData: """{app}\{#AppExe}"" ""%1"""

[Code]
procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('ai') then
  begin
    if not Exec(ExpandConstant('{tmp}\bridge-setup.exe'),
      ExpandConstant('/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR="{app}"'),
      '', SW_HIDE, ewWaitUntilTerminated, ResultCode) or (ResultCode <> 0) then
      RaiseException('Could not install MDFast AI Bridge. Run the separate AI installer after closing the editor and MCP clients.');
  end;
end;

[Run]
Filename: "{app}\{#AppExe}"; Description: "Launch {#AppName}"; Flags: nowait postinstall skipifsilent
