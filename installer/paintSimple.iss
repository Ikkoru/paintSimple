; The installer, built by tools/release.py, which passes:
;   /DVersion=0.1.0   the version from Cargo.toml
;   /DExe=...         the executable to install
;   /DOut=...         the folder the installer is written to
; tools/installer_test.py adds /DTest: the same installer under a name, a
; settings folder and a registry key of its own, so that a test leaves the
; real ones alone.
;
; It installs for the current user, so Windows asks for no administrator
; rights. The entries in File Explorer are the program's own work (Extras >
; Add To Explorer): the installer only runs it with --add-to-explorer and
; --remove-from-explorer.

#ifndef Version
  #error Build this with tools/release.py
#endif
#ifdef Test
  #define Name "paintSimple test"
  #define AppGuid "3f0d0a52-6c0e-4a39-9d53-7d6f3a0c1be4"
  #define TestArgs " --registry-root Software\paintSimple-test"
#else
  #define Name "paintSimple"
  #define AppGuid "065a5781-bbe9-48c9-80a4-15310358f89e"
  #define TestArgs ""
#endif
#define Url "https://github.com/Ikkoru/paintSimple"

[Setup]
AppId={#AppGuid}
AppName={#Name}
AppVersion={#Version}
AppVerName={#Name} {#Version}
AppPublisher=Ikkoru
AppPublisherURL={#Url}
AppSupportURL={#Url}/issues
AppUpdatesURL={#Url}/releases
AppCopyright=Copyright (c) 2026 Ikkoru. MIT License.
VersionInfoVersion={#Version}
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DefaultDirName={autopf}\{#Name}
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\paintSimple.exe
SetupIconFile=..\crates\app\assets\app.ico
WizardStyle=modern dynamic
OutputDir={#Out}
OutputBaseFilename=paintSimple-{#Version}-setup
#ifdef Test
; Uncompressed, so the test can search the installer for local paths.
Compression=none
#else
Compression=lzma2/max
SolidCompression=yes
#endif

[Tasks]
; Only on a first install: an update leaves the entries as the user has
; them, which Extras > Add To Explorer may have changed since.
Name: explorer; Description: "Add ""Edit with paintSimple"" to the &context menu, and paintSimple to the Open With list"; Check: IsFirstInstall
Name: desktop; Description: "Put a shortcut on the &desktop"; Flags: unchecked

[Files]
Source: "{#Exe}"; DestDir: "{app}"; DestName: "paintSimple.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\paintSimple.exe"
Name: "{autodesktop}\{#Name}"; Filename: "{app}\paintSimple.exe"; Tasks: desktop

[Run]
Filename: "{app}\paintSimple.exe"; Parameters: "--add-to-explorer{#TestArgs}"; Tasks: explorer
Filename: "{app}\paintSimple.exe"; Description: "Start paintSimple"; Flags: postinstall nowait skipifsilent

[UninstallRun]
; Runs before the files go. Shows Windows 11 Paint's entry again as well,
; if Extras > Hide "Edit with Paint" hid it.
Filename: "{app}\paintSimple.exe"; Parameters: "--remove-from-explorer{#TestArgs}"; RunOnceId: "explorer"

[Code]
var
  FirstInstall: Boolean;

function InitializeSetup: Boolean;
begin
  // Asked once, before this install writes the key.
  FirstInstall := not RegKeyExists(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#AppGuid}_is1');
  Result := True;
end;

function IsFirstInstall: Boolean;
begin
  Result := FirstInstall;
end;

// Windows lets nobody write to the executable of a running program.
function IsRunning: Boolean;
var
  Exe: String;
begin
  Result := False;
  Exe := ExpandConstant('{app}\paintSimple.exe');
  if FileExists(Exe) then
    try
      TFileStream.Create(Exe, fmOpenReadWrite or fmShareDenyNone).Free;
    except
      Result := True;
    end;
end;

function InitializeUninstall: Boolean;
begin
  Result := True;
  while Result and IsRunning do
    Result := SuppressibleMsgBox('paintSimple is open. Close it, then choose OK.', mbError, MB_OKCANCEL, IDCANCEL) = IDOK;
end;

function HasUnsavedWork(Recovery: String): Boolean;
var
  Found: TFindRec;
begin
  Result := FindFirst(Recovery + '\*.png', Found);
  if Result then
    FindClose(Found);
end;

// Asks whether the settings go too. They stay when nobody is there to ask,
// unless the uninstaller was started with /DELETESETTINGS=1.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Settings, Local, Question: String;
  Delete: Boolean;
begin
  if CurUninstallStep <> usPostUninstall then
    exit;
  Settings := ExpandConstant('{userappdata}\{#Name}');
  Local := ExpandConstant('{localappdata}\{#Name}');
  if not (DirExists(Settings) or DirExists(Local)) then
    exit;
  Delete := ExpandConstant('{param:DELETESETTINGS|0}') = '1';
  if not Delete then
  begin
    Question := 'Delete your paintSimple settings too?';
    if HasUnsavedWork(Local + '\recovery') then
      Question := Question + #13#10#13#10 + 'This also deletes a picture that was never saved, which paintSimple would offer back if you installed it again.';
    Delete := SuppressibleMsgBox(Question, mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES;
  end;
  if Delete then
  begin
    DelTree(Settings + '\settings.ini*', False, True, False);
    RemoveDir(Settings);
    DelTree(Local + '\recovery', True, True, True);
    RemoveDir(Local);
  end;
end;
