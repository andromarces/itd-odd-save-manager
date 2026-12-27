; Reminds the user to clear the Steam launch option before an interactive normal uninstall removes
; the app. The installer runs an in-place uninstall from $INSTDIR (including "Uninstall before
; installing" and same-version "Uninstall" inside the installer), so no reminder is shown when
; $EXEDIR == $INSTDIR. Silent mode, /UPDATE, and /P also skip the reminder.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
  ${AndIf} $PassiveMode <> 1
  ${AndIf} $EXEDIR != $INSTDIR
    MessageBox MB_OKCANCEL|MB_ICONINFORMATION "If Steam starts ${PRODUCTNAME} with the game, the game will not start from Steam after the uninstall.$\r$\n$\r$\nTo prevent this, select Cancel, clear 'Start this app when the game starts from Steam' in the app, then uninstall again. You can also clear the Launch Options of the game in Steam.$\r$\n$\r$\nSelect OK to uninstall now." /SD IDOK IDOK steam_launch_continue
    Abort
    steam_launch_continue:
  ${EndIf}
!macroend
