# Separate installer process: the WinForms UI remains responsive.
param([Parameter(Mandatory=$true)][string]$RequestPath)
$ErrorActionPreference = 'Stop'
$progressPath = $RequestPath + '.progress.json'
$stage = $null
$downloadStage = $null
$lock = $null
$locked = $false
function Progress($percent, $message, $state = 'working') {
    $tmp = $progressPath + '.tmp'
    @{ percent = $percent; message = $message; state = $state } | ConvertTo-Json | Set-Content -LiteralPath $tmp -Encoding UTF8
    Move-Item -LiteralPath $tmp -Destination $progressPath -Force
}
function No-Links([string]$path) {
    $item = [IO.Path]::GetFullPath($path)
    while ($item) {
        if (Test-Path -LiteralPath $item) {
            if (((Get-Item -LiteralPath $item -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw "Link/junction not allowed: $item" }
        }
        $item = [IO.Path]::GetDirectoryName($item)
    }
}
function Safe-File([string]$root, [string]$relative) {
    if ([string]::IsNullOrWhiteSpace($relative) -or [IO.Path]::IsPathRooted($relative) -or $relative -match '[:\\<>"|?*\x00-\x1f]') { throw "Unsafe package path: $relative" }
    foreach ($part in $relative.Split('/')) {
        if ($part -eq '..' -or $part -eq '.' -or $part -eq '' -or $part.EndsWith('.') -or $part.EndsWith(' ') -or $part -match '^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])($|\.)') { throw "Unsafe package path: $relative" }
    }
    $path = Join-Path $root $relative
    No-Links $path
    return $path
}
function Hash([string]$path) { return (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() }
try {
    $request = Get-Content -LiteralPath $RequestPath -Raw -Encoding UTF8 | ConvertFrom-Json
    $version = [string]$request.version
    if ($version -notmatch '^(latest|[0-9]+(\.[0-9]+)*)$' -or [string]::IsNullOrWhiteSpace($env:APPDATA)) { throw 'Invalid version or missing APPDATA.' }
    $lock = New-Object Threading.Mutex($false, ('Local\PalmbeachCraft-install-' + $version.Replace('.', '')))
    try { $locked = $lock.WaitOne(0) } catch [Threading.AbandonedMutexException] { $locked = $true }
    if (-not $locked) { throw 'This version is already running or being installed.' }
    if (@(Get-Process -Name palmbeachcraft,pbc-server -ErrorAction SilentlyContinue).Count -gt 0) { throw 'Close the game and server before installing or repairing.' }
    $source = [IO.Path]::GetFullPath([string]$request.source)
    if ($null -ne $request.provider -and $request.provider.type -eq 'github') {
        . (Join-Path $PSScriptRoot 'Get-GamePackage.ps1')
        $downloadStage = Join-Path $env:APPDATA ('PalmbeachCraft/.download-' + [Guid]::NewGuid().ToString('N'))
        No-Links $downloadStage
        $source = Get-GamePackage $request $downloadStage
    }
    $base = Join-Path $env:APPDATA 'PalmbeachCraft'
    $target = Join-Path $base $version.Replace('.', '')
    No-Links $source
    No-Links $target
    if ($source.TrimEnd('\') -eq $target.TrimEnd('\')) { throw 'Choose an external package as the repair source, not the installed directory.' }
    $manifestPath = Join-Path $source 'game-build.json'
    No-Links $manifestPath
    foreach ($control in @('.game-version','.installed.json','.install-incomplete','game-build.json')) { No-Links (Join-Path $target $control) }
    $manifestText = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8
    $manifest = $manifestText | ConvertFrom-Json
    if ($manifest.schemaVersion -ne 1 -or $manifest.version -ne $version -or @($manifest.files).Count -eq 0) { throw 'Missing or incompatible package manifest. Rebuild the package.' }
    $marker = Join-Path $target '.game-version'
    if ((Test-Path -LiteralPath $marker) -and (Get-Content -LiteralPath $marker -Raw).Trim() -ne $version) { throw 'AppData version-folder collision.' }
    $seen = @{}
    [long]$total = 0
    foreach ($file in $manifest.files) {
        $path = [string]$file.path
        $null = Safe-File $source $path
        $null = Safe-File $target $path
        if ($seen.ContainsKey($path) -or $file.sha256 -notmatch '^[0-9a-fA-F]{64}$' -or [long]$file.size -lt 0) { throw "Invalid manifest entry: $path" }
        $seed = $path -match '^(resourcepacks/|mods/|inactive-shaderpacks/|settings\.json$)'
        $managed = $path -match '^(assets/|licenses/|palmbeachcraft\.exe$|pbc-server\.exe$|amd_fidelityfx_loader_vk\.dll$|amd_fidelityfx_upscaler_vk\.dll$|LICENSE$|README\.md$)'
        if (-not ($seed -or $managed)) { throw "Unsupported package file: $path" }
        if ([bool]$file.seedOnly -ne $seed) { throw "Invalid seed policy: $path" }
        $seen[$path] = $true
        $total += [long]$file.size
    }
    foreach ($required in @('palmbeachcraft.exe','pbc-server.exe','amd_fidelityfx_loader_vk.dll','amd_fidelityfx_upscaler_vk.dll','assets/shaders/voxel_shader.wesl')) {
        if (-not $seen.ContainsKey($required)) { throw "Manifest missing $required" }
    }
    [IO.Directory]::CreateDirectory($base) | Out-Null
    $drive = New-Object IO.DriveInfo([IO.Path]::GetPathRoot($base))
    if ($drive.AvailableFreeSpace -lt (2 * $total + 64MB)) { throw 'Insufficient free space for staging and installation.' }
    $stage = Join-Path $base ('.staging-' + [Guid]::NewGuid().ToString('N'))
    [IO.Directory]::CreateDirectory($stage) | Out-Null
    [long]$done = 0
    foreach ($file in $manifest.files) {
        $src = Safe-File $source $file.path
        $dst = Safe-File $stage $file.path
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
        [IO.File]::Copy($src, $dst, $false)
        if ((Get-Item -LiteralPath $dst).Length -ne [long]$file.size -or (Hash $dst) -ne $file.sha256.ToLowerInvariant()) { throw "Package verification failed: $($file.path)" }
        $done += [long]$file.size
        Progress ([int](45 * $done / [Math]::Max(1, $total))) "Sprawdzanie: $($file.path)"
    }
    [IO.Directory]::CreateDirectory($target) | Out-Null
    # Marker is set before modifications. An interrupted commit is not playable;
    # repair retries from a verified package. User data is never replaced/deleted.
    [IO.File]::WriteAllText((Join-Path $target '.install-incomplete'), $version)
    [IO.File]::WriteAllText($marker, $version)
    $done = 0
    foreach ($file in $manifest.files) {
        $src = Safe-File $stage $file.path
        $dst = Safe-File $target $file.path
        $exists = Test-Path -LiteralPath $dst -PathType Leaf
        if (-not ($file.seedOnly -and $exists)) {
            $same = $exists -and (Get-Item -LiteralPath $dst).Length -eq [long]$file.size -and (Hash $dst) -eq $file.sha256.ToLowerInvariant()
            if (-not $same) {
                [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
                $tmp = $dst + '.pbc-install-' + [Guid]::NewGuid().ToString('N')
                try {
                    [IO.File]::Copy($src, $tmp, $false)
                    if ((Hash $tmp) -ne $file.sha256.ToLowerInvariant()) { throw "Installed file verification failed: $($file.path)" }
                    if ($exists) { [IO.File]::Replace($tmp, $dst, $null) } else { [IO.File]::Move($tmp, $dst) }
                } finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force } }
            }
        }
        $done += [long]$file.size
        Progress (45 + [int](50 * $done / [Math]::Max(1, $total))) "Instalowanie: $($file.path)"
    }
    foreach ($directory in @('resourcepacks','mods','inactive-shaderpacks','saves','screenshots','debug_reports','benchmark-results')) {
        $dir = Join-Path $target $directory
        No-Links $dir
        [IO.Directory]::CreateDirectory($dir) | Out-Null
    }
    [IO.File]::WriteAllText((Join-Path $target 'game-build.json'), $manifestText)
    @{ version = $version; installedAt = [DateTime]::UtcNow.ToString('o') } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $target '.installed.json') -Encoding UTF8
    Remove-Item -LiteralPath (Join-Path $target '.install-incomplete') -Force
    Progress 100 'Zainstalowano. Mozesz uruchomic gre bez folderu zrodlowego.' 'complete'
} catch {
    try { Progress 0 $_.Exception.Message 'error' } catch { Write-Error 'Cannot write installer status.' }
    exit 1
} finally {
    if ($null -ne $downloadStage -and (Test-Path -LiteralPath $downloadStage)) { Remove-Item -LiteralPath $downloadStage -Recurse -Force -ErrorAction SilentlyContinue }
    if ($null -ne $stage -and (Test-Path -LiteralPath $stage)) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
    if ($locked) { $lock.ReleaseMutex() }
    if ($null -ne $lock) { $lock.Dispose() }
}
