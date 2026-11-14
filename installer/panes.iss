; Panes setup: one exe that installs Panes for the current user and, when it
; is missing, the Parsec Virtual Display Driver.
;
; Build with installer\build.ps1, or: ISCC installer\panes.iss
;
; The driver is NOT bundled (Parsec gives no permission to redistribute it).
; Setup downloads Parsec's own signed installer from Parsec's server, checks
; it against the SHA-256 below and runs it, so the user installs it from
; Parsec directly. Keep the URL and hash in step with src\driver.rs.

#define AppName "Panes"
; Taken from the built exe (res\app.rc), so the two never disagree.
#define AppVersion GetStringFileInfo(AddBackslash(SourcePath) + "..\target\release\Panes.exe", "ProductVersion")
#define AppExe "Panes.exe"

#define DriverUrl "https://builds.parsec.app/vdd/parsec-vdd-0.45.0.0.exe"
#define DriverSha256 "e23332448fdaf5aa017cb308db5ef6855fac526a7ded05d80c039404126d5362"
#define DriverFile "parsec-vdd-setup.exe"

[Setup]
AppId={{C04C9133-29B8-4C50-BC48-0010A1B416C6}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppComments=One screen. Many displays.
AppPublisher=Panes
AppPublisherURL=https://github.com/omarh4zim/panes
AppSupportURL=https://github.com/omarh4zim/panes/issues
AppUpdatesURL=https://github.com/omarh4zim/panes/releases
DefaultDirName={autopf}\{#AppName}
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
; x64 Windows only: the Parsec driver has no ARM64 build.
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.19044
OutputDir=..\target\installer
OutputBaseFilename=Panes-Setup
SetupIconFile=..\res\icon.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
WizardStyle=modern dynamic windows11
WizardImageFile=large.png
WizardSmallImageFile=small.png
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
VersionInfoVersion={#AppVersion}
VersionInfoProductName={#AppName}
VersionInfoDescription={#AppName} Setup

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Put a Panes shortcut on the desktop"
Name: "autostart"; Description: "Start Panes when I sign in to Windows"; Flags: unchecked

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD_PARTY_LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
; Same value Panes writes for its own "Open at Login" switch (src\autostart.rs).
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Panes"; ValueData: """{app}\{#AppExe}"""; Tasks: autostart
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Panes"; Flags: uninsdeletevalue dontcreatekey

[Run]
Filename: "{app}\{#AppExe}"; Description: "Open Panes now"; Flags: postinstall nowait skipifsilent

[Code]
const
  WM_CLOSE = $0010;
  DriverKey = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\ParsecVDD';
  // Held by the tray and settings processes until they exit (src\brand.rs).
  PanesMutexes = 'Local\Panes.Tray,Local\Panes.Settings';

function DriverInstalled: Boolean;
begin
  Result := RegKeyExists(HKLM64, DriverKey);
end;

procedure CloseWindow(const ClassName: String);
var
  Wnd: HWND;
begin
  Wnd := FindWindowByClassName(ClassName);
  if Wnd <> 0 then
    PostMessage(Wnd, WM_CLOSE, 0, 0);
end;

// Ask a running Panes to quit the normal way, so it stops its splits and puts
// the real displays back, then wait up to 20 s for it to exit.
function ClosePanes: Boolean;
var
  I: Integer;
begin
  Result := not CheckForMutexes(PanesMutexes);
  if Result then
    Exit;
  CloseWindow('PanesSettings');
  CloseWindow('PanesTray');
  for I := 1 to 100 do
  begin
    Sleep(200);
    if not CheckForMutexes(PanesMutexes) then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not ClosePanes then
    Result := 'Panes is still running. Right-click its tray icon, choose Quit Panes, then run Setup again.';
end;

var
  DownloadPage: TDownloadWizardPage;
  DriverDownloaded: Boolean;

procedure InitializeWizard;
begin
  DownloadPage := CreateDownloadPage('Downloading the display driver',
    'Panes uses the free Parsec Virtual Display Driver. Setup is getting it from Parsec.', nil);
end;

// Before installing: fetch Parsec's installer (only when the driver is
// missing). A failed download never stops Panes from being installed.
function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID <> wpReady) or DriverInstalled then
    Exit;
  DownloadPage.Clear;
  DownloadPage.Add('{#DriverUrl}', '{#DriverFile}', '{#DriverSha256}');
  DownloadPage.Show;
  try
    try
      DownloadPage.Download;
      DriverDownloaded := True;
    except
      if DownloadPage.AbortedByUser then
        Log('Driver download cancelled')
      else
        Log('Driver download failed: ' + GetExceptionMessage);
    end;
  finally
    DownloadPage.Hide;
  end;
end;

procedure DriverMissingNote(const Why: String);
begin
  SuppressibleMsgBox(Why + #13#10#13#10
    + 'Panes is installed, but it needs the display driver to make screens. '
    + 'Open Panes and click Install Driver, or run this in a terminal:'
    + #13#10#13#10 + '    winget install Parsec.ParsecVDD',
    mbInformation, MB_OK, IDOK);
end;

// Run Parsec's own installer, with its own screens (it asks for
// administrator rights itself).
procedure InstallDriver;
var
  Code: Integer;
begin
  if DriverInstalled then
    Exit;
  if not DriverDownloaded then
  begin
    DriverMissingNote('The display driver could not be downloaded from Parsec (is the PC offline?).');
    Exit;
  end;
  WizardForm.StatusLabel.Caption := 'Installing the Parsec display driver...';
  if not ShellExec('runas', ExpandConstant('{tmp}\{#DriverFile}'), '', '', SW_SHOWNORMAL,
      ewWaitUntilTerminated, Code) or not DriverInstalled then
    DriverMissingNote('The display driver was not installed.');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    InstallDriver;
end;

function InitializeUninstall: Boolean;
begin
  Result := ClosePanes;
  if not Result then
    SuppressibleMsgBox('Panes is still running. Right-click its tray icon, choose Quit Panes, then try again.',
      mbError, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usPostUninstall) and not UninstallSilent then
    if MsgBox('Also delete your Panes settings and logs?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
    begin
      DelTree(ExpandConstant('{userappdata}\Panes'), True, True, True);
      DelTree(ExpandConstant('{localappdata}\Panes'), True, True, True);
    end;
end;
