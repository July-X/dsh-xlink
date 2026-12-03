; 图标修复：Tauri 的安装模板在更新模式（$UpdateMode = 1）下跳过快捷方式创建
; （installer.nsi 的 CreateOrUpdate*Shortcut 直接 Return）。旧 .lnk 的 TargetIDList
; 记着上一版 exe 的大小与时间；exe 换掉后这个 item 在 shell 里解析不到，开始菜单 /
; 桌面 / 从它们固定到任务栏的那一份就都画成空白页图标。每次安装后无条件重建一次。
; 已固定的按钮是快捷方式的独立副本，仍需取消固定再固定（或重启 Explorer）。
!macro NSIS_HOOK_POSTINSTALL
  ${If} $NoShortcutMode = 0
    !insertmacro MUI_STARTMENU_GETFOLDER Application $AppStartMenuFolder
    CreateDirectory "$SMPROGRAMS\$AppStartMenuFolder"
    Delete "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
    CreateShortcut "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    !insertmacro SetLnkAppUserModelId "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"

    ; 桌面快捷方式默认不建：只在用户已经有那一份时重建。
    IfFileExists "$DESKTOP\${PRODUCTNAME}.lnk" 0 desktop_shortcut_done
      Delete "$DESKTOP\${PRODUCTNAME}.lnk"
      CreateShortcut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
      !insertmacro SetLnkAppUserModelId "$DESKTOP\${PRODUCTNAME}.lnk"
    desktop_shortcut_done:
  ${EndIf}
!macroend
