; Native per-user installer. Compile with NSIS 3 Unicode and /INPUTCHARSET UTF8.
Unicode true
RequestExecutionLevel user
ManifestSupportedOS all
ManifestDPIAware true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"

!ifndef APP_VERSION
  !error "APP_VERSION is required"
!endif
!ifndef APP_EXE
  !error "APP_EXE is required"
!endif
!ifndef APP_ICON
  !error "APP_ICON is required"
!endif
!ifndef FILE_VERSION
  !error "FILE_VERSION is required"
!endif
!ifndef OUTPUT_FILE
  !error "OUTPUT_FILE is required"
!endif

!define APP_NAME "拟物阅读"
!define APP_KEY "Software\NeumoReader"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\拟物阅读"
!define CLASSES "Software\Classes"
!define PROGID "com.masu.neumo-reader.document"
!macro RegisterExtension EXT
  WriteRegStr HKCU "${CLASSES}\.${EXT}\OpenWithProgids" "${PROGID}" ""
  WriteRegStr HKCU "${APP_KEY}\Capabilities\FileAssociations" ".${EXT}" "${PROGID}"
!macroend
!macro UnregisterExtension EXT
  DeleteRegValue HKCU "${CLASSES}\.${EXT}\OpenWithProgids" "${PROGID}"
!macroend
Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUTPUT_FILE}"
InstallDir "$LOCALAPPDATA\${APP_NAME}"
InstallDirRegKey HKCU "${APP_KEY}" "InstallDir"
VIProductVersion "${FILE_VERSION}"
VIAddVersionKey /LANG=2052 "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=2052 "FileDescription" "${APP_NAME} 安装程序"
VIAddVersionKey /LANG=2052 "FileVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=2052 "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=2052 "LegalCopyright" "MA SU · MIT License"
!define MUI_ICON "${APP_ICON}"
!define MUI_UNICON "${APP_ICON}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\neumo-reader.exe"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "此版本需要 Windows 10/11 x64。"
    Abort
  ${EndIf}
  SetShellVarContext current
  SetRegView 64
  ; Reuse the old per-user installation location when present.
  ReadRegStr $0 HKCU "${APP_KEY}" "InstallDir"
  ${If} $0 == ""
    ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "InstallLocation"
  ${EndIf}
  ${If} $0 != ""
    StrCpy $INSTDIR $0
  ${EndIf}
FunctionEnd

Section "${APP_NAME}" SEC_MAIN
  SetShellVarContext current
  SetRegView 64
  SetOutPath "$INSTDIR"
  ; Overwrite program files only; never remove data or roaming configuration.
  File /oname=neumo-reader.exe "${APP_EXE}"
  File "${LICENSE_DIR}\LICENSE"
  File "${LICENSE_DIR}\NOTICE.md"
  File "${LICENSE_DIR}\OFL-STIX.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${APP_KEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "MA SU"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\neumo-reader.exe,0"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '$\"$INSTDIR\uninstall.exe$\"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '$\"$INSTDIR\uninstall.exe$\" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\neumo-reader.exe"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\卸载.lnk" "$INSTDIR\uninstall.exe"

  ; Register Open With choices without replacing extension defaults/UserChoice.
  WriteRegStr HKCU "${CLASSES}\${PROGID}" "" "Markdown / 纯文本文档"
  WriteRegStr HKCU "${CLASSES}\${PROGID}\DefaultIcon" "" "$INSTDIR\neumo-reader.exe,0"
  WriteRegStr HKCU "${CLASSES}\${PROGID}\shell\open\command" "" '$\"$INSTDIR\neumo-reader.exe$\" $\"%1$\"'
  !insertmacro RegisterExtension "md"
  !insertmacro RegisterExtension "markdown"
  !insertmacro RegisterExtension "mdown"
  !insertmacro RegisterExtension "mkd"
  !insertmacro RegisterExtension "txt"
  WriteRegStr HKCU "${APP_KEY}\Capabilities" "ApplicationName" "${APP_NAME}"
  WriteRegStr HKCU "${APP_KEY}\Capabilities" "ApplicationDescription" "Markdown 与纯文本阅读器"
  WriteRegStr HKCU "${APP_KEY}\Capabilities" "ApplicationIcon" "$INSTDIR\neumo-reader.exe,0"
  WriteRegStr HKCU "Software\RegisteredApplications" "NeumoReader" "${APP_KEY}\Capabilities"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Function un.onInit
  SetShellVarContext current
  SetRegView 64
  ReadRegStr $0 HKCU "${APP_KEY}" "InstallDir"
  ${If} $0 == ""
    MessageBox MB_ICONSTOP "未找到本安装的目录记录，已停止卸载。"
    Abort
  ${EndIf}
  GetFullPathName $0 "$0"
  GetFullPathName $1 "$EXEDIR"
  ${If} $0 != $1
    MessageBox MB_ICONSTOP "卸载程序与安装目录记录不一致，已停止卸载。"
    Abort
  ${EndIf}
  StrCpy $INSTDIR $1
FunctionEnd

Section "Uninstall"
  ; un.onInit verifies the full directory before deleting these exact owned files.
  Delete "$INSTDIR\neumo-reader.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\NOTICE.md"
  Delete "$INSTDIR\OFL-STIX.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\卸载.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"
  ReadRegStr $0 HKCU "${CLASSES}\${PROGID}\shell\open\command" ""
  ${If} $0 == '$\"$INSTDIR\neumo-reader.exe$\" $\"%1$\"'
    !insertmacro UnregisterExtension "md"
    !insertmacro UnregisterExtension "markdown"
    !insertmacro UnregisterExtension "mdown"
    !insertmacro UnregisterExtension "mkd"
    !insertmacro UnregisterExtension "txt"
    DeleteRegKey HKCU "${CLASSES}\${PROGID}"
  ${EndIf}
  ReadRegStr $0 HKCU "Software\RegisteredApplications" "NeumoReader"
  ${If} $0 == "${APP_KEY}\Capabilities"
    DeleteRegValue HKCU "Software\RegisteredApplications" "NeumoReader"
  ${EndIf}
  DeleteRegKey HKCU "${APP_KEY}"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  ; %APPDATA%\com.masu.neumo-reader and any portable data are intentionally kept.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
