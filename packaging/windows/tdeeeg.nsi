; tdeeeg NSIS installer (per-user install, no admin required).
; Invoked by packaging/package.ps1:
;   makensis /DAPP_VERSION=x.y.z /DSRC_DIR=<stage> /DOUT_FILE=<setup.exe> /DICON_FILE=<icon.ico> tdeeeg.nsi
;
; Installed layout matches the portable build:
;   $INSTDIR\tdeeeg.exe + FFmpeg runtime DLLs + $INSTDIR\assets\ (runtime resources) + $INSTDIR\bin\*
; The install directory is user-selectable (directory page) and can also be passed to a
; silent install as /D=<dir> (must be the last parameter, unquoted).
; The uninstaller only removes the install directory; %APPDATA%\tdeeeg (TDLib data
; and settings) is left alone on purpose.
;
; Keep this file ASCII-only: makensis rejects BOM-less UTF-8 sources with non-ASCII text
; ("Bad text encoding"). Localized UI text comes from MUI's language files below.

Unicode true

!ifndef APP_VERSION
  !define APP_VERSION "0.3.0-rc3"
!endif
; VIProductVersion 只接受四段数字；预发布后缀（-rc3）由 package.ps1 去掉后经 APP_VERSION_NUMERIC 传入。
!ifndef APP_VERSION_NUMERIC
  !define APP_VERSION_NUMERIC "0.3.0.0"
!endif
!ifndef SRC_DIR
  !error "SRC_DIR is not defined; pass /DSRC_DIR=<stage>"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "tdeeeg-setup.exe"
!endif
!ifndef ICON_FILE
  !define ICON_FILE "assets\app\icon.ico"
!endif

!define APP_NAME "tdeeeg"
!define APP_EXE "tdeeeg.exe"
!define APP_ID "tdeeeg"
!define APP_PUBLISHER "CatMoeCircle"
!define APP_URL "https://github.com/CatMoeCircle/tdeeeg"

!include "MUI2.nsh"
!include "FileFunc.nsh"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_ID}"
InstallDirRegKey HKCU "Software\${APP_ID}" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma

VIProductVersion "${APP_VERSION_NUMERIC}"
VIAddVersionKey /LANG=2052 "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=2052 "FileDescription" "${APP_NAME} installer"
VIAddVersionKey /LANG=2052 "FileVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=2052 "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=2052 "LegalCopyright" ""

!define MUI_ABORTWARNING
!define MUI_ICON "${ICON_FILE}"
!define MUI_UNICON "${ICON_FILE}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Start ${APP_NAME}"
!define MUI_FINISHPAGE_LINK "Project homepage"
!define MUI_FINISHPAGE_LINK_LOCATION "${APP_URL}"

!insertmacro MUI_PAGE_WELCOME

; Install directory is user-selectable. Default lives under %LOCALAPPDATA% because the
; installer runs as the current user; a custom folder on any drive works as long as it is
; writable (ValidateDir checks that before the file copy starts).
; MUI page settings must sit immediately before the page macro they belong to, otherwise
; the preceding page consumes them.
!define MUI_DIRECTORYPAGE_TEXT_TOP "Choose where tdeeeg is installed. This is a per-user install (no administrator prompt), so pick a folder you can write to - for example $LOCALAPPDATA\Programs\tdeeeg or a folder on another drive."
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE ValidateDir
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

; Rejects paths the current user cannot write (Program Files, another user's profile, ...)
; instead of failing halfway through the copy. Silent installs /D=<dir> skip the page but
; still get a clear error from the file copy if the folder is not writable.
Function ValidateDir
  ClearErrors
  CreateDirectory "$INSTDIR"
  IfErrors create_failed
  FileOpen $0 "$INSTDIR\.tdeeeg-write-test" w
  IfErrors write_failed
  FileClose $0
  Delete "$INSTDIR\.tdeeeg-write-test"
  Return

  create_failed:
    MessageBox MB_ICONSTOP|MB_OK "Cannot create the install directory:$\r$\n$INSTDIR$\r$\n$\r$\nPick a folder you have write access to, for example $LOCALAPPDATA\Programs\tdeeeg."
    Abort

  write_failed:
    MessageBox MB_ICONSTOP|MB_OK "No write permission for:$\r$\n$INSTDIR$\r$\n$\r$\nThis installer runs without administrator rights. Pick a writable folder, for example $LOCALAPPDATA\Programs\tdeeeg."
    Abort
FunctionEnd

Section "Install"
  SetOutPath "$INSTDIR"
  File "${SRC_DIR}\${APP_EXE}"
  File "${SRC_DIR}\*.dll"
  File "${SRC_DIR}\README.txt"
  File /r "${SRC_DIR}\assets"
  File /r "${SRC_DIR}\bin"

  CreateDirectory "$SMPROGRAMS\${APP_ID}"
  CreateShortcut "$SMPROGRAMS\${APP_ID}\tdeeeg.lnk" "$INSTDIR\${APP_EXE}"
  CreateShortcut "$DESKTOP\tdeeeg.lnk" "$INSTDIR\${APP_EXE}"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  ; Start Menu entry so "卸载" is discoverable without digging into the install folder
  ; or Settings > Apps. Kept ASCII (makensis rejects BOM-less non-ASCII sources).
  CreateShortcut "$SMPROGRAMS\${APP_ID}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "Software\${APP_ID}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "EstimatedSize" $0
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\${APP_ID}\tdeeeg.lnk"
  Delete "$SMPROGRAMS\${APP_ID}\Uninstall ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_ID}"
  Delete "$DESKTOP\tdeeeg.lnk"

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\*.dll"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir /r "$INSTDIR\assets"
  RMDir /r "$INSTDIR\bin"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"
  DeleteRegKey HKCU "Software\${APP_ID}"
SectionEnd
