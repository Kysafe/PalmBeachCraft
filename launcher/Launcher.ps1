# Windows PowerShell 5.1 / Windows Forms. No Python or Rust needed on the player's PC.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

function Read-Catalog {
    $catalog = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'versions.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($catalog.schemaVersion -ne 1 -or @($catalog.versions).Count -eq 0) { throw 'Invalid versions.json schema.' }
    $ids = @{}
    $folders = @{}
    foreach ($entry in $catalog.versions) {
        if ($entry.id -notmatch '^\d+(\.\d+)*$') { throw 'Invalid numeric game version.' }
        if ([string]::IsNullOrWhiteSpace($entry.label)) { throw 'Missing version label.' }
        $folder = $entry.id.Replace('.', '')
        if ($ids.ContainsKey($entry.id) -or $folders.ContainsKey($folder)) { throw 'Duplicate version or AppData folder collision.' }
        if ($entry.source.type -ne 'local') { throw 'This launcher supports local sources only. Downloads are not implemented yet.' }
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
$null = Label-Control 'LOKALNE ZRODLO PLIKOW' 35 226 400 22 9 $muted
$sourceText = New-Object Windows.Forms.TextBox
$sourceText.SetBounds(35, 252, 540, 30)
$sourceText.ReadOnly = $true
$sourceText.BackColor = $panelColor
$sourceText.ForeColor = [Drawing.Color]::White
$form.Controls.Add($sourceText)
$browse = Button-Control 'Zmien folder' 590 250 135 34
$profileCheck = New-Object Windows.Forms.CheckBox
$profileCheck.Text = 'Profilowanie CPU / log chunkow'
$profileCheck.SetBounds(35, 300, 355, 27)
$form.Controls.Add($profileCheck)
$openData = Button-Control 'Folder danych' 435 296 140 34
$openLogs = Button-Control 'Logi' 590 296 135 34
$status = Label-Control '' 35 344 690 62 10 $muted
$play = Button-Control 'GRAJ' 35 415 690 60
$play.BackColor = $accent
$play.ForeColor = $bg
$play.Font = New-Object Drawing.Font('Segoe UI', 16, [Drawing.FontStyle]::Bold)
$null = Label-Control 'LOCAL PREVIEW  /  jedna dostepna wersja  /  bez pobierania z sieci' 35 487 690 22 9 $muted
$script:gameProcess = $null

function Selected-Version { return $versions[$versionBox.SelectedIndex] }
function Source-Path($version) {
    if ($script:sources.ContainsKey($version.id)) { return $script:sources[$version.id] }
    if ([IO.Path]::IsPathRooted($version.source.path)) { return [IO.Path]::GetFullPath($version.source.path) }
    return [IO.Path]::GetFullPath((Join-Path $PSScriptRoot $version.source.path))
}
function Data-Path($version) { return Join-Path $env:APPDATA ('PalmbeachCraft\' + $version.id.Replace('.', '')) }
function Save-Settings {
    $data = @{ selectedVersion = (Selected-Version).id; sources = $script:sources }
    $temporary = $configFile + '.tmp'
    $data | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $temporary -Encoding UTF8
    Move-Item -LiteralPath $temporary -Destination $configFile -Force
}
function Update-Selection {
    $version = Selected-Version
    $source = Source-Path $version
    $sourceText.Text = $source
    $status.Text = "Dane: $(Data-Path $version)`r`nGra skopiuje zasoby przy uruchomieniu. Pierwszy start moze potrwac dluzej."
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
    $dialog.Description = 'Wybierz pelna paczke gry: EXE, assets, DLL i paczki tekstur.'
    if (Test-Path -LiteralPath $sourceText.Text) { $dialog.SelectedPath = $sourceText.Text }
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
$play.add_Click({
    try {
        $version = Selected-Version
        $source = Source-Path $version
        foreach ($file in @('palmbeachcraft.exe', 'pbc-server.exe', 'assets\shaders\voxel_shader.wesl', 'amd_fidelityfx_loader_vk.dll', 'amd_fidelityfx_upscaler_vk.dll')) {
            if (-not (Test-Path -LiteralPath (Join-Path $source $file) -PathType Leaf)) { throw "Brak pliku: $file`r`nWybierz kompletna paczke utworzona przez tools/package_portable.py." }
        }
        $buildInfo = Join-Path $source 'game-build.json'
        if (-not (Test-Path -LiteralPath $buildInfo)) { throw 'Brak game-build.json. Utworz nowa paczke narzedziem package_portable.py.' }
        $build = Get-Content -LiteralPath $buildInfo -Raw -Encoding UTF8 | ConvertFrom-Json
        if ($build.version -ne $version.id) { throw "Wybrano $($version.id), lecz paczka deklaruje $($build.version)." }
        Save-Settings
        $options = @{ FilePath = (Join-Path $source 'palmbeachcraft.exe'); WorkingDirectory = $source; PassThru = $true }
        if ($profileCheck.Checked) { $options.ArgumentList = '--profile-cpu' }
        # Avoid inherited development overrides redirecting this version's saves.
        $oldRoot = $env:PBC_DATA_DIR
        $oldProfile = $env:PBC_CPU_PROFILE
        try {
            Remove-Item Env:PBC_DATA_DIR -ErrorAction SilentlyContinue
            Remove-Item Env:PBC_CPU_PROFILE -ErrorAction SilentlyContinue
            $script:gameProcess = Start-Process @options
        } finally {
            $env:PBC_DATA_DIR = $oldRoot
            $env:PBC_CPU_PROFILE = $oldProfile
        }
        $play.Enabled = $false
        $browse.Enabled = $false
        $versionBox.Enabled = $false
        $play.Text = 'GRA URUCHOMIONA'
        $status.Text = 'Gra dziala. Zasoby i zapisy sa w katalogu wersji w AppData.'
    } catch { Show-Error $_.Exception.Message }
})
$timer = New-Object Windows.Forms.Timer
$timer.Interval = 1000
$timer.add_Tick({
    if ($null -ne $script:gameProcess -and $script:gameProcess.HasExited) {
        $code = $script:gameProcess.ExitCode
        $script:gameProcess.Dispose()
        $script:gameProcess = $null
        $play.Enabled = $true
        $browse.Enabled = $true
        $versionBox.Enabled = $true
        $play.Text = 'GRAJ'
        $status.Text = "Gra zakonczona (kod $code). Mozesz uruchomic ja ponownie."
    }
})
$timer.Start()
$form.add_FormClosed({ $timer.Stop(); $timer.Dispose() })
[Windows.Forms.Application]::Run($form)
$form.Dispose()
