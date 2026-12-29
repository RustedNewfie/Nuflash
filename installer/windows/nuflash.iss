#ifndef AppVersion
  #define AppVersion "0.0.1-beta"
#endif

[Setup]
AppId={{D84A5BAB-7D56-4168-9C53-5F890E572961}
AppName=Nuflash - E-Ink Reader Firmware Flasher
AppVersion={#AppVersion}
AppPublisher=RustedNewfie
AppPublisherURL=https://RustedNewfie.github.io
DefaultDirName={autopf}\Nuflash
DefaultGroupName=Nuflash
OutputDir=..\..\dist
OutputBaseFilename=nuflash-{#AppVersion}-x86_64-pc-windows-msvc-setup
SetupIconFile=..\..\assets\icon.ico
Compression=lzma2/max
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Files]
Source: "..\..\target\release\nuflash.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Nuflash"; Filename: "{app}\nuflash.exe"
Name: "{autodesktop}\Nuflash"; Filename: "{app}\nuflash.exe"
