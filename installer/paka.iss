; The installer of Paka, for the current user only: the Explorer menus register
; under HKEY_CURRENT_USER, so no administrator rights are needed.
; Build: iscc /DAppVersion=1.2.3 installer\paka.iss, after cargo build --release.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define Binaries "..\target\release"

[Setup]
AppId={{A7DF6C48-BA5A-4A86-B2F2-B3C2380022E9}
AppName=Paka
AppVersion={#AppVersion}
DefaultDirName={autopf}\Paka
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\target\installer
OutputBaseFilename=Paka-{#AppVersion}-setup
SetupIconFile=..\paka-gui\res\paka.ico
UninstallDisplayIcon={app}\paka-gui.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; The Explorer holds the menu library while it runs: an update offers to close
; it and starts it again afterwards.
CloseApplications=yes
RestartApplications=yes

[Languages]
Name: "polish"; MessagesFile: "compiler:Languages\Polish.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
polish.NoAvx2=Paka wymaga procesora z instrukcjami AVX2: Intel od 2013 roku (Haswell), AMD od 2015 roku (Excavator).
english.NoAvx2=Paka needs a processor with AVX2 instructions: Intel since 2013 (Haswell), AMD since 2015 (Excavator).

[Files]
Source: "{#Binaries}\paka.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Binaries}\paka-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Binaries}\paka_shell.dll"; DestDir: "{app}"; Flags: ignoreversion regserver restartreplace uninsrestartdelete
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"

[Icons]
Name: "{autoprograms}\Paka"; Filename: "{app}\paka-gui.exe"

[Run]
Filename: "{app}\paka-gui.exe"; Description: "{cm:LaunchProgram,Paka}"; Flags: nowait postinstall skipifsilent

[Code]
const
  PF_AVX2_INSTRUCTIONS_AVAILABLE = 40;

function IsProcessorFeaturePresent(Feature: Cardinal): Boolean;
  external 'IsProcessorFeaturePresent@kernel32.dll stdcall';

// The programs are compiled for AVX2 (.cargo\config.toml): without it they
// would end at the first such instruction.
function InitializeSetup(): Boolean;
begin
  Result := IsProcessorFeaturePresent(PF_AVX2_INSTRUCTIONS_AVAILABLE);
  if not Result then
    SuppressibleMsgBox(CustomMessage('NoAvx2'), mbCriticalError, MB_OK, IDOK);
end;
