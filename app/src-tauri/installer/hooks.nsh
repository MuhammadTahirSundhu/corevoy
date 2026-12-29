; Extra steps of the installer. Everything is for this Windows user only: no administrator rights.
; $INSTDIR goes to PowerShell as an environment variable, so a quote in a user name cannot break a command.
; The installer is a 32-bit program. "Sysnative" is its way to the real 64-bit Windows folder: the 32-bit
; one has no wsl.exe, and a 32-bit PowerShell cannot see where our 64-bit programs run from.
!define VOY_SYS "$WINDIR\Sysnative"
!define VOY_PS '"${VOY_SYS}\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command'

; Stops only the programs of this folder, not other copies.
!macro VOY_STOP
  System::Call 'kernel32::SetEnvironmentVariable(t "VOY_DIR", t "$INSTDIR")'
  nsExec::Exec `${VOY_PS} "Get-Process corevoy,corevoy-service,voy -ErrorAction SilentlyContinue | Where-Object { $$_.Path -and [IO.Path]::GetDirectoryName($$_.Path) -eq $$env:VOY_DIR } | Stop-Process -Force; Start-Sleep -Milliseconds 500"`
  Pop $0
!macroend

; Adds or removes our folder in the search path of the user, so `voy` works in every new terminal.
; The text is read without filling in %NAMES%, and every other entry stays as it is.
!macro VOY_PATH KEEP
  System::Call 'kernel32::SetEnvironmentVariable(t "VOY_DIR", t "$INSTDIR")'
  System::Call 'kernel32::SetEnvironmentVariable(t "VOY_ON", t "${KEEP}")'
  nsExec::Exec `${VOY_PS} "$$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $$true); $$old = [string]$$k.GetValue('Path', '', 'DoNotExpandEnvironmentNames'); $$l = @($$old.Split(';') | Where-Object { $$_ -ne $$env:VOY_DIR }); if ($$env:VOY_ON -eq '1') { $$l = @($$l | Where-Object { $$_ }) + $$env:VOY_DIR }; $$new = $$l -join ';'; if ($$new -ne $$old) { $$k.SetValue('Path', $$new, 'ExpandString') }"`
  Pop $0
  SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=1000
!macroend

; Deletes the private Ubuntu with everything of other people in it, and the copies that only save time. With
; the tick "Delete the application data" also the groups, the keys, the history and the older file versions.
; An installer that replaces an older version starts this uninstaller in its own folder. A normal uninstall
; runs from a copy in the temp folder. In the first case the Ubuntu must stay, but the person may also have
; chosen "Uninstall" there, so we ask.
Var VoyGone ; 1 = Corevoy really goes, 0 = a new version comes
!macro VOY_CLEAN
  StrCpy $1 1
  ${If} $EXEDIR == $INSTDIR
  ${AndIf} $DeleteAppDataCheckboxState <> 1
    StrCpy $1 0
    ${If} $PassiveMode <> 1
      MessageBox MB_YESNO|MB_ICONQUESTION "Are you installing another version of Corevoy now?$\n$\nYes: the setup for giving power stays.$\nNo: the private Ubuntu of Corevoy is deleted, with all private spaces in it." /SD IDYES IDYES +2
      StrCpy $1 1
    ${EndIf}
  ${EndIf}
  StrCpy $VoyGone $1
  ${If} $1 = 1
    DetailPrint "Deleting the private Ubuntu and the copies of Corevoy. This can take a minute..."
    ${If} $DeleteAppDataCheckboxState = 1
      nsExec::ExecToStack '"$INSTDIR\corevoy-service.exe" --uninstall --everything'
    ${Else}
      nsExec::ExecToStack '"$INSTDIR\corevoy-service.exe" --uninstall'
    ${EndIf}
    Pop $0
    Pop $2
    ${If} $0 != 0
      MessageBox MB_OK|MB_ICONEXCLAMATION "Not everything could be deleted:$\n$2$\n$\nRestart the PC, then delete the folder $LOCALAPPDATA\Corevoy. If the Ubuntu is still there, run this in a terminal:$\nwsl --unregister Corevoy" /SD IDOK
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro VOY_STOP
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro VOY_PATH 1
  ; Up to 0.1.2 the installer kept its notes under another name.
  DeleteRegKey HKCU "Software\corevoy\Corevoy"
  DeleteRegKey /ifempty HKCU "Software\corevoy"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro VOY_STOP
  ; Coding agents must not look for a program that is gone.
  ${If} $UpdateMode <> 1
    nsExec::Exec '"$INSTDIR\voy.exe" agents clean'
    Pop $0
    !insertmacro VOY_CLEAN
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    !insertmacro VOY_PATH 0
    ; Only if it is empty.
    RMDir "$LOCALAPPDATA\${PRODUCTNAME}"
    ; "Start with Windows" and the installer's note of the place and the language. A new version still needs them.
    ${If} $VoyGone = 1
      DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
      DeleteRegKey HKCU "${MANUPRODUCTKEY}"
      DeleteRegKey /ifempty HKCU "${MANUKEY}"
    ${EndIf}
  ${EndIf}
!macroend
