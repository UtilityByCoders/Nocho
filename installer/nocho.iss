; Instalador de Nocho (Inno Setup 6). Se genera con installer\build.ps1, que compila la
; app y le pasa la versión de Cargo.toml (/DAppVersion=...).
;
; Instala solo para el usuario actual (sin permisos de administrador) en
; %LOCALAPPDATA%\Programs\Nocho, crea el acceso del menú Inicio y queda en
; "Aplicaciones instaladas" con su desinstalador.
;
; Hasta la 0.8 la app se llamaba Notch Isla. Este instalador actualiza encima de esa versión:
; usa el mismo AppId, cierra la Notch Isla abierta y borra su carpeta, sus accesos directos y su
; valor de "Iniciar con Windows". Los ajustes y datos los migra la app al abrirse (src/migration.rs).
;
; Al abrirlo a mano, la ventana que se ve es la de la app (src/setup_ui.rs), no el asistente de
; Inno Setup: ver InitializeSetup. Con /CLASICO, /DIR=... o un lector de pantalla se usa el
; asistente normal. En modo silencioso no cambia nada.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

#define AppName "Nocho"
#define AppExe "nocho.exe"
#define AppUrl "https://github.com/UtilityForCoders/Nocho"
; Mismo nombre de valor que usa la app en "Iniciar con Windows" (src/autostart.rs), así el
; menú de la bandeja muestra la opción marcada y el desinstalador puede quitarla.
#define RunKey "Software\Microsoft\Windows\CurrentVersion\Run"
#define RunValue "Nocho"
; Lo que dejaba Notch Isla (0.8 o anterior).
#define LegacyName "Notch Isla"
#define LegacyExe "notch-isla.exe"
#define LegacyRunValue "NotchIsla"
#define AppGuid "{977B762C-4545-4D26-8CF9-CC072B365CC0}"

