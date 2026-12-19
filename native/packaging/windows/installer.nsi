; PiChamber Native installer. Per-user (no admin); built by build-installer.ps1 with
;   makensis /DVERSION=x.y.z /DSTAGE=<abs stage dir> /DOUTFILE=<abs installer path> installer.nsi
Unicode true
!include "MUI2.nsh"

!ifndef VERSION
  !error "pass /DVERSION=..."
!endif
!ifndef STAGE
  !error "pass /DSTAGE=..."
!endif
!ifndef OUTFILE
  !error "pass /DOUTFILE=..."
!endif

!define APPNAME "PiChamber Native"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\PiChamberNative"

Name "${APPNAME}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\PiChamber Native"
InstallDirRegKey HKCU "Software\PiChamberNative" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
SetCompressorDictSize 64

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APPNAME}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APPNAME} installer"

!define MUI_ICON "${STAGE}\resources\icons\icon.ico"
!define MUI_UNICON "${STAGE}\resources\icons\icon.ico"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\pichamber-native.exe"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Install"
  ; Remove a previous install first so stale files in node_modules cannot linger.
  RMDir /r "$INSTDIR\resources"
  SetOutPath "$INSTDIR"
  File /r "${STAGE}\*.*"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${APPNAME}.lnk" "$INSTDIR\pichamber-native.exe" "" "$INSTDIR\resources\icons\icon.ico"
  WriteRegStr HKCU "Software\PiChamberNative" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$INSTDIR\resources\icons\icon.ico"
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
SectionEnd

; User data lives in ~/.config/pichamber (shared with the Electron app) and is never touched.
Section "Uninstall"
  Delete "$SMPROGRAMS\${APPNAME}.lnk"
  RMDir /r "$INSTDIR"
  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey HKCU "Software\PiChamberNative"
SectionEnd
