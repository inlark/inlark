Unicode true
!include "MUI2.nsh"
!include "x64.nsh"

!define PRODUCT "inlark (native preview)"
!define APP_ID "app.inlark.com"
!define START_SHORTCUT "$SMPROGRAMS\${PRODUCT}.lnk"
!define STAGED_SHORTCUT "$SMPROGRAMS\${PRODUCT}.setup.lnk"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\inlark-native"
!define CAPABILITIES_KEY "Software\inlark-native\Capabilities"
!define MAILTO_PROGID "app.inlark.com.NativePreview.Mailto"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "${PRODUCT}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\inlark-native"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
RequestExecutionLevel user
VIProductVersion "${NUMERIC_VERSION}.0"
VIAddVersionKey "ProductName" "${PRODUCT}"
VIAddVersionKey "FileDescription" "inlark native preview installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "inlark contributors"

!define MUI_ICON "${STAGE}\inlark.ico"
!define MUI_UNICON "${STAGE}\inlark.ico"
!insertmacro MUI_PAGE_LICENSE "${STAGE}\licenses\LICENSE"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "This installer requires 64-bit Windows."
    Abort
  ${EndIf}
FunctionEnd

Function SetShortcutAppId
  ; Register the Start menu shortcut for the same WinRT toast identity as the app.
  ; Load the staged .lnk through IPersistFile and update its IPropertyStore.
  System::Call 'ole32::CoInitialize(p 0)i.r0'
  ${IfThen} $0 < 0 ${|} Return ${|}

  System::Call 'ole32::CoCreateInstance(g "{00021401-0000-0000-C000-000000000046}", p 0, i 1, g "{0000010B-0000-0000-C000-000000000046}", *p.r1)i.r0'
  ${IfThen} $0 < 0 ${|} Goto uninitialize ${|}
  System::Call '$1->5(w "${STAGED_SHORTCUT}", i 0)i.r0' ; IPersistFile::Load
  ${IfThen} $0 < 0 ${|} Goto releaseLink ${|}
  System::Call '$1->0(g "{886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99}", *p.r2)i.r0' ; QueryInterface
  ${IfThen} $0 < 0 ${|} Goto releaseLink ${|}
  System::Call 'shlwapi::SHStrDupW(w "${APP_ID}", *p.r3)i.r0'
  ${IfThen} $0 < 0 ${|} Goto releaseStore ${|}

  ; PKEY_AppUserModel_ID and a PROPVARIANT containing a VT_LPWSTR.
  System::Call '*(&g16 "{9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}", i 5)p.r4'
  System::Call '*(i 31, i 0, p r3, p 0)p.r5'
  System::Call '$2->6(p r4, p r5)i.r0' ; IPropertyStore::SetValue
  System::Free $5
  System::Free $4
  System::Call 'ole32::CoTaskMemFree(p r3)'
  ${IfThen} $0 < 0 ${|} Goto releaseStore ${|}
  System::Call '$2->7()i.r0' ; IPropertyStore::Commit
  ${IfThen} $0 < 0 ${|} Goto releaseStore ${|}
  System::Call '$1->6(w "${STAGED_SHORTCUT}", i 1)i.r0' ; IPersistFile::Save

releaseStore:
  System::Call '$2->2()'
releaseLink:
  System::Call '$1->2()'
uninitialize:
  System::Call 'ole32::CoUninitialize()'
FunctionEnd

Section "Install"
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  File "${STAGE}\inlark.exe"
  File "${STAGE}\inlark.ico"
  SetOutPath "$INSTDIR\licenses"
  File "${STAGE}\licenses\*"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${PRODUCT}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\inlark.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '$\"$INSTDIR\uninstall.exe$\"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  WriteRegStr HKCU "Software\Classes\${MAILTO_PROGID}" "" "inlark mailto link"
  WriteRegStr HKCU "Software\Classes\${MAILTO_PROGID}" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\${MAILTO_PROGID}\DefaultIcon" "" "$INSTDIR\inlark.ico"
  WriteRegStr HKCU "Software\Classes\${MAILTO_PROGID}\shell\open\command" "" '$\"$INSTDIR\inlark.exe$\" $\"%1$\"'
  WriteRegStr HKCU "${CAPABILITIES_KEY}" "ApplicationName" "${PRODUCT}"
  WriteRegStr HKCU "${CAPABILITIES_KEY}" "ApplicationDescription" "A considered home for your email"
  WriteRegStr HKCU "${CAPABILITIES_KEY}" "ApplicationIcon" "$INSTDIR\inlark.ico"
  WriteRegStr HKCU "${CAPABILITIES_KEY}\URLAssociations" "mailto" "${MAILTO_PROGID}"
  WriteRegStr HKCU "Software\RegisteredApplications" "${PRODUCT}" "${CAPABILITIES_KEY}"

  ClearErrors
  CreateShortcut "${STAGED_SHORTCUT}" "$INSTDIR\inlark.exe" "" "$INSTDIR\inlark.ico"
  ${IfNot} ${Errors}
    Call SetShortcutAppId
    ${If} $0 >= 0
      ; MOVEFILE_REPLACE_EXISTING preserves the previous shortcut until setup completes.
      System::Call 'kernel32::MoveFileExW(w "${STAGED_SHORTCUT}", w "${START_SHORTCUT}", i 1)i.r0'
      ${IfThen} $0 <> 0 ${|} Goto shortcutReady ${|}
    ${EndIf}
  ${EndIf}
  Delete "${STAGED_SHORTCUT}"
  MessageBox MB_OK|MB_ICONSTOP "Setup could not register the inlark Start menu shortcut for notifications." /SD IDOK
  SetErrorLevel 1
  Abort
shortcutReady:
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  ReadRegStr $0 HKCU "${RUN_KEY}" "${APP_ID}"
  ${If} $0 == '$\"$INSTDIR\inlark.exe$\" --autostart'
    DeleteRegValue HKCU "${RUN_KEY}" "${APP_ID}"
  ${EndIf}
  Delete "${START_SHORTCUT}"
  Delete "${STAGED_SHORTCUT}"
  Delete "$INSTDIR\inlark.exe"
  Delete "$INSTDIR\inlark.ico"
  Delete "$INSTDIR\licenses\LICENSE"
  Delete "$INSTDIR\licenses\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\licenses\electron-THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\licenses\authfill-GPL-3.0.txt"
  Delete "$INSTDIR\licenses\icons-LICENSE.md"
  Delete "$INSTDIR\licenses\blitz-LICENSE*"
  Delete "$INSTDIR\licenses\parley-LICENSE*"
  Delete "$INSTDIR\licenses\xattr-LICENSE*"
  Delete "$INSTDIR\licenses\openssl-LICENSE.txt"
  RMDir "$INSTDIR\licenses"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "Software\Classes\${MAILTO_PROGID}"
  DeleteRegKey HKCU "${CAPABILITIES_KEY}"
  DeleteRegKey /ifempty HKCU "Software\inlark-native"
  DeleteRegValue HKCU "Software\RegisteredApplications" "${PRODUCT}"
SectionEnd
