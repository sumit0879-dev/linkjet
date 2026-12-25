#ifndef AppVersion
  #define AppVersion "0.2.0"
#endif

[Setup]
AppId={{8F9B37D2-6D1C-4E53-9B2C-4C9B8F7E3A10}
AppName=LinkJet
AppVersion={#AppVersion}
AppVerName=LinkJet {#AppVersion}
AppPublisher=Sumit Solanki
AppPublisherURL=https://github.com/sumit0879-dev/linkjet
AppSupportURL=https://github.com/sumit0879-dev/linkjet/releases
AppUpdatesURL=https://github.com/sumit0879-dev/linkjet/releases
DefaultDirName={autopf}\LinkJet
DefaultGroupName=LinkJet
AllowNoIcons=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\dist
OutputBaseFilename=LinkJet-Setup-x64
SetupIconFile=..\windows-app\assets\linkjet.ico
UninstallDisplayIcon={app}\linkjet.exe
UninstallDisplayName=LinkJet
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
CloseApplicationsFilter=linkjet.exe
RestartApplications=no
VersionInfoCompany=Sumit Solanki
VersionInfoProductName=LinkJet
VersionInfoDescription=LinkJet Setup Wizard
VersionInfoVersion={#AppVersion}
VersionInfoCopyright=Copyright (c) 2026 Sumit Solanki

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &Desktop shortcut"; GroupDescription: "Shortcuts:"
Name: "contextmenu"; Description: "Add ""Send via LinkJet"" to File & Folder Right-Click menu"; GroupDescription: "System Integration:"
Name: "autostart"; Description: "Start LinkJet automatically with Windows"; GroupDescription: "System Integration:"
Name: "firewall"; Description: "Allow LinkJet LAN discovery & transfer in Windows Firewall"; GroupDescription: "Network:"

[Files]
Source: "..\target\release\linkjet.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\windows-app\assets\linkjet.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\LinkJet"; Filename: "{app}\linkjet.exe"; AppUserModelID: "SumitSolanki.LinkJet"; IconFilename: "{app}\linkjet.ico"
Name: "{group}\Uninstall LinkJet"; Filename: "{uninstallexe}"
Name: "{autodesktop}\LinkJet"; Filename: "{app}\linkjet.exe"; AppUserModelID: "SumitSolanki.LinkJet"; IconFilename: "{app}\linkjet.ico"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\SumitSolanki.LinkJet"; ValueType: string; ValueName: "DisplayName"; ValueData: "LinkJet"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "LinkJet"; ValueData: """{app}\linkjet.exe"""; Tasks: autostart; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\*\shell\LinkJetSend"; ValueType: string; ValueName: ""; ValueData: "Send via LinkJet"; Tasks: contextmenu; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\*\shell\LinkJetSend"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\linkjet.exe,0"; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\*\shell\LinkJetSend"; ValueType: string; ValueName: "MultiSelectModel"; ValueData: "Player"; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\*\shell\LinkJetSend\command"; ValueType: string; ValueName: ""; ValueData: """{app}\linkjet.exe"" --send ""%1"""; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\LinkJetSend"; ValueType: string; ValueName: ""; ValueData: "Send via LinkJet"; Tasks: contextmenu; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Directory\shell\LinkJetSend"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\linkjet.exe,0"; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\LinkJetSend"; ValueType: string; ValueName: "MultiSelectModel"; ValueData: "Player"; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\LinkJetSend\command"; ValueType: string; ValueName: ""; ValueData: """{app}\linkjet.exe"" --send ""%1"""; Tasks: contextmenu

[Run]
Filename: "cmd.exe"; Parameters: "/C netsh advfirewall firewall delete rule name=""LinkJet-TCP"" >nul 2>&1 & netsh advfirewall firewall delete rule name=""LinkJet-UDP"" >nul 2>&1 & netsh advfirewall firewall add rule name=""LinkJet-TCP"" dir=in action=allow profile=private,public protocol=TCP localport=48556 & netsh advfirewall firewall add rule name=""LinkJet-UDP"" dir=in action=allow profile=private,public protocol=UDP localport=48555"; Tasks: firewall; Flags: runhidden; StatusMsg: "Configuring Windows Firewall..."
Filename: "{app}\linkjet.exe"; Description: "Launch LinkJet"; Flags: nowait postinstall skipifsilent runasoriginaluser
Filename: "{app}\linkjet.exe"; Parameters: "--updated"; Flags: nowait skipifnotsilent runasoriginaluser
