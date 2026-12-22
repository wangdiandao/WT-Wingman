; WT-Wingman Windows Installer Script (NSIS 3.x / MUI2)
; Locked Windows packaging format for WT-Wingman desktop releases.
;
; Expected defines passed via makensis:
;   /DVERSION=0.1.0
;   /DARCH=x64
;   /DSTAGING_DIR=path\to\staging
;   /DOUTFILE=path\to\WT-Wingman-0.1.0-windows-x64-setup.exe
;   /DICON_FILE=path\to\logo.ico
;   /DLICENSE_FILE=path\to\LICENSE

Unicode true
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "x64.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !define VERSION "0.1.0"
!endif
!ifndef ARCH
  !define ARCH "x64"
!endif
!ifndef STAGING_DIR
  !error "STAGING_DIR must be defined (e.g. /DSTAGING_DIR=target\nsis\staging-x64)"
!endif
!ifndef OUTFILE
  !define OUTFILE "WT-Wingman-${VERSION}-windows-${ARCH}-setup.exe"
!endif
!ifndef ICON_FILE
  !define ICON_FILE "..\..\..\assets\logo.ico"
!endif
!ifndef LICENSE_FILE
  !define LICENSE_FILE "..\..\..\LICENSE"
!endif

!define APP_NAME "WT-Wingman"
!define APP_EXE "wt-wingman.exe"
!define PUBLISHER "WT-Wingman Contributors"
!define REPO_URL "https://github.com/wangdiandao/WT-Wingman"
!define UNINSTALL_REG_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define INSTALL_REG_KEY "Software\${APP_NAME}"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${APP_NAME}"
; Note: Do NOT use `InstallDirRegKey` here. NSIS stubs are 32-bit and evaluate `InstallDirRegKey`
; before `.onInit` runs `SetRegView 64`, which would only inspect `WOW6432Node` and miss custom
; 64-bit install paths. `.onInit` reads the 64-bit `InstallDir` value explicitly after `SetRegView 64`.
RequestExecutionLevel admin
ShowInstDetails show
ShowUnInstDetails show

; Modern UI configuration
!define MUI_ABORTWARNING
!define MUI_ICON "${ICON_FILE}"
!define MUI_UNICON "${ICON_FILE}"
; The installer runs elevated; launch WT-Wingman through Explorer so it starts with the
; signed-in user's normal (non-administrator) token.
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchAppAsUser
!define MUI_FINISHPAGE_RUN_TEXT "$(LAUNCH_APP)"
!define MUI_LANGDLL_REGISTRY_ROOT "HKLM"
!define MUI_LANGDLL_REGISTRY_KEY "${INSTALL_REG_KEY}"
!define MUI_LANGDLL_REGISTRY_VALUENAME "InstallerLanguage"

; Installer pages
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${LICENSE_FILE}"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

; Uninstaller pages
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

; Languages (Simplified Chinese & English)
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_RESERVEFILE_LANGDLL

; Installer / Uninstaller metadata (defined after MUI_LANGUAGE so LANG_ENGLISH is loaded)
VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "CompanyName" "${PUBLISHER}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileDescription" "${APP_NAME} Windows Installer"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "LegalCopyright" "GPL-3.0-or-later"

; Localized strings
LangString SEC_CORE_NAME ${LANG_SIMPCHINESE} "WT-Wingman 核心程序（必需）"
LangString SEC_CORE_NAME ${LANG_ENGLISH} "WT-Wingman Core Application (Required)"
LangString SEC_CORE_DESC ${LANG_SIMPCHINESE} "安装 WT-Wingman 桌面客户端与许可协议声明。"
LangString SEC_CORE_DESC ${LANG_ENGLISH} "Install the WT-Wingman desktop application and license notices."

LangString SEC_DESKTOP_NAME ${LANG_SIMPCHINESE} "创建桌面快捷方式"
LangString SEC_DESKTOP_NAME ${LANG_ENGLISH} "Create Desktop Shortcut"
LangString SEC_DESKTOP_DESC ${LANG_SIMPCHINESE} "在桌面创建 WT-Wingman 启动快捷方式。"
LangString SEC_DESKTOP_DESC ${LANG_ENGLISH} "Create a WT-Wingman shortcut on the Desktop."

