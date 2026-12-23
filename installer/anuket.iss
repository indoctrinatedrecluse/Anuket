; Anuket Windows installer (Inno Setup 6).
;
; Compiled by scripts/build-portable.ps1 after the portable package has been
; staged under dist/anuket-v<version>-windows-<arch>-portable/:
;
;   ISCC.exe /DAppVersion=1.5.1 /DArch=x64 installer\anuket.iss
;
; Options exposed to the user:
;   - custom install directory (shown on first install, remembered afterwards)
;   - Desktop and Start Menu shortcuts (both checked by default)
;   - Pin Anuket to the taskbar (unchecked by default, best effort)
;   - Launch Anuket after installation (checked by default)
;
; The setup shares the Anuket application icon, registers proper Control
; Panel (Apps & features) uninstall entries with that icon, and supports an
; unattended in-place update mode used by the in-app auto-updater:
;
;   anuket-v<version>-windows-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES ^
;       /NORESTART /CLOSEAPPLICATIONS /UPDATE=1 /DIR="<install dir>"

#ifndef AppVersion
  #define AppVersion "1.5.1"
#endif
#ifndef Arch
  #define Arch "x64"
#endif

#define AppName "Anuket"
#define AppExeName "anuket.exe"
#define AppPublisher "indoctrinatedrecluse"
#define AppIcon "..\assets\icons\anuket.ico"
#define StageDir "..\dist\anuket-v" + AppVersion + "-windows-" + Arch + "-portable"

[Setup]
; Stable application id: keeps upgrades on the same uninstall entry.
AppId={{9C0A4A1E-6B7F-4D2E-9A51-3F8C2E7B6D10}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL=https://github.com/indoctrinatedrecluse/Anuket
AppSupportURL=https://github.com/indoctrinatedrecluse/Anuket/issues
AppUpdatesURL=https://github.com/indoctrinatedrecluse/Anuket/releases
AppCopyright=Copyright (C) indoctrinatedrecluse
VersionInfoVersion={#AppVersion}.0
VersionInfoCompany={#AppPublisher}
VersionInfoDescription={#AppName} Setup
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersion}

; Per-user install (no UAC); {autopf} resolves to
; %LOCALAPPDATA%\Programs\Anuket, and the directory page lets the user pick
; any other folder on first install.
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
PrivilegesRequired=lowest
DisableDirPage=auto
DisableProgramGroupPage=auto
AllowNoIcons=yes
UsePreviousAppDir=yes
UsePreviousTasks=yes
UsePreviousGroup=yes

; Shared Anuket icon for the setup executable, shortcuts and the Control
; Panel uninstall entry.
SetupIconFile={#AppIcon}
UninstallDisplayIcon={app}\assets\icons\anuket.ico
UninstallDisplayName={#AppName} {#AppVersion}

LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=anuket-v{#AppVersion}-windows-{#Arch}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif

; Let the in-app updater replace a running install unattended.
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "startmenuicon"; Description: "Create a Start Menu shortcut"; GroupDescription: "{cm:AdditionalIcons}"
Name: "taskbaricon"; Description: "Pin Anuket to the taskbar"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "launchapp"; Description: "Launch Anuket after installation"; GroupDescription: "Startup:"

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\assets\icons\anuket.ico"; Tasks: desktopicon
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\assets\icons\anuket.ico"; Tasks: startmenuicon
Name: "{group}\Uninstall {#AppName}"; Filename: "{uninstallexe}"; IconFilename: "{app}\assets\icons\anuket.ico"; Tasks: startmenuicon

[Run]
; Normal install: optional launch from the finish page (task checked by default).
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent; Tasks: launchapp
; Auto-update mode: relaunch the freshly updated application.
Filename: "{app}\{#AppExeName}"; Description: "Restart {#AppName}"; Flags: nowait; Check: IsUpdateMode

[Code]
function IsUpdateMode(): Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

procedure PinToTaskbar();
var
  ShortcutDir, ShortcutName, Script: String;
  ResultCode: Integer;
begin
  ShortcutDir := ExpandConstant('{group}');
  ShortcutName := '{#AppName}.lnk';
  { Taskbar pinning has no supported API; this uses the classic shell verb. }
  Script := '$s=New-Object -ComObject Shell.Application;' +
    '$f=$s.Namespace(\"' + ShortcutDir + '\");' +
    'if($f){$i=$f.ParseName(\"' + ShortcutName + '\");' +
    'if($i){foreach($v in $i.Verbs()){if($v.Name -match \"Pin to tas.kbar\"){$v.DoIt();break}}}}';
  Exec('powershell.exe',
    '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -Command "' + Script + '"',
    '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and (not IsUpdateMode()) then
  begin
    if WizardIsTaskSelected('taskbaricon') then
      PinToTaskbar();
  end;
end;
