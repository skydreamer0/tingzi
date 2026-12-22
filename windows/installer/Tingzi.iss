; 聽字・注音與語音輸入法：Windows 安裝程式（Inno Setup 6）。
; 不直接編譯這個檔，請用 windows/build_installer.py：它先核對發行 ZIP 的檔案清單，
; 再以 /DAppVersion、/DPayloadZip、/DOutputDir 呼叫 ISCC。
;
; 安裝程式只是把發行 ZIP 的內容交給既有的 InstallTingzi.cmd：註冊、升級與保留資料的規則都沿用它與
; TingziVersion.exe，這裡不重寫。安裝程式另外負責：WebView2 Runtime、在「設定 → 應用程式」登記，
; 以及解除安裝時詢問是否保留個人資料。

#ifndef AppVersion
  #error 請以 /DAppVersion=<版號> 指定版本
#endif
#ifndef PayloadZip
  #error 請以 /DPayloadZip=<發行 ZIP> 指定內容
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

#define AppName "聽字・注音與語音輸入法"
#define ServiceClsid "{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}"
#define WebView2Client "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

[Setup]
; AppId 決定「設定 → 應用程式」裡的那一筆，發行後不可再改。
AppId={{D8B8670C-C282-48DE-8673-AFC4631934BA}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Tingzi contributors
AppPublisherURL=https://github.com/skydreamer0/tingzi
AppSupportURL=https://github.com/skydreamer0/tingzi/issues
AppUpdatesURL=https://github.com/skydreamer0/tingzi/releases
VersionInfoVersion={#AppVersion}
VersionInfoProductName={#AppName}
; 安裝位置由產品識別規定（%ProgramFiles%\Tingzi），不讓使用者改。
DefaultDirName={commonpf64}\Tingzi
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableWelcomePage=no
UsePreviousAppDir=no
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern
SetupIconFile=..\tingzi.ico
UninstallDisplayIcon={app}\tingzi.ico
UninstallDisplayName={#AppName}
OutputDir={#OutputDir}
OutputBaseFilename=Tingzi-Setup-{#AppVersion}-x64
Compression=lzma2/max
SolidCompression=yes
; 安裝程式只在 {app} 放圖示與解除安裝程式；其餘檔案由 InstallTingzi.cmd 放進版本子目錄，
; 正在使用的舊版不會被覆蓋，所以不需要關閉其他程式。
CloseApplications=no
RestartIfNeededByRun=no
; 解除安裝時可選擇刪除目前使用者的個人資料。
UsedUserAreasWarning=no
; 自動更新與設定頁的「安裝」可能同時開出兩個安裝程式；第二個會在這裡停下，不去停掉第一個剛啟動的新版浮窗。
SetupMutex=TingziSetupV1
; 一律寫安裝記錄到 %TEMP%（檔名「Setup Log <日期> #<編號>.txt」），在別人電腦上裝不起來時可以請對方傳回來。
SetupLogging=yes

[Languages]
Name: "zh_TW"; MessagesFile: "ChineseTraditional.isl"

[Messages]
zh_TW.WelcomeLabel2=這會在電腦上安裝 [name/ver]。%n%n裝好後按 Win＋空白鍵即可切換到聽字的注音，按錄音快捷鍵即可語音輸入。已經裝過聽字的話，這會直接升級，偏好、詞表、學習資料與已下載的模型都會保留。

[Files]
Source: "..\tingzi.ico"; DestDir: "{app}"; Flags: ignoreversion
; 發行 ZIP 原封不動帶著，在 PrepareToInstall 解開並執行 InstallTingzi.cmd；註冊失敗時安裝程式會停下，不留下任何登記。
Source: "{#PayloadZip}"; DestName: "payload.zip"; Flags: dontcopy

[Run]
Filename: "{app}\TingziLauncher.exe"; Parameters: "--show"; Description: "開啟語音浮窗"; Flags: postinstall nowait skipifsilent runasoriginaluser; Check: IsFirstInstall

[UninstallRun]
; 取消註冊改在 [Code] 的 usUninstall 執行並檢查結果：這裡的項目不看結束碼，取消註冊失敗時仍會刪檔。
; 這一項什麼都不做，只是用同一個 RunOnceId 蓋掉舊版移除記錄裡的同名項目，舊的移除腳本不會再跑一次。
Filename: "{cmd}"; Parameters: "/d /c exit 0"; Flags: runhidden; RunOnceId: "RemoveTingzi"

[Code]
var
  WasInstalled: Boolean;
  DownloadPage: TDownloadWizardPage;
  InstallProgressPage: TOutputMarqueeProgressWizardPage;
  DeletePersonalData: Boolean;
  FloatWasRunning_: Boolean;
  VoiceStartupUnconfirmed: Boolean;
  HeldUpgrade: String;
  UninstallRestartRequired: Boolean;
  UninstallHasUnscheduledFiles: Boolean;
  RegisteredUninstallVersion: String;

function MoveFileExForUninstall(ExistingName: String; NewName: Integer; Flags: Cardinal): Boolean;
  external 'MoveFileExW@kernel32.dll stdcall uninstallonly';

function UninstallFileAttributes(Name: String): Cardinal;
  external 'GetFileAttributesW@kernel32.dll stdcall uninstallonly';

function UninstallTickCount: Cardinal;
  external 'GetTickCount@kernel32.dll stdcall uninstallonly';

function UninstallRootIsLink: Boolean;
begin
  Result := UninstallFileAttributes(ExpandConstant('{app}')) and $400 <> 0;
  if Result then
    Log('Leaving reparse-point install root and its target untouched: ' + ExpandConstant('{app}'));
end;

function InitializeUninstall: Boolean;
var
  Active: String;
begin
  Result := not UninstallRootIsLink;
  if Result and RegQueryStringValue(HKLM64,
    'SOFTWARE\Classes\CLSID\{#ServiceClsid}\InprocServer32', '', Active) then
    if CompareText(ExtractFileName(Active), 'TingziTextService64.dll') = 0 then
      RegisteredUninstallVersion := ExtractFileDir(Active);
end;

function IsProgramVersion(const Name: String): Boolean;
var
  I, Dots, Digits: Integer;
begin
  Result := False;
  if (Length(Name) < 6) or (Name[1] <> 'v') then exit;
  Dots := 0;
  Digits := 0;
  for I := 2 to Length(Name) do
    if Name[I] = '.' then
    begin
      if Digits = 0 then exit;
      Dots := Dots + 1;
      Digits := 0;
    end
    else if (Name[I] >= '0') and (Name[I] <= '9') then
      Digits := Digits + 1
    else
      exit;
  Result := (Dots = 2) and (Digits > 0);
end;

function IsInstalledProgramVersion(const Path, Name: String): Boolean;
var
  KnownVersion: Boolean;
begin
  Result := False;
  if not IsProgramVersion(Name) or (UninstallFileAttributes(Path) and $400 <> 0) then exit;
  if not FileExists(Path + '\TingziTextService64.dll') then exit;
  if CompareText(Path, RegisteredUninstallVersion) = 0 then
    Result := True
  else
  begin
    KnownVersion := Pos('|' + Name + '|',
      '|v0.6.0|v0.6.1|v0.6.2|v0.6.3|v0.6.4|v0.6.5|v0.6.6|v0.7.0|v0.7.1|' +
      'v0.7.2|v0.7.3|v0.7.4|v0.7.5|v0.7.6|v0.7.7|v0.8.0|v0.9.0|v0.10.0|v0.11.0|v0.12.0|v0.12.1|v0.13.0|v{#AppVersion}|') > 0;
    // An upgrade moves an earlier version's voice program aside (see upgrade.cpp), so its
    // folder may hold no TingziFloat.exe; the folder itself is still that version's.
    Result := KnownVersion and DirExists(Path + '\TingziFloat') and
      (UninstallFileAttributes(Path + '\TingziFloat') and $400 = 0);
  end;
  if Result then Log('Verified installed Tingzi version: ' + Path);
end;

function IsProgramRootFile(const Name: String): Boolean;
var
  LowerName, Extension: String;
  PendingSuffix: Integer;
begin
  LowerName := Lowercase(Name);
  PendingSuffix := Pos('.tingzi-delete-', LowerName);
  if PendingSuffix > 0 then
    LowerName := Copy(LowerName, 1, PendingSuffix - 1);
  Result := Pos('|' + LowerName + '|',
    '|tingzisetup64.exe|tingzisetup32.exe|tingzitextservice64.dll|tingzitextservice32.dll|' +
    'readme.md|removetingzi.cmd|voiceshortcuts.ps1|tingzi.cin|phrases.txt|' +
    'mcbopomofo-license.txt|acknowledgements.md|tingzi.ico|tingzipad.exe|' +
    'tingzikeyboard.exe|tingzilearning.exe|tingziversion.exe|installtingzi.cmd|' +
    'tingzi.svg|pairs.txt|pairs-notice.txt|third-party-notices.txt|tingzilauncher.exe|voice-build.txt|verifytingzi.ps1|release-manifest.json|') > 0;
  if Result or (Length(LowerName) <> 12) then exit;
  Extension := Copy(LowerName, 9, 4);
  Result := (Copy(LowerName, 1, 5) = 'unins') and
    (LowerName[6] >= '0') and (LowerName[6] <= '9') and
    (LowerName[7] >= '0') and (LowerName[7] <= '9') and
    (LowerName[8] >= '0') and (LowerName[8] <= '9') and
    ((Extension = '.exe') or (Extension = '.dat') or (Extension = '.msg'));
end;

procedure RemoveOwnedFile(const Path: String);
var
  Pending, Unique: String;
  Attempt: Integer;
begin
  if DeleteFile(Path) then exit;
  Pending := Path;
  if Pos('.tingzi-delete-', ExtractFileName(Path)) = 0 then
  begin
    Unique := Path + '.tingzi-delete-' + IntToStr(UninstallTickCount);
    Attempt := 0;
    while FileExists(Unique + '-' + IntToStr(Attempt)) do
      Attempt := Attempt + 1;
    Unique := Unique + '-' + IntToStr(Attempt);
    if RenameFile(Path, Unique) then
    begin
      Pending := Unique;
      Log('Renamed locked owned file for removal: ' + Path + ' -> ' + Pending);
    end;
    if Pending = Path then
    begin
      Log('Leaving locked owned file because rename failed: ' + Path);
      UninstallHasUnscheduledFiles := True;
      exit;
    end;
  end;
  if not MoveFileExForUninstall(Pending, 0, 4) then
    RaiseException('Cannot schedule removal of ' + Pending + ': ' + SysErrorMessage(DLLGetLastError));
  Log('Removal pending reboot: ' + Pending);
  UninstallRestartRequired := True;
end;

procedure RemoveProgramTree(const Path: String);
var
  Entry: TFindRec;
  Child: String;
  Removed: Boolean;
begin
  if FindFirst(Path + '\*', Entry) then
  begin
    try
      repeat
        if (Entry.Name <> '.') and (Entry.Name <> '..') then
        begin
          Child := Path + '\' + Entry.Name;
          if (Entry.Attributes and FILE_ATTRIBUTE_DIRECTORY <> 0) and
             (Entry.Attributes and $400 = 0) then
            RemoveProgramTree(Child)
          else
          begin
            if Entry.Attributes and FILE_ATTRIBUTE_DIRECTORY <> 0 then
              Removed := RemoveDir(Child)
            else
            begin
              RemoveOwnedFile(Child);
              Removed := True;
            end;
            if not Removed and not UninstallHasUnscheduledFiles then
            begin
              if not MoveFileExForUninstall(Child, 0, 4) then
                RaiseException('Cannot schedule removal of ' + Child + ': ' + SysErrorMessage(DLLGetLastError));
              Log('Removal pending reboot: ' + Child);
              UninstallRestartRequired := True;
            end;
          end;
        end;
      until not FindNext(Entry);
    finally
      FindClose(Entry);
    end;
  end;
  if DirExists(Path) and not RemoveDir(Path) and not UninstallHasUnscheduledFiles then
  begin
    if not MoveFileExForUninstall(Path, 0, 4) then
      RaiseException('Cannot schedule removal of ' + Path + ': ' + SysErrorMessage(DLLGetLastError));
    Log('Removal pending reboot: ' + Path);
    UninstallRestartRequired := True;
  end;
end;

procedure RemoveOwnedProgramItems;
var
  Root, Child: String;
  Entry: TFindRec;
  OnlyOwnedItems: Boolean;
begin
  if UninstallRootIsLink then exit;
  Root := ExpandConstant('{app}');
  OnlyOwnedItems := True;
  if FindFirst(Root + '\*', Entry) then
  begin
    try
      repeat
        if (Entry.Name <> '.') and (Entry.Name <> '..') then
        begin
          Child := Root + '\' + Entry.Name;
          if (Entry.Attributes and FILE_ATTRIBUTE_DIRECTORY <> 0) and IsInstalledProgramVersion(Child, Entry.Name) then
          begin
            if Entry.Attributes and $400 = 0 then
              RemoveProgramTree(Child)
            else if not RemoveDir(Child) then
              Log('Leaving version directory reparse point: ' + Child);
          end
          else if (Entry.Attributes and FILE_ATTRIBUTE_DIRECTORY = 0) and IsProgramRootFile(Entry.Name) then
            RemoveOwnedFile(Child)
          else
          begin
            OnlyOwnedItems := False;
            Log('Leaving unrelated or unverified install-root item: ' + Child);
          end;
        end;
      until not FindNext(Entry);
    finally
      FindClose(Entry);
    end;
  end;
  if OnlyOwnedItems and DirExists(Root) and not RemoveDir(Root) and not UninstallHasUnscheduledFiles then
  begin
    if not MoveFileExForUninstall(Root, 0, 4) then
      RaiseException('Cannot schedule removal of ' + Root + ': ' + SysErrorMessage(DLLGetLastError));
    UninstallRestartRequired := True;
  end;
end;

function UninstallNeedRestart: Boolean;
begin
  RemoveOwnedProgramItems;
  Result := UninstallRestartRequired;
end;

function ServiceKey: String;
begin
  Result := 'SOFTWARE\Classes\CLSID\{#ServiceClsid}\InprocServer32';
end;

function IsFirstInstall: Boolean;
begin
  Result := not WasInstalled;
end;

function WebView2Installed: Boolean;
var
  Version: String;
begin
  // Evergreen Runtime 的版本號記在 EdgeUpdate 的用戶端登錄裡；全機安裝在 32 位元的登錄區，個人安裝在 HKCU。
  Result := (RegQueryStringValue(HKLM32, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{#WebView2Client}', 'pv', Version) and (Version <> '') and (Version <> '0.0.0.0'))
    or (RegQueryStringValue(HKCU, 'Software\Microsoft\EdgeUpdate\Clients\{#WebView2Client}', 'pv', Version) and (Version <> '') and (Version <> '0.0.0.0'));
end;

// "v1.2.3" or "1.2.3" as one comparable number; False for anything else.
function PackedVersion(S: String; var Value: Int64): Boolean;
var
  I, Part, Parts: Integer;
  Digits: Boolean;
begin
  Result := False;
  Value := 0;
  if (Length(S) > 0) and ((S[1] = 'v') or (S[1] = 'V')) then
    S := Copy(S, 2, Length(S));
  Part := 0;
  Parts := 0;
  Digits := False;
  for I := 1 to Length(S) + 1 do
  begin
    if (I > Length(S)) or (S[I] = '.') then
    begin
      if not Digits then exit;
      Value := Value * 100000 + Part;
      Parts := Parts + 1;
      Part := 0;
      Digits := False;
    end
    else if (S[I] >= '0') and (S[I] <= '9') and (Part < 10000) then
    begin
      Part := Part * 10 + Ord(S[I]) - Ord('0');
      Digits := True;
    end
    else
      exit;
  end;
  Result := Parts = 3;
end;

// The version the registered input method belongs to: its version folder, else the apps list.
function InstalledVersion: String;
var
  DllPath, Folder: String;
begin
  Result := '';
  if RegQueryStringValue(HKLM64, ServiceKey, '', DllPath) then
  begin
    Folder := ExtractFileName(ExtractFileDir(DllPath));
    if IsProgramVersion(Folder) then
    begin
      Result := Copy(Folder, 2, Length(Folder));
      exit;
    end;
  end;
  RegQueryStringValue(HKLM64, 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{D8B8670C-C282-48DE-8673-AFC4631934BA}_is1',
    'DisplayVersion', Result);
end;

function InitializeSetup: Boolean;
var
  Installed: String;
  InstalledPacked, OwnPacked: Int64;
begin
  // 安裝程式不會把較新的版本換回舊版；與其讓覆裝在中途失敗或看似成功，先說清楚怎麼退回。
  Installed := InstalledVersion;
  if PackedVersion(Installed, InstalledPacked) and PackedVersion('{#AppVersion}', OwnPacked) and
     (InstalledPacked > OwnPacked) then
  begin
    Log('A newer Tingzi ' + Installed + ' is installed; this setup ({#AppVersion}) does not downgrade it.');
    if not WizardSilent then
      MsgBox('這台電腦已經裝了較新的聽字 ' + Installed + '，這個安裝程式是 {#AppVersion}，不會把它換回舊版。' + #13#10#13#10 +
        '如果要改用 {#AppVersion}：先到「設定 → 應用程式 → 已安裝的應用程式」解除安裝聽字，詢問是否刪除個人資料時選「否」，再執行這個安裝程式。偏好、詞表、學習資料與模型都會保留。',
        mbInformation, MB_OK);
    Result := False;
    exit;
  end;
  WasInstalled := RegKeyExists(HKLM64, ServiceKey);
  if (not WasInstalled) and RegKeyExists(HKLM32, ServiceKey) then
  begin
    // 與 InstallTingzi.cmd 的結束碼 9 同一種情況：只有 32 位元的註冊，無法判斷是哪一份安裝。
    MsgBox('這台電腦上有一份不完整的聽字註冊（只有 32 位元）。請先用舊版的 RemoveTingzi.cmd 移除，再執行這個安裝程式。', mbError, MB_OK);
    Result := False;
    exit;
  end;
  Result := True;
end;

function OnDownloadProgress(const Url, FileName: String; const Progress, ProgressMax: Int64): Boolean;
begin
  Result := True;
end;

procedure InitializeWizard;
begin
  DownloadPage := CreateDownloadPage('下載 WebView2 Runtime', '語音浮窗需要 Microsoft Edge WebView2 Runtime。', @OnDownloadProgress);
  if not WizardSilent then
    InstallProgressPage := CreateOutputMarqueeProgressPage('正在安裝聽字', '安裝完成前，請不要關閉這個視窗。');
end;

// 子程序沒有回報百分比，這裡只在實際換步驟時更新文字。
procedure ReportInstallStage(const Stage: String);
begin
  if not WizardSilent then
    InstallProgressPage.SetText(Stage, '');
end;

procedure ShowInstallProgress(const Stage: String);
begin
  if not WizardSilent then
  begin
    ReportInstallStage(Stage);
    InstallProgressPage.Show;
    InstallProgressPage.Animate;
  end;
end;

procedure HideInstallProgress;
begin
  if not WizardSilent then
    InstallProgressPage.Hide;
end;

function InstallWebView2: Boolean;
var
  Code: Integer;
begin
  Result := False;
  DownloadPage.Clear;
  // 微軟官方的常青版啟動程式，會再下載並安裝適合這台電腦的 Runtime。
  DownloadPage.Add('https://go.microsoft.com/fwlink/p/?LinkId=2124703', 'MicrosoftEdgeWebview2Setup.exe', '');
  DownloadPage.Show;
  try
    try
      DownloadPage.Download;
      Result := Exec(ExpandConstant('{tmp}\MicrosoftEdgeWebview2Setup.exe'), '/silent /install', '', SW_SHOW, ewWaitUntilTerminated, Code) and (Code = 0);
    except
      if not DownloadPage.AbortedByUser then
        Log(GetExceptionMessage);
    end;
  finally
    DownloadPage.Hide;
  end;
end;

// 沒有 WebView2 Runtime 時直接從微軟下載安裝，不另外詢問：語音浮窗和設定視窗少了它開不起來。
// 有畫面時顯示下載進度；無人值守安裝（/VERYSILENT）在 PrepareToInstall 裡安靜地下載。
// 下載失敗不擋安裝，注音照常可用。
function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = wpReady) and (not WizardSilent) and (not WebView2Installed) then
  begin
    if not InstallWebView2 then
      MsgBox('WebView2 Runtime 沒有裝好，可能是網路無法連到微軟。聽字會繼續安裝，注音可以照常使用；語音浮窗需要它，之後可以到 https://developer.microsoft.com/microsoft-edge/webview2/ 下載「Evergreen Bootstrapper」再裝一次。', mbInformation, MB_OK);
  end;
end;

procedure InstallWebView2Quietly;
var
  Code: Integer;
begin
  if WebView2Installed then
    exit;
  try
    DownloadTemporaryFile('https://go.microsoft.com/fwlink/p/?LinkId=2124703', 'MicrosoftEdgeWebview2Setup.exe', '', nil);
    if Exec(ExpandConstant('{tmp}\MicrosoftEdgeWebview2Setup.exe'), '/silent /install', '', SW_HIDE, ewWaitUntilTerminated, Code) then
      Log('WebView2 Runtime setup exit code ' + IntToStr(Code))
    else
      Log('WebView2 Runtime setup could not start.');
  except
    Log('WebView2 Runtime download failed: ' + GetExceptionMessage);
  end;
end;

function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo, MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
var
  Action: String;
begin
  if WasInstalled then
    Action := '升級既有的聽字，保留偏好、錄音快捷鍵、詞表、學習資料與已下載的模型'
  else
    Action := '第一次安裝';
  Result := '版本：' + NewLine + Space + '{#AppVersion}（' + Action + '）' + NewLine + NewLine +
            '安裝位置：' + NewLine + Space + ExpandConstant('{app}') + '\v{#AppVersion}' + NewLine + NewLine +
            '會註冊的輸入法：' + NewLine + Space + '{#AppName}（中文（台灣），按 Win＋空白鍵切換）' + NewLine + NewLine +
            '開始功能表：' + NewLine + Space + '{#AppName} 資料夾，內有「{#AppName}」、「聽字設定」與「語音浮窗」';
  if not WebView2Installed then
    Result := Result + NewLine + NewLine + '注意：' + NewLine + Space + '沒有找到 WebView2 Runtime，按「安裝」時會詢問是否下載。';
end;

function InstallFailure(Code: Integer): String;
begin
  case Code of
    2: Result := '這不是 64 位元的 Windows。';
    4: Result := '安裝內容不完整，或既有的聽字註冊和這個版本對不上。請重新下載安裝程式。';
    5: Result := '無法建立安裝資料夾。';
    6: Result := '程式檔覆裝或初次輸入法註冊失敗，安裝已停止。';
    7: Result := '複製程式檔失敗，沒有註冊輸入法。';
    8: Result := '升級未完成；已還原這次覆裝所變更的程式檔與登錄值。';
    11: Result := '升級未完成，而且無法完整還原。請勿繼續啟動新版；請保留安裝記錄，以及版本目錄中的 .tingzi-upgrade-* 資料夾（含 recovery.txt 與備份），供後續修復。';
    9: Result := '另一個聽字安裝正在進行，或只有 32 位元的註冊。';
    10: Result := '讀寫安裝資料夾時出錯。';
  else
    Result := '安裝腳本回報錯誤。';
  end;
  Result := Result + '（代碼 ' + IntToStr(Code) + '）';
end;

procedure LogFile(const Path: String);
var
  Lines: TArrayOfString;
  I: Integer;
begin
  if LoadStringsFromFile(Path, Lines) then
    for I := 0 to GetArrayLength(Lines) - 1 do
      Log('  ' + Lines[I]);
end;

// 放進 PowerShell 單引號字串裡的路徑：路徑裡的單引號要寫兩次。
function PowerShellQuoted(Value: String): String;
begin
  StringChangeEx(Value, '''', '''''', True);
  Result := '''' + Value + '''';
end;

// Only the floating window for the registered installation and current login session.
// A side-by-side preview may have exactly the same executable name.
function RegisteredFloat: String;
var
  DllPath, Parent, Root: String;
begin
  Result := '';
  if not RegQueryStringValue(HKLM64, ServiceKey, '', DllPath) then exit;
  if CompareText(ExtractFileName(DllPath), 'TingziTextService64.dll') <> 0 then exit;
  Parent := ExtractFileDir(DllPath);
  Root := ExpandConstant('{commonpf64}\Tingzi');
  if (CompareText(Parent, Root) <> 0) and not
     ((CompareText(ExtractFileDir(Parent), Root) = 0) and IsProgramVersion(ExtractFileName(Parent))) then exit;
  Result := Parent + '\TingziFloat\TingziFloat.exe';
end;

function LaunchPathAttributes(Name: String): Cardinal;
  external 'GetFileAttributesW@kernel32.dll stdcall';

function OpenVoiceBusyMarker(Access: Cardinal; Inherit: Integer; Name: String): Cardinal;
  external 'OpenEventW@kernel32.dll stdcall';

function CloseVoiceBusyMarker(Handle: Cardinal): Integer;
  external 'CloseHandle@kernel32.dll stdcall';

// 語音程式錄音或辨識時會持有這個名稱（見 app/src-tauri/src/main.rs 的 BUSY_MARKER）。
function VoiceBusy: Boolean;
var
  Marker: Cardinal;
begin
  // SYNCHRONIZE is enough to see that the marker exists.
  Marker := OpenVoiceBusyMarker($00100000, 0, 'Local\TingziVoiceBusyV1');
  Result := Marker <> 0;
  if Result then CloseVoiceBusyMarker(Marker);
end;

// 不在錄音或辨識途中結束語音程式。互動安裝讓使用者先完成這次語音；
// 靜默安裝（自動更新）最多等 15 分鐘，涵蓋最長 10 分鐘的錄音與之後的辨識；
// 時間到仍在忙就放棄這次更新、不變更已安裝程式，不會切斷正在進行的錄音。
function WaitForVoiceIdle: Boolean;
var
  Waited: Integer;
begin
  Result := True;
  Waited := 0;
  if VoiceBusy then
    Log('The voice program is recording or recognising; waiting before stopping it.')
  else
    Log('The voice program is not recording or recognising.');
  while VoiceBusy do
  begin
    if WizardSilent then
    begin
      if Waited >= 900 then
      begin
        Log('The voice program was still recording or recognising after 900 seconds; leaving it running and skipping this update.');
        Result := False;
        exit;
      end;
      Sleep(1000);
      Waited := Waited + 1;
    end
    else if MsgBox('聽字正在錄音或辨識。請先完成或取消這次語音，再按「重試」繼續安裝；按「取消」則不變更已安裝的程式。',
                   mbInformation, MB_RETRYCANCEL) <> IDRETRY then
    begin
      Log('Setup was cancelled while the voice program was recording or recognising.');
      Result := False;
      exit;
    end;
  end;
  if Waited > 0 then
    Log('The voice program finished after ' + IntToStr(Waited) + ' seconds of waiting.');
end;

function KnownLegacyFloat(const Image: String): Boolean;
var
  Directory, Root, Version: String;
begin
  Root := ExpandConstant('{app}');
  Directory := ExtractFileDir(ExtractFileDir(Image));
  // A fixed launcher with no build record is corruption/a partial install,
  // not proof of legacy. Never downgrade the ownership check in that case.
  Result := False;
  if FileExists(Root + '\TingziLauncher.exe') then exit;
  if CompareText(Directory, Root) = 0 then
  begin
    Result := True;
    exit;
  end;
  if CompareText(ExtractFileDir(Directory), Root) <> 0 then exit;
  Version := Lowercase(ExtractFileName(Directory));
  Result := Pos('|' + Version + '|',
    '|v0.6.0|v0.6.1|v0.6.2|v0.6.3|v0.6.4|v0.6.5|v0.6.6|v0.7.0|v0.7.1|' +
    'v0.7.2|v0.7.3|v0.7.4|v0.7.5|v0.7.6|v0.7.7|v0.8.0|v0.9.0|v0.10.0|v0.11.0|v0.12.0|v0.12.1|v0.13.0|v{#AppVersion}|') > 0;
end;

function StopRegisteredFloat(const Image: String): Integer;
var
  Code: Integer;
  Script: String;
begin
  Result := 0;
  if (Image = '') or not FileExists(Image) then exit;
  Code := 75;
  if (LaunchPathAttributes(ExpandConstant('{app}')) and $400 <> 0) or
     (LaunchPathAttributes(ExtractFileDir(ExtractFileDir(Image))) and $400 <> 0) or
     (LaunchPathAttributes(ExtractFileDir(Image)) and $400 <> 0) or
     (LaunchPathAttributes(Image) and $400 <> 0) then
  begin
    Result := 75;
    exit;
  end;
  if FileExists(ExtractFileDir(ExtractFileDir(Image)) + '\voice-build.txt') then
  begin
    // A manifest-bearing generation can prove its mode. Do not fall back
    // to stopping the same path if it replied as a preview or never replied.
    Result := 75;
    if Exec(ExpandConstant('{app}\TingziLauncher.exe'), '--stop-installed', '',
         SW_HIDE, ewWaitUntilTerminated, Code) and ((Code = 0) or (Code = 71)) then
      Result := Code;
    exit;
  end;
  // Legacy first migration has no read-only pipe or installer manifest.
  if not KnownLegacyFloat(Image) then
  begin
    Result := 75;
    exit;
  end;
  Script := '$session = [Diagnostics.Process]::GetCurrentProcess().SessionId; $stopped = 0; ' +
    'foreach ($p in [Diagnostics.Process]::GetProcessesByName(''TingziFloat'')) { ' +
    'try { if ($p.SessionId -ne $session) { continue }; $held = $p.Handle; ' +
    'if ($p.MainModule.FileName -ine ' + PowerShellQuoted(Image) + ') { continue }; ' +
    'if (!$p.HasExited) { $p.Kill(); if (!$p.WaitForExit(3000)) { exit 75 }; $stopped = 1 } ' +
    '} catch { if (!$p.HasExited) { exit 75 } } finally { $p.Dispose() } }; ' +
    'if ($stopped) { exit 71 } else { exit 0 }';
  if not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -Command "' + Script + '"', '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Code := 75;
  Result := Code;
end;

// Restarts the voice program that was running before this setup, only when the registration
// points at it again and it is byte for byte the program that was stopped.
procedure ResumePriorFloat(const PriorFloat, PriorDigest: String);
var
  ResumeCode: Integer;
begin
  if (PriorDigest <> '') and (CompareText(RegisteredFloat, PriorFloat) = 0) and FileExists(PriorFloat) and
     (CompareText(GetSHA256OfFile(PriorFloat), PriorDigest) = 0) then
  begin
    if ExecAsOriginalUser(PriorFloat, '', '', SW_HIDE, ewNoWait, ResumeCode) then
      Log('Requested the verified previous voice program after rollback.')
    else
      Log('Could not relaunch the previous voice program: ' + IntToStr(ResumeCode));
  end;
end;

// The folder name TingziVersion.exe printed for an upgrade it holds for confirmation.
function ReadHeldUpgrade(const Output: String): String;
var
  Lines: TArrayOfString;
  I: Integer;
  Prefix: String;
begin
  Result := '';
  Prefix := 'Tingzi upgrade awaiting confirmation: ';
  if LoadStringsFromFile(Output, Lines) then
    for I := 0 to GetArrayLength(Lines) - 1 do
      if Pos(Prefix, Lines[I]) = 1 then
        Result := Trim(Copy(Lines[I], Length(Prefix) + 1, Length(Lines[I])));
end;

function FinishHeldUpgrade(const Payload, Action: String): Integer;
var
  Code: Integer;
begin
  if not Exec(Payload + '\TingziVersion.exe', Action + ' "' + HeldUpgrade + '"', Payload,
              SW_HIDE, ewWaitUntilTerminated, Code) then
    Code := -1;
  Result := Code;
  Log('TingziVersion.exe ' + Action + ' ' + HeldUpgrade + ' exit code ' + IntToStr(Result));
end;

// What --verify-setup-startup in voice_launcher.cpp proves did not start: the registration or
// its files are wrong (2, 3), the program could not be created (5) or it ended before it
// identified itself (7). Anything else (a timeout, another user's token, no answer) is unknown.
function KnownStartupFailure(Code: Integer): Boolean;
begin
  Result := (Code = 2) or (Code = 3) or (Code = 5) or (Code = 7);
end;

// 完成程式檔複製與輸入法註冊後，才讓 Inno Setup 登記應用程式清單。
function InstallPayload: String;
var
  Code, StopCode, VerifyCode, RevertCode: Integer;
  Payload, Archive, Output, PriorFloat, PriorDigest, Hold: String;
  Manifest: TArrayOfString;
begin
  Result := '';
  PriorFloat := RegisteredFloat;
  if WasInstalled and (PriorFloat = '') then
  begin
    Result := '既有聽字的安裝路徑無法確認；未停止任何語音程式。';
    exit;
  end;
  ExtractTemporaryFile('payload.zip');
  Archive := ExpandConstant('{tmp}\payload.zip');
  Payload := ExpandConstant('{tmp}\payload');
  Output := ExpandConstant('{tmp}\install-output.txt');
  // 直接用 .NET 解開，不用 Expand-Archive：從 PowerShell 7 開啟安裝程式時，Windows PowerShell 會沿用
  // PowerShell 7 的模組路徑，載入它附的 Microsoft.PowerShell.Archive，結果什麼都沒解開卻回報成功。
  // 所以解開後還要確認安裝腳本真的在。
  if not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
      '-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$ErrorActionPreference = ''Stop''; Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::ExtractToDirectory(' + PowerShellQuoted(Archive) + ', ' + PowerShellQuoted(Payload) + ')"',
      '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) or not FileExists(Payload + '\InstallTingzi.cmd') then
  begin
    Log('Unpacking payload.zip failed (code ' + IntToStr(Code) + ').');
    Result := '無法解開安裝內容（代碼 ' + IntToStr(Code) + '）。請重新下載安裝程式。';
    exit;
  end;
  if not LoadStringsFromFile(Payload + '\voice-build.txt', Manifest) or
     (GetArrayLength(Manifest) <> 4) then
  begin
    Result := '安裝內容缺少語音版本資料。';
    exit;
  end;
  if (Manifest[0] <> '1') or (Length(Manifest[1]) <> 40) or
     ((Manifest[3] <> 'candidate') and (Manifest[3] <> 'release')) or
     not FileExists(Payload + '\TingziLauncher.exe') or
     not FileExists(Payload + '\TingziFloat\TingziFloat.exe') or
     (CompareText(GetSHA256OfFile(Payload + '\TingziFloat\TingziFloat.exe'), Manifest[2]) <> 0) then
  begin
    Result := '無法核對新版語音程式的身份或校驗碼。';
    exit;
  end;
  if not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
      '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + Payload + '\VerifyTingzi.ps1" -Root "' + Payload + '" -FilesOnly',
      '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
  begin
    Result := '安裝內容的組件校驗碼不一致，沒有變更已安裝程式。請重新下載安裝程式。';
    exit;
  end;
  Log('Verified staged component source ' + Manifest[1] + ' (' + Manifest[3] + ')');
  PriorDigest := '';
  if (PriorFloat <> '') and FileExists(PriorFloat) then PriorDigest := GetSHA256OfFile(PriorFloat);
  if not WaitForVoiceIdle then
  begin
    Result := '聽字正在錄音或辨識，沒有變更已安裝程式。';
    exit;
  end;
  // Never replace the file named by the running image before confirming exit.
  StopCode := StopRegisteredFloat(PriorFloat);
  if (StopCode <> 0) and (StopCode <> 71) then
  begin
    Result := '無法確認原安裝的語音程式已停止，沒有變更已安裝程式。';
    exit;
  end;
  FloatWasRunning_ := StopCode = 71;
  // When the voice program was running, keep what the upgrade replaced until the new one starts.
  Hold := '';
  if FloatWasRunning_ and WasInstalled then Hold := ' /hold-upgrade';
  ReportInstallStage('正在複製程式檔並註冊注音輸入法…');
  if not Exec(ExpandConstant('{cmd}'), '/c ""' + Payload + '\InstallTingzi.cmd" /quiet /original-user-shortcuts' + Hold + ' > "' + Output + '" 2>&1"', Payload, SW_HIDE, ewWaitUntilTerminated, Code) then
  begin
    Result := '無法執行安裝腳本。';
    exit;
  end;
  Log('InstallTingzi.cmd exit code ' + IntToStr(Code));
  LogFile(Output);
  if Code <> 0 then
  begin
    Result := InstallFailure(Code);
    if FloatWasRunning_ and (Code <> 11) then ResumePriorFloat(PriorFloat, PriorDigest);
    exit;
  end;
  HeldUpgrade := ReadHeldUpgrade(Output);
  if Hold <> '' then Log('Held upgrade: ' + HeldUpgrade);
  if FloatWasRunning_ then
  begin
    // Check the new voice program as the original, unelevated user before Inno Setup records
    // this version in the apps list. A proven failure puts the previous version back.
    ReportInstallStage('正在確認新版語音程式可以啟動…');
    VerifyCode := -1;
    try
      if not ExecAsOriginalUser(ExpandConstant('{app}\TingziLauncher.exe'), '--verify-setup-startup', '',
           SW_HIDE, ewWaitUntilTerminated, VerifyCode) then
        VerifyCode := -1;
    except
      Log('Original-user verification could not be invoked: ' + GetExceptionMessage);
      VerifyCode := -1;
    end;
    Log('Launcher --verify-setup-startup exit code ' + IntToStr(VerifyCode));
    if VerifyCode = 0 then
    begin
      Log('The launcher verified the installed running voice build under the original, unelevated user.');
      if (HeldUpgrade <> '') and (FinishHeldUpgrade(Payload, 'confirm') <> 0) then
        Log('The verified upgrade stays installed; its recovery folder was not released: ' + HeldUpgrade);
    end
    else if (HeldUpgrade <> '') and KnownStartupFailure(VerifyCode) then
    begin
      Log('The new voice program did not start (launcher code ' + IntToStr(VerifyCode) + '); reverting the held upgrade.');
      ReportInstallStage('新版語音程式無法啟動，正在還原原本的版本…');
      RevertCode := FinishHeldUpgrade(Payload, 'revert');
      if RevertCode = 8 then
      begin
        Log('Automatic rollback completed; the previous version is registered again.');
        ResumePriorFloat(PriorFloat, PriorDigest);
        Result := '新版語音程式無法啟動，已自動還原成原本安裝的版本。偏好、詞表、學習資料與模型都沒有變更。請保留安裝記錄並回報問題。（代碼 ' + IntToStr(VerifyCode) + '）';
      end
      else
      begin
        Log('Automatic rollback did not finish (code ' + IntToStr(RevertCode) + '); keeping ' + HeldUpgrade);
        Result := InstallFailure(11);
      end;
      exit;
    end
    else
    begin
      // A bounded timeout, an inaccessible identity or a child that is still running is not
      // proof that this generation failed. Keep the recovery folder rather than undo it.
      VoiceStartupUnconfirmed := True;
      Log('Voice startup not accepted; launcher code ' + IntToStr(VerifyCode) +
          '. Program files were committed; launch not confirmed and no automatic rollback was attempted.' +
          ' Recovery folder kept: ' + HeldUpgrade);
    end;
  end
  else if HeldUpgrade <> '' then
    FinishHeldUpgrade(Payload, 'confirm');
  ReportInstallStage('正在完成安裝準備…');
end;

// 這裡回傳文字就會停止安裝並顯示原因，不會讓 Inno Setup 繼續登記。
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  if WizardSilent then
    InstallWebView2Quietly;
  ShowInstallProgress('正在解開安裝檔…');
  try
    Result := InstallPayload;
  finally
    HideInstallProgress;
  end;
end;

// 個人資料夾以外，使用者可能換過的本機詞表與語音資料夾設定放在目前使用的版本子目錄裡。
// 保留個人資料時，先把它們複製到個人資料夾，避免隨程式目錄一起刪除。
procedure KeepUninstallFile(const Source, Destination: String);
var
  Target, Digest: String;
begin
  if not FileExists(Source) then exit;
  Target := Destination;
  Digest := Lowercase(GetSHA256OfFile(Source));
  // Keep the first copy at its documented path. Repeated uninstalls are
  // idempotent; different bytes get a separate copy, never an overwrite.
  if FileExists(Target) then
  begin
    if CompareText(GetSHA256OfFile(Target), Digest) = 0 then exit;
    Target := Destination + '.' + Digest;
    if FileExists(Target) then
    begin
      if CompareText(GetSHA256OfFile(Target), Digest) = 0 then exit;
      RaiseException('Preserved file differs from its checksum: ' + Target);
    end;
  end;
  if not ForceDirectories(ExtractFileDir(Target)) or
     not FileCopy(Source, Target, True) then
    RaiseException('Cannot preserve ' + Source + ' in ' + Target);
  if CompareText(GetSHA256OfFile(Target), Digest) <> 0 then
    RaiseException('Cannot verify the preserved copy of ' + Source);
end;

procedure KeepLocalWordLists;
var
  Active, Kept: String;
begin
  Kept := ExpandConstant('{localappdata}\Tingzi\kept-after-uninstall');
  KeepUninstallFile(ExpandConstant('{app}\Tingzi.cin'), Kept + '\legacy-root\Tingzi.cin');
  KeepUninstallFile(ExpandConstant('{app}\phrases.txt'), Kept + '\legacy-root\phrases.txt');
  if not RegQueryStringValue(HKLM64, ServiceKey, '', Active) then
    exit;
  Active := ExtractFileDir(Active);
  KeepUninstallFile(Active + '\Tingzi.cin', Kept + '\Tingzi.cin');
  KeepUninstallFile(Active + '\phrases.txt', Kept + '\phrases.txt');
  KeepUninstallFile(Active + '\TingziFloat\voice-root.txt', Kept + '\voice-root.txt');
end;

// 輸入法登記在整台電腦，但 Windows 只在「把它加進鍵盤清單」的使用者那裡列出。安裝程式以系統管理員身分執行，
// 所以用原本開啟安裝程式的使用者身分把聽字加進他的鍵盤清單；缺少中文（台灣）時 Windows 會一併加入。
// 電腦上的其他使用者第一次開啟語音浮窗時，聽字會替他們做同一件事。
procedure AddToUserKeyboards;
var
  Code: Integer;
begin
  if ExecAsOriginalUser(ExpandConstant('{app}\v{#AppVersion}\TingziKeyboard.exe'), 'enable', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0) then
    Log('Added Tingzi to the keyboards of the user who ran setup.')
  else
  begin
    Log('Could not add Tingzi to the user''s keyboards (code ' + IntToStr(Code) + ').');
    if not WizardSilent then
      MsgBox('聽字已經裝好，但沒能自動加進你的鍵盤清單。請到「設定 → 時間與語言 → 語言與地區」，在「中文（台灣）」的「語言選項」裡按「新增鍵盤」，選「聽字・注音與語音輸入法」。', mbInformation, MB_OK);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if CurStep = ssPostInstall then
  begin
    ShowInstallProgress('正在將聽字加入你的鍵盤清單…');
    try
      AddToUserKeyboards;
      if not ExecAsOriginalUser(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
          '-NoProfile -NonInteractive -File "' + ExpandConstant('{app}\VoiceShortcuts.ps1') + '"',
          '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
        Log('Could not update the launcher shortcuts for the original user: ' + IntToStr(Code));
      if VoiceStartupUnconfirmed and not WizardSilent then
        MsgBox('程式檔已更新，但無法確認新版語音程式已經啟動，所以沒有自動還原。請保留安裝記錄。', mbError, MB_OK);
    finally
      HideInstallProgress;
    end;
  end;
end;


// Inno invokes this after an otherwise successful setup, including silent runs.
// Installation of files is not a passing upgrade when the original voice
// process was expected to restart but the new process did not identify itself.
function GetCustomSetupExitCode: Integer;
begin
  Result := 0;
  if VoiceStartupUnconfirmed then Result := 80;
end;

function TextServiceStillRegistered: Boolean;
var
  Key: String;
begin
  Key := 'SOFTWARE\Classes\CLSID\{#ServiceClsid}\InprocServer32';
  Result := RegKeyExists(HKLM64, Key) or RegKeyExists(HKLM32, Key);
end;

{ Unregisters both text services before any file goes. When either registration is still there afterwards,
  removal stops with every file kept: deleting them would leave a 聽字 keyboard that cannot load, and the
  setup tools needed to repair it would be gone. }
procedure UnregisterBeforeRemoval;
var
  Code: Integer;
begin
  Code := -1;
  if not Exec(ExpandConstant('{cmd}'), '/d /s /c ""' + ExpandConstant('{app}\RemoveTingzi.cmd') + '" /quiet"', '',
              SW_HIDE, ewWaitUntilTerminated, Code) then
    Code := -1;
  Log('Text service removal finished with code ' + IntToStr(Code) + '.');
  if TextServiceStillRegistered then
  begin
    Log('Uninstall stopped: the text service is still registered, so no file was removed.');
    if not UninstallSilent then
      MsgBox('無法取消註冊聽字輸入法（代碼 ' + IntToStr(Code) + '），已停止移除，檔案都保留著。' + #13#10#13#10 +
        '請先切換到其他輸入法、關閉正在使用聽字的程式，再重新移除一次。', mbError, MB_OK);
    Abort;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    DeletePersonalData := False;
    if not UninstallSilent then
      DeletePersonalData := MsgBox('要一併刪除你的個人資料嗎？' + #13#10#13#10 +
        '包括偏好設定、自訂詞、學習資料、辨識紀錄與已下載的語音模型（' + ExpandConstant('{localappdata}\Tingzi') + '）。' + #13#10#13#10 +
        '選「否」會保留這些資料，之後重新安裝可以接著用。', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES;
    if not DeletePersonalData then
    begin
      try
        KeepLocalWordLists;
      except
        Log('Keep-data uninstall stopped before removal: ' + GetExceptionMessage);
        if not UninstallSilent then
          MsgBox('無法保留本機詞表或語音路徑設定；已停止移除。請先備份並核對安裝記錄。', mbError, MB_OK);
        Abort;
      end;
    end;
    if StopRegisteredFloat(RegisteredFloat) = 75 then
      Log('The registered voice program could not be verified as stopped.');
    UnregisterBeforeRemoval;
  end;
  if (CurUninstallStep = usPostUninstall) and DeletePersonalData then
  begin
    DelTree(ExpandConstant('{localappdata}\Tingzi'), True, True, True);
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Tingzi');
  end;
end;
