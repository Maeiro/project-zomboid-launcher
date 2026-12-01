!define MUI_LANGDLL_ALWAYSSHOW

!macro NSIS_HOOK_POSTINSTALL
  IfSilent pz_launcher_skip_language_sync
  CreateDirectory "$APPDATA\com.maeiro.pzlauncher"
  FileOpen $0 "$APPDATA\com.maeiro.pzlauncher\installer-language.txt" w
  StrCmp $LANGUAGE ${LANG_PORTUGUESEBR} 0 +3
  FileWrite $0 "pt-BR"
  Goto +2
  FileWrite $0 "en"
  FileClose $0
pz_launcher_skip_language_sync:
!macroend
