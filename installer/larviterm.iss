; Instalador de Larviterm para Windows (Inno Setup 6).
;
; Lo compila GitHub Actions (.github/workflows/windows.yml):
;   ISCC /DAppVersion=0.11.0 /DNumericVersion=0.11.0 /DSourceDir=<carpeta con el .exe> /DOutputDir=<salida> larviterm.iss
;
; Se instala solo para el usuario, sin pedir permisos de administrador, en
; %LOCALAPPDATA%\Programs\Larviterm. Al desinstalar se conservan la
; configuración y los datos (%APPDATA%\Larviterm y ~/.config/larviterm).

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef NumericVersion
  #define NumericVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\dist\Larviterm"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

[Setup]
; No cambiar: identifica la app entre versiones para actualizarla en su sitio.
AppId={{E1978936-F4F3-4618-9042-4422FDBA2493}
AppName=Larviterm
AppVersion={#AppVersion}
AppVerName=Larviterm {#AppVersion}
AppPublisher=Larvizub
AppPublisherURL=https://github.com/Larvizub/larviterm
AppSupportURL=https://github.com/Larvizub/larviterm/issues
AppUpdatesURL=https://github.com/Larvizub/larviterm/releases
VersionInfoVersion={#NumericVersion}
DefaultDirName={autopf}\Larviterm
DefaultGroupName=Larviterm
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 1809: la primera con ConPTY.
MinVersion=10.0.17763
; Lo mínimo: elegir el acceso del Escritorio, instalar y abrir.
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
WizardStyle=modern
SetupIconFile=..\assets\Larviterm.ico
UninstallDisplayIcon={app}\Larviterm.exe
UninstallDisplayName=Larviterm
; Si está abierta al actualizar, se cierra (con aviso) para sustituir los archivos.
CloseApplications=yes
RestartApplications=no
Compression=lzma2/max
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename=Larviterm-{#AppVersion}-windows-x64-setup

[Languages]
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#SourceDir}\Larviterm.exe"; DestDir: "{app}"; Flags: ignoreversion
; La consola de Windows Terminal: tiene que ir junto al ejecutable.
Source: "{#SourceDir}\conpty.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\OpenConsole.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\TERCEROS.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Larviterm"; Filename: "{app}\Larviterm.exe"
Name: "{autodesktop}\Larviterm"; Filename: "{app}\Larviterm.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Larviterm.exe"; Description: "{cm:LaunchProgram,Larviterm}"; Flags: nowait postinstall skipifsilent
; Al actualizar desde la propia app (en silencio, con /relanzar=si), se vuelve a abrir.
Filename: "{app}\Larviterm.exe"; Flags: nowait runasoriginaluser; Check: Relanzar

[Code]
function Relanzar(): Boolean;
begin
  Result := ExpandConstant('{param:relanzar|no}') = 'si';
end;
