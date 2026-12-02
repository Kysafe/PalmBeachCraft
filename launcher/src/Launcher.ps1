# Windows PowerShell 5.1 / Windows Forms. No Python or Rust needed on the player's PC.
$ErrorActionPreference = 'Stop'
# Source checkout uses src/; distributed and installed launchers remain flat.
$launcherRoot = $PSScriptRoot
if (-not (Test-Path -LiteralPath (Join-Path $launcherRoot 'versions.json'))) {
    $launcherRoot = Split-Path -Parent $PSScriptRoot
}
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

function Read-Catalog {
    $catalog = Get-Content -LiteralPath (Join-Path $launcherRoot 'versions.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($catalog.schemaVersion -ne 1 -or @($catalog.versions).Count -eq 0) { throw 'Invalid versions.json schema.' }
    $ids = @{}
    $folders = @{}
    foreach ($entry in $catalog.versions) {
        if ($entry.id -notmatch '^(latest|[0-9]+(\.[0-9]+)*)$') { throw 'Invalid numeric game version.' }
        if ([string]::IsNullOrWhiteSpace($entry.label)) { throw 'Missing version label.' }
        $folder = $entry.id.Replace('.', '')
        if ($ids.ContainsKey($entry.id) -or $folders.ContainsKey($folder)) { throw 'Duplicate version or AppData folder collision.' }
        if ($entry.source.type -notin @('local','github')) { throw 'Unsupported source provider.' }
        if ([string]::IsNullOrWhiteSpace($entry.source.path)) { throw 'Missing local source path.' }
        $ids[$entry.id] = $true
        $folders[$folder] = $true
    }
    return @($catalog.versions)
}

try {
    $versions = @(Read-Catalog)
    if ([string]::IsNullOrWhiteSpace($env:APPDATA)) { throw 'APPDATA is not set.' }
    $launcherData = Join-Path $env:APPDATA 'PalmbeachCraft\Launcher'
    [IO.Directory]::CreateDirectory($launcherData) | Out-Null
    $configFile = Join-Path $launcherData 'settings.json'
    $script:sources = @{}
    $savedVersion = ''
    if (Test-Path -LiteralPath $configFile) {
        try {
            $saved = Get-Content -LiteralPath $configFile -Raw -Encoding UTF8 | ConvertFrom-Json
            $savedVersion = [string]$saved.selectedVersion
            if ($null -ne $saved.sources) {
                foreach ($property in $saved.sources.PSObject.Properties) { $script:sources[$property.Name] = [string]$property.Value }
            }
        } catch { Write-Warning "Ignoring unreadable launcher settings: $_" }
    }
} catch {
    [System.Windows.Forms.MessageBox]::Show($_.Exception.Message, 'PalmBeachCraft Launcher') | Out-Null
    exit 1
}

$bg = [Drawing.Color]::FromArgb(12, 21, 29)
$panelColor = [Drawing.Color]::FromArgb(22, 36, 46)
$muted = [Drawing.Color]::FromArgb(157, 181, 192)
$accent = [Drawing.Color]::FromArgb(69, 215, 197)
$form = New-Object Windows.Forms.Form
$form.Text = 'PalmBeachCraft Launcher'
$windowIcon = $null
$iconPath = Join-Path $launcherRoot 'Icon.ico'
if (Test-Path -LiteralPath $iconPath) {
    $windowIcon = New-Object Drawing.Icon($iconPath)
    $form.Icon = $windowIcon
}
$form.ClientSize = New-Object Drawing.Size(760, 520)
$form.StartPosition = 'CenterScreen'
$form.FormBorderStyle = 'FixedDialog'
$form.MaximizeBox = $false
$form.BackColor = $bg
$form.ForeColor = [Drawing.Color]::White
$form.Font = New-Object Drawing.Font('Segoe UI', 10)
$form.AutoScaleMode = 'Dpi'

function Label-Control($text, $x, $y, $w, $h, $size, $color) {
    $control = New-Object Windows.Forms.Label
    $control.Text = $text
    $control.SetBounds($x, $y, $w, $h)
    $control.Font = New-Object Drawing.Font('Segoe UI', $size)
    $control.ForeColor = $color
    $form.Controls.Add($control)
    return $control
}
function Button-Control($text, $x, $y, $w, $h) {
    $control = New-Object Windows.Forms.Button
    $control.Text = $text
    $control.SetBounds($x, $y, $w, $h)
    $control.FlatStyle = 'Flat'
    $control.BackColor = $panelColor
    $control.ForeColor = [Drawing.Color]::White
    $control.Cursor = [Windows.Forms.Cursors]::Hand
    $form.Controls.Add($control)
    return $control
}

$null = Label-Control 'PALMBEACHCRAFT' 32 25 695 54 28 $accent
$null = Label-Control 'Twoj swiat. Twoja wersja.' 35 85 680 30 12 $muted
$null = Label-Control 'WERSJA GRY' 35 145 400 22 9 $muted
$versionBox = New-Object Windows.Forms.ComboBox
$versionBox.SetBounds(35, 173, 690, 32)
$versionBox.DropDownStyle = 'DropDownList'
foreach ($version in $versions) { $versionBox.Items.Add([string]$version.label) | Out-Null }
$form.Controls.Add($versionBox)
$null = Label-Control 'FOLDER EXE (np. target/release)' 35 226 400 22 9 $muted
$sourceText = New-Object Windows.Forms.TextBox
$sourceText.SetBounds(35, 252, 540, 30)
$sourceText.ReadOnly = $true
$sourceText.BackColor = $panelColor
$sourceText.ForeColor = [Drawing.Color]::White
$form.Controls.Add($sourceText)
$browse = Button-Control 'Zmien folder' 590 250 135 34
$profileCheck = New-Object Windows.Forms.CheckBox
$profileCheck.Text = 'Profilowanie CPU / log chunkow'
$profileCheck.SetBounds(35, 300, 290, 27)
$form.Controls.Add($profileCheck)
$repair = Button-Control 'Aktualizuj' 335 296 90 34
$openData = Button-Control 'Folder danych' 435 296 140 34
$openLogs = Button-Control 'Logi' 590 296 135 34
$status = Label-Control '' 35 344 690 62 10 $muted
$progressBar = New-Object Windows.Forms.ProgressBar
$progressBar.SetBounds(35, 405, 690, 6)
$form.Controls.Add($progressBar)
$play = Button-Control 'GRAJ' 35 415 690 60
$play.BackColor = $accent
$play.ForeColor = $bg
$play.Font = New-Object Drawing.Font('Segoe UI', 16, [Drawing.FontStyle]::Bold)
$null = Label-Control 'TEST BUILD  /  zasoby GitHub  /  lokalne EXE lub paczka HTTPS' 35 487 690 22 9 $muted
$script:gameProcess = $null
$script:installProcess = $null
$script:installRequest = $null
$script:gameLock = $null

function Selected-Version { return $versions[$versionBox.SelectedIndex] }
function Source-Path($version) {
    if ($script:sources.ContainsKey($version.id)) { return $script:sources[$version.id] }
    if ([IO.Path]::IsPathRooted($version.source.path)) { return [IO.Path]::GetFullPath($version.source.path) }
    return [IO.Path]::GetFullPath((Join-Path $launcherRoot $version.source.path))
}
function Data-Path($version) { return Join-Path $env:APPDATA ('PalmbeachCraft\' + $version.id.Replace('.', '')) }
function Save-Settings {
    $data = @{ selectedVersion = (Selected-Version).id; sources = $script:sources }
    $temporary = $configFile + '.tmp'
    $data | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $temporary -Encoding UTF8
    Move-Item -LiteralPath $temporary -Destination $configFile -Force
}
function Is-Installed($version) {
    $target = Data-Path $version
    if (Test-Path -LiteralPath (Join-Path $target '.install-incomplete')) { return $false }
    try {
        $receipt = Get-Content -LiteralPath (Join-Path $target '.installed.json') -Raw -Encoding UTF8 | ConvertFrom-Json
        if ($receipt.version -ne $version.id) { return $false }
        foreach ($file in @('palmbeachcraft.exe','pbc-server.exe','amd_fidelityfx_loader_vk.dll','amd_fidelityfx_upscaler_vk.dll','assets\shaders\voxel_shader.wesl','game-build.json')) {
            if (-not (Test-Path -LiteralPath (Join-Path $target $file) -PathType Leaf)) { return $false }
        }
        return $true
    } catch { return $false }
}
function Set-Busy($busy) {
    $play.Enabled = -not $busy
    $browse.Enabled = -not $busy
    $repair.Enabled = -not $busy
    $versionBox.Enabled = -not $busy
}
function Update-Selection {
    $version = Selected-Version
    $sourceText.Text = Source-Path $version
    if ($version.source.type -eq 'github' -and $version.source.binaries.type -eq 'https-zip') {
        $sourceText.Text = 'EXE: paczka HTTPS skonfigurowana w versions.json'
    }
    $installed = Is-Installed $version
    if ($installed) {
        $play.Text = 'GRAJ'
        $status.Text = "Zainstalowano: $(Data-Path $version)`r`nGra dziala offline. Aktualizuj ponownie pobiera zasoby i kopiuje EXE."
    } else {
        $play.Text = 'ZAINSTALUJ'
        $status.Text = "Cel instalacji: $(Data-Path $version)`r`nEXE: wybrany folder lub HTTPS. Zasoby: $($version.source.repository) / $($version.source.ref)."
    }
}
function Install-LauncherShortcut {
    foreach ($file in @('Launcher.cmd','Launcher.ps1','Install-Game.ps1','Get-GamePackage.ps1','Icon.ico')) {
        $from = Join-Path $PSScriptRoot $file
        if ($file -in @('Launcher.cmd','Icon.ico')) { $from = Join-Path $launcherRoot $file }
        $to = Join-Path $launcherData $file
        if ([IO.Path]::GetFullPath($from) -ne [IO.Path]::GetFullPath($to)) { Copy-Item -LiteralPath $from -Destination $to -Force }
    }
    $catalogEntries = @()
    foreach ($entry in $versions) {
        $sourceConfig = $entry.source | ConvertTo-Json -Depth 8 | ConvertFrom-Json
        $sourceConfig.path = Source-Path $entry
        $catalogEntries += @{ id = $entry.id; label = $entry.label; source = $sourceConfig }
    }
    @{ schemaVersion = 1; versions = $catalogEntries } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $launcherData 'versions.json') -Encoding UTF8
    $programs = [Environment]::GetFolderPath('Programs')
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut((Join-Path $programs 'PalmBeachCraft.lnk'))
    $shortcut.TargetPath = Join-Path $launcherData 'Launcher.cmd'
    $shortcut.WorkingDirectory = $launcherData
    $shortcut.Description = 'PalmBeachCraft Launcher'
    $shortcut.IconLocation = (Join-Path $launcherData 'Icon.ico') + ',0'
    $shortcut.Save()
    [Runtime.InteropServices.Marshal]::ReleaseComObject($shortcut) | Out-Null
    [Runtime.InteropServices.Marshal]::ReleaseComObject($shell) | Out-Null
}
function Begin-Install {
    Save-Settings
    $script:installRequest = Join-Path $launcherData ('install-' + [Guid]::NewGuid().ToString('N') + '.json')
    @{ version = (Selected-Version).id; source = (Source-Path (Selected-Version)); provider = (Selected-Version).source } | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $script:installRequest -Encoding UTF8
    $installer = (Join-Path $PSScriptRoot 'Install-Game.ps1').Replace("'", "''")
    $requestArg = $script:installRequest.Replace("'", "''")
    $command = "& '$installer' -RequestPath '$requestArg'"
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
    $script:installProcess = Start-Process -FilePath 'powershell.exe' -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-EncodedCommand',$encoded) -WindowStyle Hidden -PassThru
    Set-Busy $true
    $progressBar.Value = 0
    $play.Text = 'INSTALOWANIE...'
    $status.Text = 'Sprawdzanie paczki i miejsca na dysku...'
}
function Show-Error($errorObject) {
    $status.Text = [string]$errorObject
    [Windows.Forms.MessageBox]::Show([string]$errorObject, 'PalmBeachCraft Launcher', 'OK', 'Error') | Out-Null
}
$versionBox.add_SelectedIndexChanged({ Update-Selection })
$versionBox.SelectedIndex = 0
for ($i = 0; $i -lt $versions.Count; $i++) {
    if ($versions[$i].id -eq $savedVersion) { $versionBox.SelectedIndex = $i }
}
$browse.add_Click({
    $dialog = New-Object Windows.Forms.FolderBrowserDialog
    $dialog.Description = 'Wybierz folder z palmbeachcraft.exe i pbc-server.exe (np. target/release).'
    if (Test-Path -LiteralPath (Source-Path (Selected-Version))) { $dialog.SelectedPath = Source-Path (Selected-Version) }
    if ($dialog.ShowDialog() -eq 'OK') {
        try {
            $script:sources[(Selected-Version).id] = $dialog.SelectedPath
            Save-Settings
            Update-Selection
        } catch { Show-Error $_.Exception.Message }
    }
    $dialog.Dispose()
})
$openData.add_Click({
    try {
        $path = Data-Path (Selected-Version)
        [IO.Directory]::CreateDirectory($path) | Out-Null
        Start-Process -FilePath $path
    } catch { Show-Error $_.Exception.Message }
})
$openLogs.add_Click({
    try {
        $path = Join-Path (Data-Path (Selected-Version)) 'debug_reports'
        [IO.Directory]::CreateDirectory($path) | Out-Null
        Start-Process -FilePath $path
    } catch { Show-Error $_.Exception.Message }
})
$repair.add_Click({
    try { Begin-Install } catch { Set-Busy $false; Show-Error $_.Exception.Message }
})
$play.add_Click({
    try {
        $version = Selected-Version
        if (-not (Is-Installed $version)) { Begin-Install; return }
        $target = Data-Path $version
        $script:gameLock = New-Object Threading.Mutex($false, ('Local\PalmbeachCraft-install-' + $version.id.Replace('.', '')))
        $acquired = $false
        try { $acquired = $script:gameLock.WaitOne(0) } catch [Threading.AbandonedMutexException] { $acquired = $true }
        if (-not $acquired) { $script:gameLock.Dispose(); $script:gameLock = $null; throw 'Ta wersja jest juz uruchomiona lub instalowana.' }
        if (-not (Is-Installed $version)) { throw 'Instalacja nie jest kompletna. Uzyj Aktualizuj.' }
        if (@(Get-Process -Name palmbeachcraft,pbc-server -ErrorAction SilentlyContinue).Count -gt 0) { throw 'Zamknij poprzednia gre/serwer przed uruchomieniem kolejnej instancji.' }
        Save-Settings
        $options = @{ FilePath = (Join-Path $target 'palmbeachcraft.exe'); WorkingDirectory = $target; PassThru = $true }
        if ($profileCheck.Checked) { $options.ArgumentList = '--profile-cpu' }
        $oldRoot = $env:PBC_DATA_DIR
        $oldProfile = $env:PBC_CPU_PROFILE
        try {
            $env:PBC_DATA_DIR = $target # Keep latest isolated from the numeric version compiled into the EXE.
            Remove-Item Env:PBC_CPU_PROFILE -ErrorAction SilentlyContinue
            $script:gameProcess = Start-Process @options
        } finally {
            $env:PBC_DATA_DIR = $oldRoot
            $env:PBC_CPU_PROFILE = $oldProfile
        }
        Set-Busy $true
        $play.Text = 'GRA URUCHOMIONA'
        $status.Text = "Gra uruchomiona z: $target"
    } catch {
        if ($null -ne $script:gameLock) { $script:gameLock.ReleaseMutex(); $script:gameLock.Dispose(); $script:gameLock = $null }
        Show-Error $_.Exception.Message
    }
})
$timer = New-Object Windows.Forms.Timer
$timer.Interval = 1000
$timer.add_Tick({
    if ($null -ne $script:installProcess) {
        $result = $null
        try {
            $result = Get-Content -LiteralPath ($script:installRequest + '.progress.json') -Raw -Encoding UTF8 | ConvertFrom-Json
            $progressBar.Value = [Math]::Max(0, [Math]::Min(100, [int]$result.percent))
            $status.Text = [string]$result.message
        } catch { } # Status file may briefly be renamed/replaced by the installer.
        if ($script:installProcess.HasExited) {
            $code = $script:installProcess.ExitCode
            $script:installProcess.Dispose()
            $script:installProcess = $null
            Set-Busy $false
            Update-Selection
            if ($code -ne 0 -or -not (Is-Installed (Selected-Version))) {
                if ($null -ne $result -and $result.state -eq 'error') { Show-Error $result.message }
                else { Show-Error "Instalacja przerwana (kod $code). Wybierz poprawna paczke i ponow instalacje." }
            } else {
                try {
                    Install-LauncherShortcut
                    $status.Text = 'Zainstalowano gre i launcher w AppData. Skrot: Menu Start / PalmBeachCraft.'
                } catch {
                    $status.Text = "Gra zainstalowana, ale skrot/launcher nie zostal zapisany: $($_.Exception.Message)"
                }
            }
            foreach ($suffix in @('', '.progress.json', '.progress.json.tmp')) {
                Remove-Item -LiteralPath ($script:installRequest + $suffix) -Force -ErrorAction SilentlyContinue
            }
            $script:installRequest = $null
        }
    }
    if ($null -ne $script:gameProcess -and $script:gameProcess.HasExited) {
        $code = $script:gameProcess.ExitCode
        $script:gameProcess.Dispose()
        $script:gameProcess = $null
        if ($null -ne $script:gameLock) { $script:gameLock.ReleaseMutex(); $script:gameLock.Dispose(); $script:gameLock = $null }
        Set-Busy $false
        Update-Selection
        $status.Text = "Gra zakonczona (kod $code). Mozesz uruchomic ja ponownie."
    }
})
$timer.Start()
$form.add_FormClosing({ param($sender, $eventArgs)
    if ($null -ne $script:installProcess) {
        $eventArgs.Cancel = $true
        $status.Text = 'Poczekaj na zakonczenie instalacji. Nie zamykaj procesu podczas kopiowania.'
    }
})
$form.add_FormClosed({ $timer.Stop(); $timer.Dispose() })
[Windows.Forms.Application]::Run($form)
$form.Dispose()

if ($null -ne $windowIcon) { $windowIcon.Dispose() }
