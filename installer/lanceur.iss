; Installateur Windows du Lanceur (Inno Setup 6).
; Compilé par GitHub Actions : ISCC /DAppVersion=0.1.0 installer\lanceur.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6F1C2B4E-8D3A-4F7B-9C21-5A0E7D4B3C19}
AppName=Lanceur
AppVersion={#AppVersion}
AppPublisher=gfloxe
AppPublisherURL=https://github.com/gfloxe/lanceur
; Installé pour l'utilisateur seul : pas besoin d'être administrateur, et les mises à jour automatiques
; peuvent remplacer le programme sans demande d'autorisation.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Lanceur
DisableProgramGroupPage=yes
DisableDirPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=Output
OutputBaseFilename=LanceurSetup-v{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; Ferme le launcher s'il tourne encore pendant une mise à jour.
CloseApplications=force
UninstallDisplayName=Lanceur
UninstallDisplayIcon={app}\lanceur.exe
SetupIconFile=..\assets\lanceur.ico

[Languages]
Name: "french"; MessagesFile: "compiler:Languages\French.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\target\release\lanceur.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Lanceur"; Filename: "{app}\lanceur.exe"
Name: "{autodesktop}\Lanceur"; Filename: "{app}\lanceur.exe"; Tasks: desktopicon

[Run]
; Installation normale : case « Lancer » à la fin. Mise à jour automatique (silencieuse) : relance directe.
Filename: "{app}\lanceur.exe"; Description: "{cm:LaunchProgram,Lanceur}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\lanceur.exe"; Flags: nowait; Check: WizardSilent
