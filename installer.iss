; H7 Studio — установщик Inno Setup 6. Собирает build_windows.ps1.
; UTF-8 с BOM. Версия: ISCC /DAppVersion=0.1.0 /Orelease\v0.1.0 /Fимя

#ifndef AppVersion
  #error AppVersion is required. Run build_windows.ps1.
#endif

#define AppName "H7 Studio"
#define AppPublisher "Kurein MN"
#define AppURL "https://github.com/maximkurein/H7-Studio"
#define AppExe "H7 Studio.exe"

[Setup]
AppId={{A94D7C12-3B85-4E6A-9F21-6C8E4B0D7A53}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
OutputDir=release
OutputBaseFilename=H7-Studio-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
SetupIconFile=target\icon.ico
UninstallDisplayIcon={app}\{#AppExe}
CloseApplications=force

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "target\win-bundle\H7 Studio\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