LangString LAUNCH_APP ${LANG_SIMPCHINESE} "安装完成后启动 WT-Wingman"
LangString LAUNCH_APP ${LANG_ENGLISH} "Launch WT-Wingman after installation"

LangString ERR_64BIT_ONLY ${LANG_SIMPCHINESE} "WT-Wingman 仅支持 64 位 Windows 系统。"
LangString ERR_64BIT_ONLY ${LANG_ENGLISH} "WT-Wingman requires a 64-bit version of Windows."

Var AppWasRunning
Var ShouldRelaunchSilent
Var CommitPhaseStarted
Var InstallFailedFile

LangString MSG_STOPPING_APP ${LANG_SIMPCHINESE} "正在停止正在运行的 WT-Wingman 进程…"
LangString MSG_STOPPING_APP ${LANG_ENGLISH} "Stopping running WT-Wingman processes..."

LangString ERR_INSTALL_FILE_FAILED ${LANG_SIMPCHINESE} "无法写入文件 $InstallFailedFile，升级已中止并保留原有程序文件。请检查磁盘可用空间或关闭占用进程后重试。"
LangString ERR_INSTALL_FILE_FAILED ${LANG_ENGLISH} "Failed to write $InstallFailedFile. The upgrade was aborted and existing application files were preserved. Check available disk space or close locking processes and try again."

Function .onInit
  ${If} ${RunningX64}
    SetRegView 64
  ${Else}
    MessageBox MB_OK|MB_ICONSTOP "$(ERR_64BIT_ONLY)"
    Abort
  ${EndIf}

  StrCpy $AppWasRunning "0"
  StrCpy $ShouldRelaunchSilent "0"
  StrCpy $CommitPhaseStarted "0"
  StrCpy $InstallFailedFile ""

  ; Restore the previous 64-bit installation directory unless `/D=` was explicitly passed.
  ClearErrors
  ${GetOptions} $CMDLINE "/D=" $R2
  ${If} ${Errors}
    ReadRegStr $R3 HKLM "${INSTALL_REG_KEY}" "InstallDir"
    ${If} $R3 != ""
      StrCpy $INSTDIR $R3
    ${EndIf}
  ${EndIf}
  ClearErrors

  ; Check /WT_WINGMAN_LAUNCH=1 flag passed by the in-app updater for post-upgrade launch.
  ${GetParameters} $R0
  ${GetOptions} $R0 "/WT_WINGMAN_LAUNCH=" $R1
  ${If} $R1 == "1"
    StrCpy $ShouldRelaunchSilent "1"
  ${EndIf}

  ${IfNot} ${Silent}
    !insertmacro MUI_LANGDLL_DISPLAY
  ${EndIf}
FunctionEnd

Function un.onInit
  ${If} ${RunningX64}
    SetRegView 64
  ${EndIf}
  !insertmacro MUI_UNGETLANGUAGE
FunctionEnd

Function LaunchAppAsUser
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\${APP_EXE}"'
FunctionEnd

Function StopRunningInstances
  Push $R1
  DetailPrint "$(MSG_STOPPING_APP)"

  ; Record whether wt-wingman.exe was running before stopping it so an aborted upgrade can
  ; relaunch the restored previous application cleanly.
  nsExec::ExecToStack 'cmd /C tasklist /FI "IMAGENAME eq ${APP_EXE}" /NH | findstr /I /C:"${APP_EXE}"'
  Pop $0
  Pop $1
  ${If} $0 == 0
    StrCpy $AppWasRunning "1"
  ${EndIf}

  ; Stop wt-wingman.exe gracefully first and wait up to 4s (8 x 500ms) so in-app updates
  ; flush config/ledger state cleanly. Avoid `/T` so an elevated installer launched from
  ; wt-wingman.exe cannot be terminated via process-tree inheritance.
  nsExec::ExecToStack 'taskkill /IM "${APP_EXE}"'
  Pop $0
  Pop $1
  StrCpy $R1 0
  ${DoWhile} $R1 < 8
    nsExec::ExecToStack 'cmd /C tasklist /FI "IMAGENAME eq ${APP_EXE}" /NH | findstr /I /C:"${APP_EXE}"'
    Pop $0
    Pop $1
    ${If} $0 != 0
      ${ExitDo}
    ${EndIf}
    Sleep 500
    IntOp $R1 $R1 + 1
  ${Loop}
  ${If} $R1 >= 8
    nsExec::ExecToStack 'taskkill /F /IM "${APP_EXE}"'
    Pop $0
    Pop $1
  ${EndIf}

  Sleep 300
  Pop $R1
