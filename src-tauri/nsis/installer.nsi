; Custom Tauri NSIS lifecycle hooks for Clipper
; Quietly terminates the running clipper.exe process tree (/T, including child ffmpeg.exe)
; before file copy/removal to prevent file-lock warnings during upgrades or uninstalls.

!macro NSIS_HOOK_PREINSTALL
  nsExec::Exec 'taskkill /F /IM clipper.exe /T'
  Sleep 500
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec 'taskkill /F /IM clipper.exe /T'
  Sleep 500
!macroend
