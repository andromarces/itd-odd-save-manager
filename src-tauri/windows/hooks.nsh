; An in-place update keeps the app path, so the Steam launch option stays valid. The uninstaller
; skips this reminder for /UPDATE and /P. An interactive upgrade that uses "Uninstall before
; installing" runs the old uninstaller without /UPDATE or /P, so the reminder shows; Cancel aborts
; that uninstall and returns the installer to the previous-installation page.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
  ${AndIf} $PassiveMode <> 1
    MessageBox MB_OKCANCEL|MB_ICONINFORMATION "If Steam starts ${PRODUCTNAME} with the game, the game will not start from Steam after the uninstall.$\r$\n$\r$\nTo prevent this, select Cancel, clear 'Start this app when the game starts from Steam' in the app, then uninstall again. You can also clear the Launch Options of the game in Steam.$\r$\n$\r$\nSelect OK to uninstall now." /SD IDOK IDOK steam_launch_continue
    Abort
    steam_launch_continue:
  ${EndIf}
!macroend
