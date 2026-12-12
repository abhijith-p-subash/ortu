; Tauri creates the shortcuts itself but leaves them alone when updating.
; Earlier versions of this hook pointed them at a file that does not exist,
; so repoint whichever shortcuts are there.
!macro ORTU_REPAIR_SHORTCUT PATH
  ${If} ${FileExists} "${PATH}"
    CreateShortCut "${PATH}" "$INSTDIR\${MAINBINARYNAME}.exe"
    !insertmacro SetLnkAppUserModelId "${PATH}"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro ORTU_REPAIR_SHORTCUT "$DESKTOP\Ortu.lnk"
  !insertmacro ORTU_REPAIR_SHORTCUT "$SMPROGRAMS\Ortu.lnk"
!macroend
