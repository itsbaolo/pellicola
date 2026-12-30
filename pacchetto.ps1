# Crea i file da pubblicare in target\pacchetto: pellicola-VERSIONE-windows-x64.zip e pellicola-VERSIONE-setup.exe
# Servono libmpv-2.dll in target\release e Inno Setup 6 (vedi README).
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$dll = 'target\release\libmpv-2.dll'
if (-not (Test-Path $dll)) { throw "Manca $dll" }
$iscc = "$env:LOCALAPPDATA\Programs", ${env:ProgramFiles(x86)}, $env:ProgramFiles |
    ForEach-Object { "$_\Inno Setup 6\ISCC.exe" } | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Manca Inno Setup 6: winget install JRSoftware.InnoSetup' }

$target = 'x86_64-pc-windows-msvc'
$meta = cargo metadata --format-version 1 --locked --filter-platform $target | Out-String | ConvertFrom-Json
if ($LASTEXITCODE) { throw 'cargo metadata non riuscito' }
$app = $meta.packages | Where-Object { $_.id -eq $meta.resolve.root }

# Runtime di Visual C++ dentro l'exe (su un PC nuovo puo' mancare) e niente percorsi di questo PC.
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$old = $env:CARGO_ENCODED_RUSTFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static', "--remap-path-prefix=$cargo=cargo", "--remap-path-prefix=$PSScriptRoot=pellicola"
) -join [char]0x1f
cargo build --release --locked --target $target
$failed = $LASTEXITCODE
$env:CARGO_ENCODED_RUSTFLAGS = $old
if ($failed) { throw 'Compilazione non riuscita' }

$name = "pellicola-$($app.version)-windows-x64"
$out = "target\pacchetto\$name"
if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory $out | Out-Null
Copy-Item "target\$target\release\pellicola.exe", $dll, 'LICENSE' $out

# Licenze dei componenti inclusi, con i testi uguali riportati una volta sola.
$mpv = (Get-Item $dll).VersionInfo.ProductVersion
$text = @("libmpv-2.dll $mpv (GPL)",
    'Sorgenti: https://github.com/mpv-player/mpv e https://github.com/shinchiro/mpv-winbuild-cmake', '',
    'Carattere Jost (OFL-1.1) https://github.com/indestructible-type/Jost', '',
    [IO.File]::ReadAllText("$PSScriptRoot\ui\font\OFL.txt").Trim(), '')
$files = foreach ($p in $meta.packages | Where-Object { $_.id -ne $app.id }) {
    $text += "$($p.name) $($p.version) ($($p.license)) $($p.repository)"
    Get-ChildItem (Split-Path $p.manifest_path) -File |
        Where-Object { $_.Name -match '^(LICEN[SC]E|COPYING|NOTICE|UNLICENSE)' } |
        ForEach-Object { [pscustomobject]@{ Crate = $p.name; Text = [IO.File]::ReadAllText($_.FullName).Trim() } }
}
foreach ($g in $files | Group-Object Text) {
    $text += '', ('=' * 80), (($g.Group.Crate | Sort-Object -Unique) -join ', '), ('=' * 80), $g.Name
}
[IO.File]::WriteAllLines("$PSScriptRoot\$out\LICENZE-COMPONENTI.txt", $text)

Compress-Archive $out "$out.zip" -Force
& $iscc /Qp "/DVersione=$($app.version)" "/DCartella=$out" pacchetto.iss
if ($LASTEXITCODE) { throw 'Creazione del setup non riuscita' }
Get-FileHash "$out.zip", "target\pacchetto\pellicola-$($app.version)-setup.exe" | Format-List Path, Hash