FunctionEnd

Function un.StopRunningInstances
  nsExec::ExecToStack 'taskkill /IM "${APP_EXE}"'
  Pop $0
  Pop $1
  Sleep 500
  nsExec::ExecToStack 'taskkill /F /IM "${APP_EXE}"'
  Pop $0
  Pop $1
FunctionEnd

; Two-phase transactional file upgrade macros (`.new` staging -> `.old` swap -> bulk cleanup):
;   Phase 1 (`StageFileNew`): extract every file to `<dest>.new` before touching any existing file.
;   Pre-commit (`PrepareCleanOld`): purge any stale `<dest>.old` left by a prior power-lost install
;     while `$CommitPhaseStarted == "0"` so rollback can never restore an older generation's `.old`.
;   Phase 2 (`CommitFileAtomic`): with `$CommitPhaseStarted == "1"`, move existing `<dest>` ->
;     `<dest>.old` and `<dest>.new` -> `<dest>` WITHOUT deleting `<dest>.old`.
;   Phase 3 (`CleanupFileOld`): remove all `<dest>.old` backups only after every file committed.
;   Failure (`RollbackFileAtomic`): called in strict reverse order to delete `.new` files and,
;     only when `$CommitPhaseStarted == "1"`, restore every `.old` backup back to `<dest>`.
!macro StageFileNew TARGET_DIR SRC_FILE DEST_NAME
  SetOutPath "${TARGET_DIR}"
  ClearErrors
  Delete "${TARGET_DIR}\${DEST_NAME}.new"
  ClearErrors
  File "/oname=${DEST_NAME}.new" "${SRC_FILE}"
  ${If} ${Errors}
    Delete "${TARGET_DIR}\${DEST_NAME}.new"
    StrCpy $InstallFailedFile "${DEST_NAME}"
    Goto install_file_failed
  ${EndIf}
!macroend

!macro PrepareCleanOld TARGET_DIR DEST_NAME
  ${If} ${FileExists} "${TARGET_DIR}\${DEST_NAME}.old"
    ClearErrors
    Delete "${TARGET_DIR}\${DEST_NAME}.old"
    ${If} ${Errors}
      StrCpy $InstallFailedFile "${DEST_NAME}.old"
      Goto install_file_failed
    ${EndIf}
  ${EndIf}
!macroend

!macro CommitFileAtomic TARGET_DIR DEST_NAME
  ${If} ${FileExists} "${TARGET_DIR}\${DEST_NAME}"
    ClearErrors
    Rename "${TARGET_DIR}\${DEST_NAME}" "${TARGET_DIR}\${DEST_NAME}.old"
    ${If} ${Errors}
      StrCpy $InstallFailedFile "${DEST_NAME}"
      Goto install_file_failed
    ${EndIf}
  ${EndIf}
  ClearErrors
  Rename "${TARGET_DIR}\${DEST_NAME}.new" "${TARGET_DIR}\${DEST_NAME}"
  ${If} ${Errors}
    StrCpy $InstallFailedFile "${DEST_NAME}"
    Goto install_file_failed
  ${EndIf}
!macroend

!macro CleanupFileOld TARGET_DIR DEST_NAME
  Delete "${TARGET_DIR}\${DEST_NAME}.old"
!macroend

!macro RollbackFileAtomic TARGET_DIR DEST_NAME
  Delete "${TARGET_DIR}\${DEST_NAME}.new"
  ${If} $CommitPhaseStarted == "1"
    ${If} ${FileExists} "${TARGET_DIR}\${DEST_NAME}.old"
      Delete "${TARGET_DIR}\${DEST_NAME}"
      Rename "${TARGET_DIR}\${DEST_NAME}.old" "${TARGET_DIR}\${DEST_NAME}"
    ${EndIf}
  ${EndIf}
!macroend

