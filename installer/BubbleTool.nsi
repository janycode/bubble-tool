; -*- coding: utf-8 -*-
; 气泡工具 Bubble Tool 每用户安装器（#31）。
;
; 由 installer/build.ps1 调用，所有输入通过 /D 传入：
;   makensis /DAPP_VERSION=0.1.0 /DAPP_VERSION4=0.1.0.0 ^
;            /DSOURCE_EXE=...\target\release\BubbleTool.exe ^
;            /DSTAGING_DIR=...\target\installer\payload ^
;            /DOUTPUT_FILE=...\target\installer\BubbleTool-Setup-0.1.0.exe ^
;            installer\BubbleTool.nsi
;
; 设计要点：
; - 每用户安装到 %LOCALAPPDATA%\Programs\BubbleTool，不请求管理员权限；
; - 开始菜单快捷方式先建为普通 .lnk，应用首次运行会就地补写 AUMID 属性；
; - 开机自启由应用按设置维护（HKCU\...\Run\BubbleTool），安装器不写；
; - 卸载结束运行实例、删快捷方式与安装目录，默认保留 %APPDATA%\BubbleTool。

Unicode true

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "WinVer.nsh"
!include "x64.nsh"

!ifndef APP_VERSION
  !define APP_VERSION "0.1.0"
!endif
!ifndef APP_VERSION4
  !define APP_VERSION4 "0.1.0.0"
!endif
!ifndef SOURCE_EXE
  !error "缺少 /DSOURCE_EXE（构建好的 BubbleTool.exe 路径）"
!endif
!ifndef STAGING_DIR
  !error "缺少 /DSTAGING_DIR（installer/build.ps1 生成的 staging 目录）"
!endif
!ifndef OUTPUT_FILE
  !error "缺少 /DOUTPUT_FILE（安装包输出路径）"
!endif

!define APP_NAME "气泡工具 Bubble Tool"
!define APP_ID "BubbleTool"
!define APP_EXE "BubbleTool.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define RUN_VALUE "BubbleTool"
!define MIN_WIN10_BUILD 17763

Name "${APP_NAME}"
OutFile "${OUTPUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\BubbleTool"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor /SOLID lzma
SetFont "Microsoft YaHei UI" 9

; 图标占位：仓库没有图标资源时使用 NSIS 默认图标；放入 assets\bubbletool.ico 后
; installer/build.ps1 会自动通过 /DAPP_ICON 启用。应用 exe 自身的图标/版本资源
; 需要后续在 Cargo 构建侧补 winres，见 installer/README.md。
!ifdef APP_ICON
  !define MUI_ICON "${APP_ICON}"
  !define MUI_UNICON "${APP_ICON}"
!endif

VIProductVersion "${APP_VERSION4}"
VIAddVersionKey /LANG=2052 "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=2052 "FileDescription" "${APP_NAME} 安装程序"
VIAddVersionKey /LANG=2052 "FileVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=2052 "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=2052 "LegalCopyright" "MIT License"
VIAddVersionKey /LANG=1033 "ProductName" "Bubble Tool"
VIAddVersionKey /LANG=1033 "FileDescription" "Bubble Tool Installer"
VIAddVersionKey /LANG=1033 "FileVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=1033 "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=1033 "LegalCopyright" "MIT License"

!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "运行气泡工具"
!define MUI_FINISHPAGE_TEXT "气泡工具已安装到：$\r$\n$INSTDIR$\r$\n$\r$\n首次运行会创建带 AUMID 的开始菜单快捷方式，并播种随包官方插件。"
!define MUI_UNCONFIRMPAGE_TEXT_TOP "将卸载 ${APP_NAME}。程序目录和快捷方式会被删除；设置、通知历史与插件配置默认保留在 %APPDATA%\BubbleTool。"

!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

BrandingText "${APP_NAME}"

; 安装/升级/卸载前结束运行实例：运行中的 exe 会被占用，无法覆盖或删除。
; 单实例模型下同时运行多份不是常规场景，这里与很多 Windows 安装器一致按映像名结束。
!macro StopRunningInstance
  DetailPrint "关闭正在运行的气泡工具…"
  nsExec::ExecToLog '"$SYSDIR\taskkill.exe" /F /IM ${APP_EXE} /T'
  Pop $0
  Sleep 300
!macroend

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "${APP_NAME} 仅支持 64 位 Windows（x64）。" /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
  ${IfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "${APP_NAME} 需要 Windows 10 1809 或更高版本 / Windows 11（x64）。" /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
  ; WinVer.nsh 只判断到 Windows 10 大版本，这里再收紧到 1809（build 17763）。
  ReadRegStr $0 HKLM "SOFTWARE\Microsoft\Windows NT\CurrentVersion" "CurrentBuildNumber"
  ${If} $0 != ""
  ${AndIf} $0 < ${MIN_WIN10_BUILD}
    MessageBox MB_OK|MB_ICONSTOP "${APP_NAME} 需要 Windows 10 1809（build ${MIN_WIN10_BUILD}）或更高版本。" /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
  SetShellVarContext current
  SetRegView 64
FunctionEnd

Function un.onInit
  SetShellVarContext current
  SetRegView 64
FunctionEnd

Section "气泡工具 Bubble Tool（必需）" SEC_CORE
  SectionIn RO

  !insertmacro StopRunningInstance

  SetOutPath "$INSTDIR"
  SetOverwrite on
  File /oname=${APP_EXE} "${SOURCE_EXE}"
  File /oname=README.txt "${STAGING_DIR}\README.txt"

  ; 官方插件包随包分发，供应用首次运行播种；升级时整目录替换，避免旧包残留。
  RMDir /r "$INSTDIR\plugins"
  SetOutPath "$INSTDIR\plugins\official"
  File /r "${STAGING_DIR}\plugins\official\*.*"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; 普通快捷方式（不含 AUMID）：应用首次运行检测到属性缺失会就地重建，
  ; 补上 System.AppUserModel.ID 后系统通知（Toast）才能正确归组。
  CreateShortCut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "JiangYuan"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE},0"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

Section /o "创建桌面快捷方式" SEC_DESKTOP
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
SectionEnd

Section "Uninstall"
  !insertmacro StopRunningInstance

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir /r "$INSTDIR\plugins"
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  Delete "$DESKTOP\${APP_NAME}.lnk"

  ; 自启值由应用写入；只有仍指向本安装目录时才删除，避免误删便携版的自启。
  ReadRegStr $0 HKCU "${RUN_KEY}" "${RUN_VALUE}"
  ${If} $0 == '"$INSTDIR\${APP_EXE}"'
    DeleteRegValue HKCU "${RUN_KEY}" "${RUN_VALUE}"
  ${EndIf}

  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  ; 只移除已清空的安装目录，用户自行放入的文件保留。
  RMDir "$INSTDIR"

  IfSilent bt_uninstall_done
  MessageBox MB_OK|MB_ICONINFORMATION "气泡工具已卸载。$\r$\n$\r$\n用户数据（设置、通知历史、插件配置）保留在：$\r$\n$APPDATA\BubbleTool$\r$\n$\r$\n如不再使用，可手动删除该文件夹。" /SD IDOK
  bt_uninstall_done:
SectionEnd
