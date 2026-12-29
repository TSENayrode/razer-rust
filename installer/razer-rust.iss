; Installateur Windows de Razer-Rust (Inno Setup 6).
; Compilé par GitHub Actions : ISCC.exe /DMyAppVersion=0.7.1 installer\razer-rust.iss
; Produit dist\razer-rust-<version>-setup.exe

#ifndef MyAppVersion
  #define MyAppVersion "0.7.1"
#endif

#define MyAppName "Razer-Rust"
#define MyAppPublisher "TSENayrode"
#define MyAppURL "https://github.com/TSENayrode/razer-rust"
#define MyAppExeName "razer-rust.exe"

[Setup]
; Même identifiant que l'ancien nom « Razer Lite » : l'installateur met proprement à jour une
; installation existante au lieu d'en créer une seconde.
AppId={{7E3B5C2A-9D4F-4B8E-A1C6-3F2D8E5A7B10}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
VersionInfoVersion={#MyAppVersion}
VersionInfoDescription=Razer-Rust - contrôle léger des périphériques Razer
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=razer-rust-{#MyAppVersion}-setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayName={#MyAppName}
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; Ferme automatiquement une instance en cours pour pouvoir remplacer l'exécutable (mise à jour).
CloseApplications=force
RestartApplications=no

[Languages]
Name: "french"; MessagesFile: "compiler:Languages\French.isl"

[Tasks]
Name: "desktopicon"; Description: "Créer un raccourci sur le Bureau"; GroupDescription: "Raccourcis :"; Flags: unchecked

[InstallDelete]
; Retire l'ancien exécutable « razer-lite.exe » d'une installation mise à jour.
Type: files; Name: "{app}\razer-lite.exe"
; L'installateur téléchargé par l'application (mise à jour) a rempli son rôle : une fois lancé
; depuis %TEMP%, il n'a plus lieu d'être. On efface le dossier de téléchargement.
Type: filesandordirs; Name: "{localappdata}\RazerRust\updates"

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; DestName: "LISEZMOI.md"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\Désinstaller {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
; Installation interactive : case « Lancer Razer-Rust » cochée par défaut sur la dernière page.
Filename: "{app}\{#MyAppExeName}"; Description: "Lancer {#MyAppName}"; Flags: nowait postinstall skipifsilent
; Mise à jour silencieuse (lancée par l'application avec /SILENT) : on relance la nouvelle version.
Filename: "{app}\{#MyAppExeName}"; Flags: nowait skipifnotsilent

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\RazerRust\updates"
Type: filesandordirs; Name: "{localappdata}\RazerLite\updates"