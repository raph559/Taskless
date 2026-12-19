# Windows 11 x64, one installation per user. No desktop or sign-in changes here.
Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID zlib
!include "MUI2.nsh"
!include "x64.nsh"
!include "WinVer.nsh"

Name "Taskless"
BrandingText "Taskless ${VERSION}"
OutFile "..\target\dist\Taskless-Setup-${VERSION}-x64.exe"
InstallDir "$LOCALAPPDATA\Programs\Taskless"
!define APPKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Taskless"
!define RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Taskless"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "Taskless Setup"
VIAddVersionKey "LegalCopyright" "Taskless contributors"

!define MUI_ICON "..\assets\taskless.ico"
!define MUI_UNICON "..\assets\taskless.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "..\assets\setup.bmp"
!define MUI_WELCOMEPAGE_TITLE "$(IntroTitle)"
!define MUI_WELCOMEPAGE_TEXT "$(Intro)"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "$(DoneTitle)"
!define MUI_FINISHPAGE_TEXT "$(Done)"
!define MUI_FINISHPAGE_RUN "$INSTDIR\taskless.exe"
!insertmacro MUI_PAGE_FINISH
!define MUI_UNCONFIRMPAGE_TEXT_TOP "$(Removal)"
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "French"

LangString IntroTitle ${LANG_ENGLISH} "Install Taskless"
LangString IntroTitle ${LANG_FRENCH} "Installer Taskless"
LangString Intro ${LANG_ENGLISH} "A top bar and a floating dock for Windows 11.$\r$\n$\r$\nTaskless will be installed for your account in$\r$\n$INSTDIR$\r$\n$\r$\nOn first launch, choose how your desktop works. If you already use Taskless, your settings will be kept."
LangString Intro ${LANG_FRENCH} "Une barre en haut de l’écran et un dock flottant pour Windows 11.$\r$\n$\r$\nTaskless sera installé pour votre compte dans$\r$\n$INSTDIR$\r$\n$\r$\nChoisissez vos préférences au premier lancement. Si vous utilisez déjà Taskless, vos réglages seront conservés."
LangString DoneTitle ${LANG_ENGLISH} "Taskless is installed"
LangString DoneTitle ${LANG_FRENCH} "Taskless est installé"
LangString Done ${LANG_ENGLISH} "Open Taskless now or find it later in the Start menu."
LangString Done ${LANG_FRENCH} "Ouvrez Taskless maintenant ou retrouvez-le plus tard dans le menu Démarrer."
LangString Platform ${LANG_ENGLISH} "Taskless requires Windows 11 x64."
LangString Platform ${LANG_FRENCH} "Taskless nécessite Windows 11 x64."
LangString Busy ${LANG_ENGLISH} "Quit Taskless from its Start button’s right-click menu, then try again."
LangString Busy ${LANG_FRENCH} "Faites un clic droit sur le bouton Démarrer de Taskless, choisissez « Quitter Taskless », puis réessayez."
LangString Removal ${LANG_ENGLISH} "Quit Taskless before uninstalling. To remove the optional administrator helper, turn it off in General first. Your settings and pins will be kept."
LangString Removal ${LANG_FRENCH} "Quittez Taskless avant la désinstallation. Pour retirer l’assistant administrateur facultatif, désactivez-le d’abord dans Général. Vos réglages et favoris seront conservés."

Function .onInit
  ${IfNot} ${IsNativeAMD64}
  ${OrIfNot} ${AtLeastBuild} 22000
    MessageBox MB_OK|MB_ICONSTOP "$(Platform)" /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
FunctionEnd

# Only check the installed binary. Never quit another copy or kill a
# process that may still have the Windows taskbar hidden.
!macro CheckClosed
  ${If} ${FileExists} "$INSTDIR\taskless.exe"
    retry:
    ClearErrors
    FileOpen $0 "$INSTDIR\taskless.exe" a
    ${If} ${Errors}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(Busy)" /SD IDCANCEL IDRETRY retry
      SetErrorLevel 1
      Abort
    ${EndIf}
    FileClose $0
  ${EndIf}
!macroend

Section "Taskless"
  SetRegView 64
  SetShellVarContext current
  !insertmacro CheckClosed
  SetOutPath "$INSTDIR"
  File "..\target\dist\release\taskless.exe"
  File "..\assets\taskless.ico"
  File "..\LICENSE"
  File "..\THIRD-PARTY-NOTICES.md"
  File "..\README.md"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Taskless.lnk" "$INSTDIR\taskless.exe" "" "$INSTDIR\taskless.ico"
  WriteRegStr HKCU "${APPKEY}" "DisplayName" "Taskless"
  WriteRegStr HKCU "${APPKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${APPKEY}" "DisplayIcon" "$INSTDIR\taskless.ico"
  WriteRegStr HKCU "${APPKEY}" "Publisher" "Taskless contributors"
  WriteRegStr HKCU "${APPKEY}" "URLInfoAbout" "https://github.com/raph559/Taskless"
  WriteRegStr HKCU "${APPKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${APPKEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${APPKEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${APPKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${APPKEY}" "NoRepair" 1
  ${If} ${Errors}
    SetErrorLevel 1
    Abort
  ${EndIf}
SectionEnd

Section "Uninstall"
  SetRegView 64
  SetShellVarContext current
  ReadRegStr $0 HKCU "${APPKEY}" "InstallLocation"
  ${If} $0 != "$INSTDIR"
    SetErrorLevel 1
    Abort
  ${EndIf}
  !insertmacro CheckClosed
  Delete "$INSTDIR\taskless.exe"
  ${If} ${FileExists} "$INSTDIR\taskless.exe"
    SetErrorLevel 1
    Abort
  ${EndIf}
  ReadRegStr $0 HKCU "${RUNKEY}" "Taskless"
  ${If} $0 == '"$INSTDIR\taskless.exe"'
    DeleteRegValue HKCU "${RUNKEY}" "Taskless"
  ${EndIf}
  Delete "$SMPROGRAMS\Taskless.lnk"
  Delete "$INSTDIR\taskless.ico"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.md"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${APPKEY}"
SectionEnd
