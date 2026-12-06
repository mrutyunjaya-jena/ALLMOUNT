; Custom NSIS hooks for the ALLMOUNT desktop installer.

; The "launch on startup" option stores a per-user Run entry and optional Task
; Manager StartupApproved entry. Remove both during uninstall so Windows does
; not keep trying to start a deleted executable.
!macro NSIS_HOOK_PREUNINSTALL
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "ALLMOUNT"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "ALLMOUNT"
!macroend
