$ErrorActionPreference = "Stop"

$Repo = "dethrandir/godot-runtime-mcp"
$BinName = "godot-runtime-mcp"
$TargetTriple = "x86_64-pc-windows-msvc"
$InstallDir = if ($env:GODOT_RUNTIME_MCP_INSTALL_DIR) {
    $env:GODOT_RUNTIME_MCP_INSTALL_DIR
} else {
    Join-Path $env:LOCALAPPDATA "godot-runtime-mcp\bin"
}

function Test-TruthyEnv {
    param([string]$Value)
    if ([string]::IsNullOrWhiteSpace($Value)) { return $false }
    return $Value -match '^(1|true|yes|on)$'
}

$NoInit = Test-TruthyEnv $env:GODOT_MCP_NO_INIT
$NoSetup = Test-TruthyEnv $env:GODOT_MCP_NO_SETUP
$NoSkill = Test-TruthyEnv $env:GODOT_MCP_NO_SKILL
$FromSource = Test-TruthyEnv $env:GODOT_MCP_FROM_SOURCE
$DryRun = Test-TruthyEnv $env:GODOT_MCP_DRY_RUN
$Agents = $env:GODOT_MCP_AGENTS

function Find-Cargo {
    $cmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $defaultCargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
    if (Test-Path $defaultCargo) { return $defaultCargo }
    return $null
}

function Find-ExistingBin {
    $localBin = Join-Path $InstallDir "$BinName.exe"
    if (Test-Path $localBin) { return $localBin }
    $cmd = Get-Command $BinName -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $cargoBin = Join-Path $env:USERPROFILE ".cargo\bin\$BinName.exe"
    if (Test-Path $cargoBin) { return $cargoBin }
    return $null
}

