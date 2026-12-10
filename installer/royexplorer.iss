; RoyExplorer's installer (Inno Setup 6.7.4 or later; 6.6 brought dark mode).
;
;   iscc /DAppVersion=0.4.0 /DArch=x64 /DSourceExe=..\dist\royexplorer-0.4.0.exe /O..\dist installer\royexplorer.iss
;
; `cargo xtask build` runs this when Inno Setup is installed. It installs for the current user by
; default (%LOCALAPPDATA%\Programs\RoyExplorer, no administrator approval); the first dialog also offers
; "all users" (Program Files). Besides the files it only writes the uninstall entry Windows lists
; under Settings > Apps, and for all users RoyExplorer's COM class (see [Registry]).
;
; RoyExplorer's own updater runs a newer setup with /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
; /NOREDIRECTIONGUARD, and /LAUNCH to start RoyExplorer again when it is done (with /BACKGROUND: in the
; background, no window). Without /LAUNCH (RoyExplorer was quit) nothing starts; the next start is the new
; version.
;
; RedirectionGuard (#406): Inno Setup 6.7.0 and later turn on this Windows mitigation for Setup,
; and a process with it can't follow junctions a standard user made (Scoop's `current`: os error
; 448). 6.7.0 to 6.7.3 pass it on to the RoyExplorer started by [Run], and so does 6.7.4 when Setup didn't
; have to ask for elevation, as in a per-user install; RoyExplorer then starts itself again through the
; desktop shell (crates/app/src/platform/windows/redirection_guard.rs). An update is per-user and
; silent, so the updater turns the mitigation off for it (/NOREDIRECTIONGUARD); an install started
; by hand keeps it.
; Uninstalling runs `royexplorer.exe --uninstall --quiet` first, which undoes what RoyExplorer changed itself
; (the search service, "Open folders in RoyExplorer", saved passwords, its data folders). Settings are
; kept or removed as asked; /KEEPSETTINGS or /REMOVESETTINGS answer for the in-app "Remove RoyExplorer".

; 6.7.0 to 6.7.3 pass RedirectionGuard on to the programs [Run] starts (see above).
#if Ver < EncodeVer(6,7,4)
  #error Inno Setup 6.7.4 or later is needed (6.7.0 to 6.7.3 pass RedirectionGuard on to RoyExplorer, #406)
#endif

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef Arch
  #define Arch "x64"
#endif
; Dark like Roy Music's Setup: near-black surfaces and one accent. /DWizardMode=light or dynamic for previews.
#ifndef WizardMode
  #define WizardMode "dark"
#endif
#ifndef SourceExe
  #error Pass /DSourceExe=<path to royexplorer.exe>
#endif
#if Arch == "arm64"
  #define ArchSuffix "-arm64"
  #define ArchAllowed "arm64"
#else
  #define ArchSuffix ""
  #define ArchAllowed "x64compatible"
#endif

