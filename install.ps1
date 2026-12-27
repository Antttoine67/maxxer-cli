# Script en ASCII : PowerShell 5.1 lit mal l'UTF-8 sans BOM servi par GitHub.
# Installe maxxer pour l'utilisateur courant, sans droits administrateur :
#   irm https://usemaxxer.com/install.ps1 | iex
#
# Telecharge le binaire Windows de la derniere release, verifie sa somme dans
# SHA256SUMS et, si minisign est installe, sa signature. Installe dans
# %LOCALAPPDATA%\maxxer et ajoute ce dossier au PATH de l'utilisateur, sauf si
# MAXXER_NO_MODIFY_PATH est definie.
#
# Pour les tests seulement : MAXXER_INSTALL_URL (dossier de telechargement) et
# MAXXER_INSTALL_PUBKEY (cle publique minisign) remplacent ceux de la release.

# Bloc appele d'un coup : un script coupe pendant le telechargement ne fait
# rien, et une erreur n'arrete pas la session PowerShell de l'utilisateur.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'

    $base = 'https://github.com/Antttoine67/maxxer-releases/releases/latest/download'
    if ($env:MAXXER_INSTALL_URL) { $base = $env:MAXXER_INSTALL_URL.TrimEnd('/') }
    # Cles publiques de cli/crates/maxxer/maxxer.pub et maxxer-secours.pub.
    $cles = @(
        'RWRr3qicV4uQ0dG84LIBsDK83XOaVZr0xPKV2XxB10ppMVhBTql5XKrP',
        'RWQOuxTNru16TUAtR6/y8tvphmRnnzN7GagwADdqqhebeMBsjTjE87V3'
    )
    if ($env:MAXXER_INSTALL_PUBKEY) { $cles = @($env:MAXXER_INSTALL_PUBKEY) }

    if (-not ($base.StartsWith('https://') -or $base -match '^http://(127\.0\.0\.1|localhost):\d+(/[^@]*)?$')) {
        throw "maxxer: MAXXER_INSTALL_URL must start with https://"
    }

    # Windows x64 seulement ; Windows ARM et 32 bits : aucun binaire publie.
    $processeur = $env:PROCESSOR_ARCHITEW6432
    if (-not $processeur) { $processeur = $env:PROCESSOR_ARCHITECTURE }
    if ($processeur -ne 'AMD64') {
        throw "maxxer: No download available for Windows $processeur. Get help: https://github.com/Antttoine67/maxxer-releases/issues"
    }
    $cible = 'x86_64-pc-windows-msvc'
    $nom = "maxxer-$cible.exe"

    # PowerShell 5.1 n'active pas toujours TLS 1.2.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $temp = Join-Path ([IO.Path]::GetTempPath()) ("maxxer-" + [Guid]::NewGuid())
    New-Item -ItemType Directory -Path $temp | Out-Null
    try {
        Write-Host "Downloading $nom..."
        $binaire = Join-Path $temp $nom
        $sommes = Join-Path $temp 'SHA256SUMS'
        Invoke-WebRequest -UseBasicParsing -Uri "$base/$nom" -OutFile $binaire
        Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sommes

        $attendue = $null
        foreach ($ligne in Get-Content $sommes) {
            $parties = $ligne -split '\s+', 2
            if ($parties.Count -eq 2 -and $parties[1].TrimStart('*') -eq $nom) { $attendue = $parties[0] }
        }
        if (-not $attendue) { throw "maxxer: $nom is missing from SHA256SUMS. Nothing was installed." }
        $calculee = (Get-FileHash -Algorithm SHA256 -Path $binaire).Hash
        if ($calculee -ne $attendue) {
            throw "maxxer: SHA-256 checksum mismatch for $nom. Nothing was installed."
        }

        $minisign = Get-Command minisign -ErrorAction SilentlyContinue
        if ($minisign) {
            $signature = "$binaire.minisig"
            Invoke-WebRequest -UseBasicParsing -Uri "$base/$nom.minisig" -OutFile $signature
            $signee = $null
            foreach ($cle in $cles) {
                # PowerShell 5.1 ferait d'une ligne d'erreur de minisign une exception.
                $ErrorActionPreference = 'Continue'
                $commentaire = & $minisign.Source -V -Q -P $cle -m $binaire -x $signature 2>$null
                $code = $LASTEXITCODE
                $ErrorActionPreference = 'Stop'
                if ($code -eq 0) { $signee = "$commentaire".Trim(); break }
            }
            if (-not ($signee -like "maxxer * $cible")) {
                throw "maxxer: Invalid signature for $nom. Nothing was installed."
            }
            Write-Host "Signature verified: $signee."
        } else {
            Write-Host "minisign is missing. Only the SHA-256 checksum was verified."
        }

        # Essaye avant l'installation : un maxxer deja installe reste intact.
        # Une commande native qui echoue ne leve pas d'exception : $LASTEXITCODE.
        $ErrorActionPreference = 'Continue'
        $version = & $binaire --version 2>$null
        $code = $LASTEXITCODE
        $ErrorActionPreference = 'Stop'
        if ($code -ne 0 -or -not ("$version".Trim() -like 'maxxer *')) {
            throw "maxxer: $nom won't start on this system. Nothing was installed. Get help: https://github.com/Antttoine67/maxxer-releases/issues"
        }

        $dossier = Join-Path $env:LOCALAPPDATA 'maxxer'
        New-Item -ItemType Directory -Force -Path $dossier | Out-Null
        $cible_exe = Join-Path $dossier 'maxxer.exe'
        try {
            Move-Item -Force -Path $binaire -Destination $cible_exe
        } catch {
            throw "maxxer: Could not install maxxer in $dossier. Close maxxer if it is running and try again. Error: $_"
        }

        Write-Host "$("$version".Trim()) installed at $cible_exe."
        # Le registre directement : [Environment] developperait les %VARIABLES%
        # deja presentes dans le PATH et les y ecrirait en dur.
        $ajoute = $false
        $present = $false
        $registre = $null
        try {
            $registre = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
            $chemin = [string]$registre.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            foreach ($entree in $chemin -split ';') {
                if ([Environment]::ExpandEnvironmentVariables($entree).TrimEnd('\') -eq $dossier) { $present = $true }
            }
            if (-not $present -and -not $env:MAXXER_NO_MODIFY_PATH) {
                $nouveau = (@($chemin.TrimEnd(';'), $dossier) | Where-Object { $_ }) -join ';'
                $registre.SetValue('Path', $nouveau, [Microsoft.Win32.RegistryValueKind]::ExpandString)
                $ajoute = $true
                # Previent Windows du changement : les nouveaux terminaux le voient
                # sans fermer la session. Supprimer une variable absente suffit.
                [Environment]::SetEnvironmentVariable('MAXXER_PATH_REFRESH', $null, 'User')
            }
        } catch {
            Write-Host "Could not update your PATH: $_"
        } finally {
            if ($registre) { $registre.Close() }
        }
        Write-Host ""
        if ($present -or $ajoute) {
            # Ce terminal aussi, sans le rouvrir.
            if (-not (($env:Path -split ';') -contains $dossier)) { $env:Path = "$env:Path;$dossier" }
            if ($ajoute) { Write-Host "Added $dossier to your PATH. You can use maxxer in this terminal now. Restart other open terminals." }
        } else {
            Write-Host "$dossier is missing from your PATH. Add it in Windows settings (Edit environment variables for your account), then open a new terminal."
        }
        Write-Host "Windows SmartScreen may show an unknown publisher on first launch because maxxer has no paid signing certificate. minisign verifies updates."
        Write-Host ""
        Write-Host "Next step, run:"
        Write-Host "  maxxer login"
        Write-Host "It links this computer, then offers to send your usage."
        Write-Host "To see what would be sent first, run maxxer inspect."
        Write-Host "maxxer keeps itself up to date after each sync. To turn that off, run maxxer update off."
        Write-Host "Docs: https://usemaxxer.com/docs"
    } finally {
        Remove-Item -Recurse -Force -Path $temp -ErrorAction SilentlyContinue
    }
}