Section "$(SEC_CORE_NAME)" SecCore
  SectionIn RO

  Call StopRunningInstances

  SetOutPath "$INSTDIR"

  ; Phase 1: Stage all payload files to `.new`
  !insertmacro StageFileNew "$INSTDIR" "${STAGING_DIR}\${APP_EXE}" "${APP_EXE}"
  !insertmacro StageFileNew "$INSTDIR" "${STAGING_DIR}\logo.ico" "logo.ico"
  !insertmacro StageFileNew "$INSTDIR" "${STAGING_DIR}\LICENSE" "LICENSE"
  !insertmacro StageFileNew "$INSTDIR" "${STAGING_DIR}\THIRD-PARTY-LICENSES.txt" "THIRD-PARTY-LICENSES.txt"

  ; Pre-commit: Clean any leftover `.old` files
  !insertmacro PrepareCleanOld "$INSTDIR" "${APP_EXE}"
  !insertmacro PrepareCleanOld "$INSTDIR" "logo.ico"
  !insertmacro PrepareCleanOld "$INSTDIR" "LICENSE"
  !insertmacro PrepareCleanOld "$INSTDIR" "THIRD-PARTY-LICENSES.txt"

  ; Phase 2: Atomic swap
  StrCpy $CommitPhaseStarted "1"
  !insertmacro CommitFileAtomic "$INSTDIR" "${APP_EXE}"
  !insertmacro CommitFileAtomic "$INSTDIR" "logo.ico"
  !insertmacro CommitFileAtomic "$INSTDIR" "LICENSE"
  !insertmacro CommitFileAtomic "$INSTDIR" "THIRD-PARTY-LICENSES.txt"

  ; Phase 3: Remove `.old` backups
  !insertmacro CleanupFileOld "$INSTDIR" "${APP_EXE}"
  !insertmacro CleanupFileOld "$INSTDIR" "logo.ico"
  !insertmacro CleanupFileOld "$INSTDIR" "LICENSE"
  !insertmacro CleanupFileOld "$INSTDIR" "THIRD-PARTY-LICENSES.txt"

  ; Write uninstaller
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Start Menu shortcuts
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\logo.ico" 0
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\logo.ico" 0

  ; Persist install directory & Add/Remove Programs metadata (64-bit registry view)
  WriteRegStr HKLM "${INSTALL_REG_KEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "URLInfoAbout" "${REPO_URL}"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "DisplayIcon" "$INSTDIR\logo.ico,0"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINSTALL_REG_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_REG_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKLM "${UNINSTALL_REG_KEY}" "EstimatedSize" "$0"

  ; Auto-relaunch when triggered silently with /WT_WINGMAN_LAUNCH=1 by the in-app updater
  ${If} ${Silent}
    ${If} $ShouldRelaunchSilent == "1"
      Call LaunchAppAsUser
    ${EndIf}
  ${EndIf}
  Goto sec_core_done

install_file_failed:
  ; Reverse-order transactional rollback
  !insertmacro RollbackFileAtomic "$INSTDIR" "THIRD-PARTY-LICENSES.txt"
  !insertmacro RollbackFileAtomic "$INSTDIR" "LICENSE"
  !insertmacro RollbackFileAtomic "$INSTDIR" "logo.ico"
  !insertmacro RollbackFileAtomic "$INSTDIR" "${APP_EXE}"

  ${IfNot} ${Silent}
    MessageBox MB_OK|MB_ICONSTOP "$(ERR_INSTALL_FILE_FAILED)"
  ${ElseIf} $ShouldRelaunchSilent == "1"
    MessageBox MB_OK|MB_ICONSTOP "$(ERR_INSTALL_FILE_FAILED)"
  ${EndIf}

  ${If} ${FileExists} "$INSTDIR\${APP_EXE}"
    ${If} $ShouldRelaunchSilent == "1"
    ${OrIf} $AppWasRunning == "1"
      Call LaunchAppAsUser
    ${EndIf}
  ${EndIf}
  Abort

sec_core_done:
SectionEnd

Section "$(SEC_DESKTOP_NAME)" SecDesktop
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\logo.ico" 0
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "$(SEC_CORE_DESC)"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "$(SEC_DESKTOP_DESC)"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  Call un.StopRunningInstances

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\logo.ico"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD-PARTY-LICENSES.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  DeleteRegKey HKLM "${UNINSTALL_REG_KEY}"
  DeleteRegKey HKLM "${INSTALL_REG_KEY}"
SectionEnd
