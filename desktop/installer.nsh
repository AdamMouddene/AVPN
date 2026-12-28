; Puts Windows back as it was before the program files go.
!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec '"$INSTDIR\avpn.exe" --cleanup'
  Pop $0
!macroend
