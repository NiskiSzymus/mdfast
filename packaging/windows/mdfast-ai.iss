; The optional companion owns its own uninstall log, never the editor or associations.
#ifndef AppVersion
#define AppVersion "0.5.0"
#endif
#ifndef BinDir
#define BinDir "..\..\target\release"
#endif

[Setup]
AppId={{AA9E7520-65F2-4560-B837-0528F8CF3B0E}
AppName=MDFast AI Bridge
AppVersion={#AppVersion}
DefaultDirName={code:EditorDirectory}
DisableDirPage=no
DirExistsWarning=no
UninstallFilesDir={app}\ai-uninstall
OutputDir=..\..\target\installer
OutputBaseFilename=mdfast-ai-{#AppVersion}-setup-x64
Compression=lzma2
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
SetupIconFile=..\..\assets\icon.ico
UninstallDisplayIcon={app}\mdfast-mcp.exe

[Files]
Source: "{#BinDir}\mdfast-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion

[UninstallRun]
Filename: "{app}\mdfast-mcp.exe"; Parameters: "--unregister-managed"; Flags: runhidden waituntilterminated skipifdoesntexist; RunOnceId: "RemoveManagedClients"

[Code]
function EditorDirectory(Param: String): String;
begin
  if not RegQueryStringValue(HKCU, 'Software\mdfast', 'InstallDir', Result) then
    Result := ExpandConstant('{autopf}\mdfast');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not FileExists(ExpandConstant('{app}\mdfast.exe')) then
    Result := 'Select the folder containing mdfast.exe. Install or extract MDFast first.';
end;
