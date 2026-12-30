; Inno Setup script for Ferrite's Windows installer.
; Run through package.ps1, which builds the programs first and passes
; the version, the build folder and the output folder:
;   iscc /DAppVersion=0.1.0 /DBinDir=..\..\target\release /DOutDir=..\..\dist\windows ferrite.iss
; The installer installs for the current user by default (no
; administrator prompt) and can install for everyone instead.

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef BinDir
  #define BinDir "..\..\target\release"
#endif
#ifndef OutDir
  #define OutDir "..\..\dist\windows"
#endif

[Setup]
; Keep AppId the same across versions so updates replace the old install.
AppId={{E757D0C3-E912-4365-BBA6-430AC5C56202}
AppName=Ferrite
AppVersion={#AppVersion}
AppVerName=Ferrite {#AppVersion}
DefaultDirName={autopf}\Ferrite
DefaultGroupName=Ferrite
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible arm64
ArchitecturesInstallIn64BitMode=x64compatible arm64
OutputDir={#OutDir}
OutputBaseFilename=Ferrite-{#AppVersion}-windows-setup
SetupIconFile=..\..\assets\icons\ferrite.ico
UninstallDisplayIcon={app}\ferrite-ui.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#BinDir}\ferrite-ui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\ferrite.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\WinDivert.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\WinDivert64.sys"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\WinDivert-LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Ferrite"; Filename: "{app}\ferrite-ui.exe"
Name: "{autodesktop}\Ferrite"; Filename: "{app}\ferrite-ui.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\ferrite-ui.exe"; Description: "{cm:LaunchProgram,Ferrite}"; Flags: nowait postinstall skipifsilent