[Setup]
; Identificador fijo: no cambiarlo, o Windows tratará cada versión como otra app. Es el mismo
; de Notch Isla, así la actualización reemplaza su entrada en "Aplicaciones instaladas".
AppId={{#AppGuid}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=UtilityByCoders
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
DefaultDirName={autopf}\{#AppName}
; Con el mismo AppId, Inno Setup reutilizaría la carpeta "Notch Isla" de la versión anterior.
UsePreviousAppDir=no
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 1809: lo mínimo para SMTC.
MinVersion=10.0.17763
SetupIconFile=..\assets\nocho.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir=..\target\installer
OutputBaseFilename=nocho-setup-{#AppVersion}
; Si la isla está abierta al actualizar o desinstalar, se cierra sola.
CloseApplications=force
RestartApplications=no
; Sin preguntar el idioma: el de Windows y, si no es ninguno de estos, el primero.
ShowLanguageDialog=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[CustomMessages]
spanish.TaskAutostart=Iniciar con Windows
spanish.TaskDesktop=Crear un acceso directo en el escritorio
spanish.LaunchApp=Abrir {#AppName}
english.TaskAutostart=Start with Windows
english.TaskDesktop=Create a desktop shortcut
english.LaunchApp=Open {#AppName}

[Tasks]
Name: "autostart"; Description: "{cm:TaskAutostart}"
Name: "desktopicon"; Description: "{cm:TaskDesktop}"; Flags: unchecked

[InstallDelete]
; Notch Isla: su carpeta (con su desinstalador) y sus accesos directos.
Type: filesandordirs; Name: "{autopf}\{#LegacyName}"
Type: files; Name: "{autoprograms}\{#LegacyName}.lnk"
Type: files; Name: "{autodesktop}\{#LegacyName}.lnk"
; Apagado en la ventana de la app: se quita el que hubiera.
Type: files; Name: "{autodesktop}\{#AppName}.lnk"; Tasks: not desktopicon; Check: UsesOwnWindow

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
; El "Iniciar con Windows" de Notch Isla apuntaba a un .exe que ya no existe.
Root: HKCU; Subkey: "{#RunKey}"; ValueName: "{#LegacyRunValue}"; Flags: deletevalue
Root: HKCU; Subkey: "{#RunKey}"; ValueType: string; ValueName: "{#RunValue}"; ValueData: """{app}\{#AppExe}"""; Tasks: autostart
Root: HKCU; Subkey: "{#RunKey}"; ValueName: "{#RunValue}"; Flags: deletevalue; Tasks: not autostart; Check: UsesOwnWindow

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchApp}"; Flags: nowait postinstall skipifsilent; Check: not UsesOwnWindow
; Actualización desde la app (instalación silenciosa): la isla se cerró para dejar instalar y
; se vuelve a abrir sola. Con la ventana de la app también se abre al terminar.
Filename: "{app}\{#AppExe}"; Flags: nowait; Check: WizardSilent or UsesOwnWindow

[UninstallRun]
; La isla no tiene ventana que cerrar: se termina el proceso antes de borrar el .exe.
Filename: "{sys}\taskkill.exe"; Parameters: "/f /im {#AppExe}"; Flags: runhidden; RunOnceId: "CerrarIsla"

[Code]
const
  WindowMutex = 'Local\Nocho.Instalador.Ventana';
  EngineMutex = 'Local\Nocho.Instalador.Motor';
  // El .exe de la ventana, con otro nombre: así cerrar la isla (nocho.exe) no la cierra.
  WindowExe = '{tmp}\nocho-instalador.exe';
  GWL_EXSTYLE = -20;
  // WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_EX_TOOLWINDOW y WS_EX_NOACTIVATE.
  INVISIBLE_STYLE = $080800A0;
  LWA_ALPHA = 2;
  // Clic del botón Siguiente (CN_COMMAND).
  CLICK_MESSAGE = $BD11;

var
  OwnWindow, Installed: Boolean;
  Choice: AnsiString;

function GetWindowLong(Wnd: HWND; Index: Integer): Longint;
  external 'GetWindowLongW@user32.dll stdcall';
function SetWindowLong(Wnd: HWND; Index: Integer; Value: Longint): Longint;
  external 'SetWindowLongW@user32.dll stdcall';
function SetLayeredWindowAttributes(Wnd: HWND; Color: Longword; Alpha: Byte; Flags: Longword): Boolean;
  external 'SetLayeredWindowAttributes@user32.dll stdcall';

// Se está instalando desde la ventana de la app, no desde el asistente ni en silencio.
function UsesOwnWindow(): Boolean;
begin
  Result := OwnWindow;
end;

function Flag(Value: Boolean): String;
begin
  if Value then Result := '1' else Result := '0';
end;

// Abre la ventana de la app y espera la elección. Devuelve False si no se pudo mostrar.
function AskWithOwnWindow(): Boolean;
var
  Language, Params, ChoiceFile: String;
  Update: Boolean;
  Code, Waited: Integer;
begin
  Result := False;
  ExtractTemporaryFile('{#AppExe}');
  if not RenameFile(ExpandConstant('{tmp}\{#AppExe}'), ExpandConstant(WindowExe)) then
    Exit;
  CreateMutex(EngineMutex);
  Update := RegKeyExists(HKEY_CURRENT_USER,
    'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#AppGuid}_is1');
  if ActiveLanguage = 'spanish' then Language := 'es' else Language := 'en';
  // La primera vez se propone "Iniciar con Windows"; al actualizar, lo que ya había.
  Params := '--instalador ' + Language + ' ' + Flag(Update) + ' ' +
    Flag(not Update or RegValueExists(HKEY_CURRENT_USER, '{#RunKey}', '{#RunValue}')) + ' ' +
    Flag(FileExists(ExpandConstant('{autodesktop}\{#AppName}.lnk')));
  if not Exec(ExpandConstant(WindowExe), Params, '', SW_SHOW, ewNoWait, Code) then
    Exit;
  ChoiceFile := ExpandConstant('{tmp}\eleccion.txt');
  // Hasta 15 s para que aparezca (un antivirus puede revisar antes el .exe recién extraído).
  Waited := 0;
  while not CheckForMutexes(WindowMutex) and not FileExists(ChoiceFile) and (Waited < 15000) do
  begin
    Sleep(100);
    Waited := Waited + 100;
  end;
  while CheckForMutexes(WindowMutex) and not FileExists(ChoiceFile) do
    Sleep(100);
  Result := LoadStringFromFile(ChoiceFile, Choice);
end;

function InitializeSetup(): Boolean;
begin
  Result := True;
  if WizardSilent or (ExpandConstant('{param:DIR|}') <> '') or
    (Pos('/CLASICO', Uppercase(GetCmdTail)) > 0) then
    Exit;
  // Ya hay una ventana de instalación abierta.
  if CheckForMutexes(WindowMutex) then
  begin
    Result := False;
    Exit;
  end;
  // Si la ventana no se pudo mostrar, sigue el asistente normal.
  if AskWithOwnWindow() then
  begin
    OwnWindow := Choice <> 'cancelar';
    Result := OwnWindow;
  end;
end;

// Con la ventana de la app, el asistente trabaja detrás: transparente, sin botón en la barra de
// tareas y pulsando Siguiente solo. Sigue en el centro de la pantalla para que, si Windows
// avisa de un error, el mensaje salga a la vista.
procedure InitializeWizard();
begin
  if not OwnWindow then
    Exit;
  SetWindowLong(WizardForm.Handle, GWL_EXSTYLE,
    GetWindowLong(WizardForm.Handle, GWL_EXSTYLE) or INVISIBLE_STYLE);
  SetLayeredWindowAttributes(WizardForm.Handle, 0, 0, LWA_ALPHA);
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := OwnWindow and (PageID <> wpReady);
end;

procedure CurPageChanged(CurPageID: Integer);
var
  Tasks: String;
begin
  if not OwnWindow or (CurPageID <> wpReady) then
    Exit;
  if Copy(Choice, 1, 1) = '1' then Tasks := 'autostart' else Tasks := '!autostart';
  if Copy(Choice, 2, 1) = '1' then
    Tasks := Tasks + ',desktopicon'
  else
    Tasks := Tasks + ',!desktopicon';
  WizardSelectTasks(Tasks);
  PostMessage(WizardForm.NextButton.Handle, CLICK_MESSAGE, 0, 0);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssDone then
    Installed := True;
end;

// Le dice a la ventana cómo salió y espera a que se cierre: corre desde {tmp}, que se borra al
// salir de aquí.
procedure DeinitializeSetup();
var
  Code: String;
begin
  if not OwnWindow then
    Exit;
  if Installed then Code := '0' else Code := '1';
  SaveStringToFile(ExpandConstant('{tmp}\resultado.txt'), Code, False);
  while CheckForMutexes(WindowMutex) do
    Sleep(100);
  Sleep(300);
end;

// Notch Isla abierta desde su carpeta vieja: CloseApplications solo cierra lo que está en la
// carpeta nueva, así que se termina aparte antes de borrar su carpeta. Con la ventana de la app
// también se cierra la isla: el asistente, que no se ve, se quedaría preguntando si cerrarla.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im {#LegacyExe}', '', SW_HIDE,
    ewWaitUntilTerminated, ResultCode);
  if OwnWindow then
  begin
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im {#AppExe}', '', SW_HIDE,
      ewWaitUntilTerminated, ResultCode);
    Sleep(300);
  end;
  Result := '';
end;

// Al desinstalar se quita "Iniciar con Windows" aunque se haya activado desde la bandeja.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RegDeleteValue(HKEY_CURRENT_USER, '{#RunKey}', '{#RunValue}');
    RegDeleteValue(HKEY_CURRENT_USER, '{#RunKey}', '{#LegacyRunValue}');
  end;
end;
