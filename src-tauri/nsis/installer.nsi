; Custom Tauri NSIS lifecycle hooks for Clipper
; Quietly terminates running clipper.exe and ffmpeg.exe processes before file copy/removal
; to prevent file-lock warnings during upgrades or uninstalls.

!macro NSIS_HOOK_PREINSTALL
  nsExec::Exec 'taskkill /F /IM clipper.exe /T'
  nsExec::Exec 'taskkill /F /IM ffmpeg.exe /T'
  Sleep 500
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec 'taskkill /F /IM clipper.exe /T'
  nsExec::Exec 'taskkill /F /IM ffmpeg.exe /T'
  Sleep 500
!macroend
