; Passwd (Rune) Windows installer — NSIS 3。
; 用户级安装：装到 %LOCALAPPDATA%\Passwd，不需要管理员权限。
; 运行方式（CI）：先把 release exe 复制到本目录，再
;   cd installer && makensis passwd.nsi

Name "Passwd"
OutFile "Passwd_0.2.6_x64_setup.exe"
InstallDir "$LOCALAPPDATA\Passwd"
RequestExecutionLevel user
Unicode true

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "Passwd"
  SetOutPath "$INSTDIR"
  File "passwd-desktop-rune.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\Passwd"
  CreateShortcut "$SMPROGRAMS\Passwd\Passwd.lnk" "$INSTDIR\passwd-desktop-rune.exe"
  CreateShortcut "$SMPROGRAMS\Passwd\Uninstall.lnk" "$INSTDIR\uninstall.exe"
  CreateShortcut "$DESKTOP\Passwd.lnk" "$INSTDIR\passwd-desktop-rune.exe"

  WriteRegStr HKCU "Software\Passwd" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Passwd" "DisplayName" "Passwd"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Passwd" "DisplayVersion" "0.2.6"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Passwd" "Publisher" "Passwd"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Passwd" "UninstallString" "$INSTDIR\uninstall.exe"
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\passwd-desktop-rune.exe"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$SMPROGRAMS\Passwd\Passwd.lnk"
  Delete "$SMPROGRAMS\Passwd\Uninstall.lnk"
  RMDir "$SMPROGRAMS\Passwd"
  Delete "$DESKTOP\Passwd.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Passwd"
  DeleteRegKey HKCU "Software\Passwd"
  RMDir "$INSTDIR"
SectionEnd