[Setup]
AppId={{00F1929E-8121-4211-9D90-A83C6B9BD35C}
AppName=RoyExplorer
AppVersion={#AppVersion}
AppVerName=RoyExplorer {#AppVersion}
AppPublisher=Roynit
AppPublisherURL=https://github.com/Roynit/RoyExplorer
AppSupportURL=https://github.com/Roynit/RoyExplorer/issues
AppUpdatesURL=https://github.com/Roynit/RoyExplorer/releases
VersionInfoVersion={#Copy(AppVersion, 1, Pos("-", AppVersion + "-") - 1)}
VersionInfoProductName=RoyExplorer
VersionInfoDescription=RoyExplorer setup
DefaultDirName={autopf}\RoyExplorer
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed={#ArchAllowed}
ArchitecturesInstallIn64BitMode={#ArchAllowed}
MinVersion=10.0.17763
OutputBaseFilename=royexplorer-{#AppVersion}{#ArchSuffix}-setup
SetupIconFile=..\crates\app\assets\brand\royexplorer.ico
UninstallDisplayIcon={app}\royexplorer.exe
UninstallDisplayName=RoyExplorer
WizardStyle=modern {#WizardMode}
; The welcome page shows the night-sky panel; the next page checks the PC (see [Code]).
DisableWelcomePage=no
WizardSizePercent=100
WizardImageFile=wizard-100.bmp,wizard-125.bmp,wizard-150.bmp,wizard-175.bmp,wizard-200.bmp
WizardSmallImageFile=wizard-small-100.bmp,wizard-small-125.bmp,wizard-small-150.bmp,wizard-small-175.bmp,wizard-small-200.bmp
; Dynamic mode takes separate images for dark; the transparent ones work on both backgrounds.
WizardImageFileDynamicDark=wizard-100.bmp,wizard-125.bmp,wizard-150.bmp,wizard-175.bmp,wizard-200.bmp
WizardSmallImageFileDynamicDark=wizard-small-100.bmp,wizard-small-125.bmp,wizard-small-150.bmp,wizard-small-175.bmp,wizard-small-200.bmp
WizardImageAlphaFormat=defined
WizardImageStretch=no
WizardImageBackColor=$272727
WizardImageBackColorDynamicDark=$272727
Compression=lzma2/max
SolidCompression=yes
; RoyExplorer is asked to quit first (PrepareToInstall); whatever is left is closed by Windows.
CloseApplications=force
CloseApplicationsFilter=royexplorer.exe
RestartApplications=no

; Traditional and Simplified Chinese when this Inno Setup has them (they ship as unofficial
; translations in some versions).
#define ZhTw FileExists(CompilerPath + "Languages\ChineseTraditional.isl")
#define ZhCn FileExists(CompilerPath + "Languages\ChineseSimplified.isl")

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
#if ZhTw
Name: "zhtw"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"
#endif
#if ZhCn
Name: "zhcn"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#endif

[Messages]
en.WelcomeLabel1=Welcome to RoyExplorer
en.WelcomeLabel2=A fast, calm file explorer from Roynit.%n%nSetup looks at your PC first, then installs RoyExplorer for you in a moment.
en.FinishedHeadingLabel=RoyExplorer is ready
; The tasks page starts the install (no Ready page), and its button says so.
en.SelectTasksLabel2=Select the additional tasks you would like Setup to perform while installing [name], then click Install.

[CustomMessages]
en.KeepSettings=Keep your RoyExplorer settings, pinned folders and workspaces for next time?
#if ZhTw
zhtw.KeepSettings=要保留 RoyExplorer 的設定、釘選的資料夾和工作區，下次安裝時繼續使用嗎？
#endif
#if ZhCn
zhcn.KeepSettings=要保留 RoyExplorer 的设置、固定的文件夹和工作区，下次安装时继续使用吗？
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "royexplorer.exe"; Flags: ignoreversion

[Icons]
; The installed copy's AppUserModelID (`crates/platform/src/windows/app_id.rs`): pinned from
; these, RoyExplorer shares the taskbar button of its windows (#589).
Name: "{autoprograms}\RoyExplorer"; Filename: "{app}\royexplorer.exe"; AppUserModelID: "Roynit.RoyExplorer"
Name: "{autodesktop}\RoyExplorer"; Filename: "{app}\royexplorer.exe"; AppUserModelID: "Roynit.RoyExplorer"; Tasks: desktopicon

[Registry]
; All users only (#451): "Open folders in RoyExplorer" points folders at RoyExplorer's COM class from HKCU, but a
; program running as administrator doesn't read per-user COM classes, so it got "Class not
; registered". The class in HKLM lets it reach RoyExplorer; RunAs "Interactive User" makes COM start
; royexplorer.exe as the signed-in user, never as administrator. On its own (the setting off) nothing uses
; it. Uninstalling deletes both keys.
Root: HKLM; Subkey: "Software\Classes\CLSID\{{7CB77348-5352-44CF-847A-B4F99A6F43C9}"; ValueType: string; ValueName: ""; ValueData: "RoyExplorer"; Flags: uninsdeletekey; Check: IsAdminInstallMode
Root: HKLM; Subkey: "Software\Classes\CLSID\{{7CB77348-5352-44CF-847A-B4F99A6F43C9}"; ValueType: string; ValueName: "AppID"; ValueData: "{{7CB77348-5352-44CF-847A-B4F99A6F43C9}"; Check: IsAdminInstallMode
Root: HKLM; Subkey: "Software\Classes\CLSID\{{7CB77348-5352-44CF-847A-B4F99A6F43C9}\LocalServer32"; ValueType: string; ValueName: ""; ValueData: """{app}\royexplorer.exe"""; Check: IsAdminInstallMode
Root: HKLM; Subkey: "Software\Classes\AppID\{{7CB77348-5352-44CF-847A-B4F99A6F43C9}"; ValueType: string; ValueName: "RunAs"; ValueData: "Interactive User"; Flags: uninsdeletekey; Check: IsAdminInstallMode

[Run]
Filename: "{app}\royexplorer.exe"; Description: "{cm:LaunchProgram,RoyExplorer}"; Flags: nowait postinstall skipifsilent runasoriginaluser
; After an update RoyExplorer reopens the tabs that were open (`--after-update`; 0: the old process is
; already gone, there is nothing to wait for).
Filename: "{app}\royexplorer.exe"; Parameters: "--after-update 0"; Check: LaunchAfterUpdate; Flags: nowait runasoriginaluser
; Updated while RoyExplorer ran in the background with no window open: back in the background.
Filename: "{app}\royexplorer.exe"; Parameters: "--background"; Check: LaunchInBackground; Flags: nowait runasoriginaluser

[Code]
var
  KeepSettings: Boolean;

function HasParam(Name: String): Boolean;
begin
  Result := Pos(Uppercase(Name), Uppercase(GetCmdTail)) > 0;
end;

{ RoyExplorer's updater passes /LAUNCH so the new version starts when the silent update is done. }
function LaunchAfterUpdate: Boolean;
begin
  Result := WizardSilent and HasParam('/LAUNCH') and not HasParam('/BACKGROUND');
end;

{ /LAUNCH /BACKGROUND: RoyExplorer ran in the background with no window, and goes back to that. }
function LaunchInBackground: Boolean;
begin
  Result := WizardSilent and HasParam('/LAUNCH') and HasParam('/BACKGROUND');
end;

const
  Rows = 5;
  AccentGreen = $8CD63D;
  AccentAmber = $4DB8FF;
  AccentRed = $7F72F3;
  Quiet = $808080;

var
  CheckPage: TWizardPage;
  Marks: array[0..4] of TPanel;
  Titles, Notes: array[0..4] of TNewStaticText;
  ChecksDone, ChecksBlocked: Boolean;

procedure AddRow(I: Integer; Title: String);
var
  Y: Integer;
begin
  Y := ScaleY(I * 47);
  { A small coloured badge: the colour says how the check went, the glyph in it what it is. }
  Marks[I] := TPanel.Create(CheckPage);
  Marks[I].Parent := CheckPage.Surface;
  Marks[I].Left := ScaleX(4);
  Marks[I].Top := Y + ScaleY(1);
  Marks[I].Width := ScaleX(26);
  Marks[I].Height := ScaleY(26);
  Marks[I].BevelOuter := bvNone;
  Marks[I].ParentBackground := False;
  Marks[I].Color := $3A3A3A;
  Marks[I].Font.Name := 'Segoe UI Symbol';
  Marks[I].Font.Size := 11;
  Marks[I].Font.Style := [fsBold];
  Marks[I].Font.Color := clWhite;
  Marks[I].Caption := '';
  Titles[I] := TNewStaticText.Create(CheckPage);
  Titles[I].Parent := CheckPage.Surface;
  Titles[I].Left := ScaleX(42);
  Titles[I].Top := Y;
  Titles[I].Caption := Title;
  Titles[I].Font.Style := [fsBold];
  Titles[I].Font.Size := 10;
  Notes[I] := TNewStaticText.Create(CheckPage);
  Notes[I].Parent := CheckPage.Surface;
  Notes[I].Left := ScaleX(42);
  Notes[I].Top := Y + ScaleY(21);
  Notes[I].AutoSize := False;
  Notes[I].Width := CheckPage.SurfaceWidth - ScaleX(42);
  Notes[I].Caption := 'Waiting';
  Notes[I].Font.Color := Quiet;
end;

procedure InitializeWizard;
begin
  CheckPage := CreateCustomPage(wpWelcome, 'Checking your PC', 'RoyExplorer looks at what it needs before it installs.');
  AddRow(0, 'Windows');
  AddRow(1, 'Processor');
  AddRow(2, 'Disk space');
  AddRow(3, 'Earlier version');
  AddRow(4, 'Install for');
end;

{ A little spinner while one row is looked at, then its result. }
procedure Settle(I: Integer; Mark: String; Color: TColor; Note: String);
var
  Step: Integer;
  Frames: String;
begin
  Frames := '◐◓◑◒◐◓';
  Marks[I].Color := $FF9C7C;
  Notes[I].Caption := 'Checking…';
  for Step := 1 to Length(Frames) do
  begin
    Marks[I].Caption := Copy(Frames, Step, 1);
    WizardForm.Update;
    Sleep(45);
  end;
  Marks[I].Caption := Mark;
  Marks[I].Color := Color;
  Notes[I].Caption := Note;
  Notes[I].Font.Color := $C0C0C0;
  WizardForm.Update;
end;

procedure RunChecks;
var
  Free, Total: Int64;
  Old, Key, Name: String;
  Win: TWindowsVersion;
begin
  GetWindowsVersionEx(Win);
  if Win.Build >= 22000 then Name := 'Windows 11' else Name := 'Windows 10';
  ChecksBlocked := False;
  WizardForm.NextButton.Enabled := False;
  Settle(0, '✓', AccentGreen, Name + ' (build ' + IntToStr(Win.Build) + '), supported');
  if IsArm64 then
    Settle(1, '✓', AccentGreen, 'ARM64, this build is made for it')
  else
    Settle(1, '✓', AccentGreen, 'x64, this build is made for it');
  if GetSpaceOnDisk64(ExtractFileDrive(ExpandConstant('{localappdata}')), Free, Total) and (Free < 209715200) then
  begin
    ChecksBlocked := True;
    Settle(2, '!', AccentRed, 'About 200 MB is needed; free some space and run Setup again');
  end
  else
    Settle(2, '✓', AccentGreen, 'Enough room on your drive');
  Key := 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{00F1929E-8121-4211-9D90-A83C6B9BD35C}_is1';
  if RegQueryStringValue(HKCU, Key, 'DisplayVersion', Old) or RegQueryStringValue(HKLM, Key, 'DisplayVersion', Old) then
    Settle(3, '↻', AccentAmber, 'Version ' + Old + ' is installed; it is updated and your settings stay')
  else
    Settle(3, '✓', AccentGreen, 'None, a fresh install');
  if IsAdminInstallMode then
    Settle(4, '✓', AccentGreen, 'All users on this PC (administrator)')
  else
    Settle(4, '✓', AccentGreen, 'Just you. No administrator rights needed');
  ChecksDone := True;
  WizardForm.NextButton.Enabled := not ChecksBlocked;
end;

{ Without the Ready page, the page before it starts the install: say so on its button. }
procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = wpSelectTasks then
    WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
  if CurPageID = CheckPage.ID then
  begin
    if ChecksDone then
      WizardForm.NextButton.Enabled := not ChecksBlocked
    else
      RunChecks;
  end;
end;

{ Ask a running RoyExplorer to quit before its exe is replaced. Nothing happens when none is running. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Result := '';
  if FileExists(ExpandConstant('{app}\royexplorer.exe')) then
  begin
    { Returns once RoyExplorer is gone (up to 10 s); whatever is left is closed by Windows. }
    Exec(ExpandConstant('{app}\royexplorer.exe'), '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Params: String;
  Code, I: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    if HasParam('/KEEPSETTINGS') then
      KeepSettings := True
    else if HasParam('/REMOVESETTINGS') then
      KeepSettings := False
    else if UninstallSilent then
      KeepSettings := True
    else
      KeepSettings := MsgBox(CustomMessage('KeepSettings'), mbConfirmation, MB_YESNO) = IDYES;
    Params := '--uninstall --quiet';
    if KeepSettings then
      Params := Params + ' --keep-settings';
    Exec(ExpandConstant('{app}\royexplorer.exe'), Params, '', SW_HIDE, ewWaitUntilTerminated, Code);
    { RoyExplorer has quit, but Windows may hold its exe a moment longer: wait until it can go. }
    for I := 1 to 30 do
    begin
      if not FileExists(ExpandConstant('{app}\royexplorer.exe')) then
        Break;
      if DeleteFile(ExpandConstant('{app}\royexplorer.exe')) then
        Break;
      Sleep(500);
    end;
  end;
end;
