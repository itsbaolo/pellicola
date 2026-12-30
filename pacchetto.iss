; Programma di installazione, compilato da pacchetto.ps1 con Inno Setup 6:
; ISCC /DVersione=X.Y.Z /DCartella=<cartella con i file da installare> pacchetto.iss

[Setup]
; Non cambiare mai AppId: da qui Windows capisce che un setup nuovo aggiorna quello vecchio.
AppId={{35F2ED66-AB2A-41B6-AFBF-5D3AE8267011}
AppName=Pellicola
AppVersion={#Versione}
AppPublisher=itsbaolo
AppPublisherURL=https://github.com/itsbaolo/pellicola
VersionInfoVersion={#Versione}
; Solo per l'utente, senza permessi di amministratore: {autopf} diventa %LOCALAPPDATA%\Programs.
PrivilegesRequired=lowest
DefaultDirName={autopf}\Pellicola
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=ui\icona.ico
UninstallDisplayIcon={app}\pellicola.exe
WizardStyle=modern
SolidCompression=yes
OutputDir=target\pacchetto
OutputBaseFilename=pellicola-{#Versione}-setup

[Languages]
Name: "it"; MessagesFile: "compiler:Languages\Italian.isl"

[Tasks]
Name: "desktop"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Cartella}\*"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Pellicola"; Filename: "{app}\pellicola.exe"
Name: "{autodesktop}\Pellicola"; Filename: "{app}\pellicola.exe"; Tasks: desktop

[Run]
Filename: "{app}\pellicola.exe"; Description: "{cm:LaunchProgram,Pellicola}"; Flags: nowait postinstall skipifsilent

[Code]
// Windows non fa aprire in scrittura un exe in esecuzione.
function AppAperta: Boolean;
var
  Exe: String;
begin
  Result := False;
  Exe := ExpandConstant('{app}\pellicola.exe');
  if FileExists(Exe) then
    try
      TFileStream.Create(Exe, fmOpenReadWrite or fmShareDenyNone).Free;
    except
      Result := True;
    end;
end;

// Con l'app aperta resterebbero exe e DLL, senza piu' un disinstallatore per toglierli.
function InitializeUninstall: Boolean;
begin
  Result := True;
  while Result and AppAperta do
    Result := SuppressibleMsgBox('Pellicola sta girando. Chiudila, poi premi OK per continuare.',
      mbError, MB_OKCANCEL, IDCANCEL) = IDOK;
end;
