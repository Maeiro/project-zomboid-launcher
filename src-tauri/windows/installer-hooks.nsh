!macro NSIS_HOOK_POSTINSTALL
  IfFileExists "$APPDATA\com.maeiro.pzlauncher\settings.json" launcher_language_done
  CreateDirectory "$APPDATA\com.maeiro.pzlauncher"
  FileOpen $0 "$APPDATA\com.maeiro.pzlauncher\installer-language.txt" w
  StrCmp $LANGUAGE ${LANG_PORTUGUESEBR} 0 +3
  FileWrite $0 "pt-BR"
  Goto +2
  FileWrite $0 "en"
  FileClose $0
  launcher_language_done:
!macroend