function Add-ToUserPath {
    param([string]$Dir)
    $currentUserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $parts = if ($currentUserPath) { $currentUserPath -split ';' | Where-Object { $_ -ne "" } } else { @() }
    $already = $parts | Where-Object { $_.TrimEnd('\') -ieq $Dir.TrimEnd('\') }
    if (-not $already) {
        $newPath = ($parts + $Dir) -join ';'
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        Write-Host "Added $Dir to user PATH."
    }
    $sessionParts = $env:Path -split ';'
    if (-not ($sessionParts | Where-Object { $_.TrimEnd('\') -ieq $Dir.TrimEnd('\') })) {
        $env:Path = "$Dir;$env:Path"
    }
}

$BinPath = $null

Write-Host "==> Step 1/4: Install $BinName"
if ($DryRun) {
    if (-not $FromSource) {
        Write-Host "[dry-run] Would try prebuilt release: https://github.com/$Repo/releases/latest/download/$BinName-$TargetTriple.zip -> $InstallDir\$BinName.exe"
        Write-Host "[dry-run] Would fall back to ``cargo install --git https://github.com/$Repo --locked`` if no release asset exists"
    } else {
        Write-Host "[dry-run] Would build from source via ``cargo install --git https://github.com/$Repo --locked``"
    }
    $BinPath = Find-ExistingBin
} else {
    $InstalledPrebuilt = $false
    if (-not $FromSource) {
        $ZipUrl = "https://github.com/$Repo/releases/latest/download/$BinName-$TargetTriple.zip"
        $TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("godot-mcp-" + [System.Guid]::NewGuid().ToString("N"))
        New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
        $ZipPath = Join-Path $TmpDir "$BinName.zip"
        $ExtractDir = Join-Path $TmpDir "extract"
        Write-Host "Checking prebuilt release for $TargetTriple..."
        try {
            Invoke-WebRequest -Uri $ZipUrl -OutFile $ZipPath -UseBasicParsing
            Expand-Archive -Path $ZipPath -DestinationPath $ExtractDir -Force
            $Exe = Get-ChildItem -Path $ExtractDir -Filter "$BinName.exe" -Recurse | Select-Object -First 1
            if ($Exe) {
                New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
                $DestExe = Join-Path $InstallDir "$BinName.exe"
                Copy-Item -Path $Exe.FullName -Destination $DestExe -Force
                Add-ToUserPath -Dir $InstallDir
                $BinPath = $DestExe
                $InstalledPrebuilt = $true
                Write-Host "Installed prebuilt binary to $BinPath"
            }
        } catch {
            Write-Host "Prebuilt release download unavailable ($($_.Exception.Message)); falling back to cargo install..."
        } finally {
            if (Test-Path $TmpDir) {
                Remove-Item -Path $TmpDir -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
    }

    if (-not $InstalledPrebuilt) {
        $CargoExe = Find-Cargo
        if (-not $CargoExe) {
            Write-Error @"
Rust toolchain (cargo) not found.
Install Rust from https://rustup.rs and re-run this installer.
"@
            exit 1
        }
        & $CargoExe install --git "https://github.com/$Repo" --locked
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
        $CargoBinDir = Join-Path $env:USERPROFILE ".cargo\bin"
        $Candidate = Join-Path $CargoBinDir "$BinName.exe"
        if (Test-Path $Candidate) {
            $BinPath = $Candidate
        } else {
            $Found = Get-Command $BinName -ErrorAction SilentlyContinue
            if ($Found) { $BinPath = $Found.Source }
        }
        if (-not $BinPath) {
            Write-Error "cargo install succeeded, but $BinName.exe was not found."
            exit 1
        }
        Write-Host "Installed binary from source to $BinPath"
    }
}

Write-Host "==> Step 2/4: Initialize Godot & display probe (init)"
if ($NoInit) {
    Write-Host "Skipped (GODOT_MCP_NO_INIT)."
} elseif ($DryRun) {
    $CmdLabel = if ($BinPath) { $BinPath } else { $BinName }
    Write-Host "[dry-run] Would run: $CmdLabel init --non-interactive --skip-setup"
} else {
    try {
        & $BinPath init --non-interactive --skip-setup
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "$BinName init exited with code $LASTEXITCODE (Godot 4 may not be installed or Windows v1.1 display backend is not yet active). Continuing setup."
        }
    } catch {
        Write-Warning "$BinName init did not complete ($($_.Exception.Message)). Continuing setup."
    }
}

Write-Host "==> Step 3/4: Configure coding agents (setup)"
if ($NoSetup) {
    Write-Host "Skipped (GODOT_MCP_NO_SETUP)."
} else {
    $SetupArgs = @("setup")
    if (-not [string]::IsNullOrWhiteSpace($Agents)) {
        $SetupArgs += @("--agents", $Agents)
    } else {
        $SetupArgs += "--all"
    }
    if ($DryRun) {
        $SetupArgs += "--dry-run"
        if ($BinPath -and (Test-Path $BinPath)) {
            & $BinPath @SetupArgs
        } else {
            Write-Host "[dry-run] Would run: $BinName $($SetupArgs -join ' ')"
        }
    } else {
        & $BinPath @SetupArgs
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    }
}

Write-Host "==> Step 4/4: Install companion agent skill"
if ($NoSkill) {
    Write-Host "Skipped (GODOT_MCP_NO_SKILL)."
} elseif ($DryRun) {
    if (Get-Command npx -ErrorAction SilentlyContinue) {
        Write-Host "[dry-run] Would run: npx -y skills add $Repo -g -y"
    } else {
        Write-Host "[dry-run] Optional: install Node.js/npx to run ``npx skills add $Repo``"
    }
} else {
    $NpxCmd = Get-Command npx -ErrorAction SilentlyContinue
    if ($NpxCmd) {
        try {
            & $NpxCmd.Source -y skills add $Repo -g -y
            if ($LASTEXITCODE -ne 0) {
                Write-Warning "``npx skills add $Repo`` failed (exit $LASTEXITCODE). You can retry later."
            }
        } catch {
            Write-Warning "``npx skills add $Repo`` failed ($($_.Exception.Message)). You can retry later."
        }
    } else {
        Write-Host "Optional: install the companion skill later with ``npx skills add $Repo`` (requires Node.js/npx)."
    }
}

Write-Host ""
Write-Host "Summary:"
if ($BinPath) {
    Write-Host "  Binary: $BinPath"
} else {
    Write-Host "  Binary target: $InstallDir\$BinName.exe"
}
Write-Host "  Check environment: $BinName doctor"
Write-Host "  Re-run agent setup anytime: $BinName setup --all"
