# Dot-sourced by the installer. Downloads never run downloaded scripts.
function Download-File($url, $destination) {
    if (-not ([uri]$url).IsAbsoluteUri -or ([uri]$url).Scheme -ne 'https') { throw 'Only HTTPS downloads are supported.' }
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $destination -TimeoutSec 300 -UserAgent 'PalmBeachCraft-Launcher' | Out-Null
}
function Extract-Selected($archive, $destination, $repositoryArchive) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        $seen = @{}
        [long]$total = 0
        foreach ($entry in $zip.Entries) {
            $name = $entry.FullName
            if ($repositoryArchive) {
                $slash = $name.IndexOf('/')
                if ($slash -lt 0) { continue }
                $name = $name.Substring($slash + 1)
            }
            if (-not $name -or $name.EndsWith('/')) { continue }
            if ($repositoryArchive) {
                if ($name -notmatch '^(assets/|licenses/|resourcepacks/|mods/|inactive-shaderpacks/|LICENSE$|README\.md$|vendor/amd_fidelityfx/(amd_fidelityfx_loader_vk\.dll|amd_fidelityfx_upscaler_vk\.dll|LICENSE\.txt)$)') { continue }
                if ($name -eq 'vendor/amd_fidelityfx/LICENSE.txt') { $name = 'licenses/AMD-FidelityFX.txt' }
                elseif ($name.StartsWith('vendor/amd_fidelityfx/')) { $name = $name.Substring('vendor/amd_fidelityfx/'.Length) }
            } elseif ($name -notin @('palmbeachcraft.exe','pbc-server.exe')) { continue }
            $dst = Safe-File $destination $name
            if ($seen.ContainsKey($name)) { throw "Duplicate archive path: $name" }
            $seen[$name] = $true
            $total += $entry.Length
            if ($total -gt 8GB -or $seen.Count -gt 100000) { throw 'Archive exceeds extraction limits.' }
            $drive = New-Object IO.DriveInfo([IO.Path]::GetPathRoot($destination))
            if ($drive.AvailableFreeSpace -lt ($entry.Length + 64MB)) { throw 'Insufficient disk space for extraction.' }
            [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dst, $false)
        }
    } finally { $zip.Dispose() }
}
function Get-GamePackage($request, $workspace) {
    $provider = $request.provider
    if ($provider.repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$' -or [string]::IsNullOrWhiteSpace($provider.ref)) { throw 'Invalid GitHub repository/ref.' }
    [IO.Directory]::CreateDirectory($workspace) | Out-Null
    $package = Join-Path $workspace 'package'
    [IO.Directory]::CreateDirectory($package) | Out-Null
    # Validate local executables before spending time on downloads.
    if ($provider.binaries.type -eq 'local') {
        foreach ($name in @('palmbeachcraft.exe','pbc-server.exe')) {
            $src = Safe-File ([string]$request.source) $name
            if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { throw "Missing $name. Choose target/release containing both built EXEs." }
            [IO.File]::Copy($src, (Join-Path $package $name), $false)
        }
    } elseif ($provider.binaries.type -eq 'https-zip') {
        if ($provider.binaries.sha256 -notmatch '^[a-fA-F0-9]{64}$') { throw 'Binary ZIP requires a trusted SHA256 in versions.json.' }
        Progress 0 'Pobieranie paczki EXE...'
        $binaryZip = Join-Path $workspace 'binaries.zip'
        Download-File $provider.binaries.url $binaryZip
        if ((Hash $binaryZip) -ne $provider.binaries.sha256) { throw 'Binary ZIP checksum mismatch (possibly a Google Drive HTML confirmation page).' }
        Extract-Selected $binaryZip $package $false
    } else { throw 'Unsupported binary provider.' }
    Progress 0 'Ustalanie commita zasobow GitHub...'
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $ref = [uri]::EscapeDataString([string]$provider.ref)
    $commit = Invoke-RestMethod -Uri "https://api.github.com/repos/$($provider.repository)/commits/$ref" -Headers @{ 'User-Agent' = 'PalmBeachCraft-Launcher' } -TimeoutSec 60
    if ($commit.sha -notmatch '^[a-f0-9]{40}$') { throw 'GitHub returned an invalid commit.' }
    Progress 0 "Pobieranie zasobow: $($provider.ref) / $($commit.sha)..."
    $archive = Join-Path $workspace 'resources.zip'
    Download-File "https://codeload.github.com/$($provider.repository)/zip/$($commit.sha)" $archive
    Extract-Selected $archive $package $true
    $files = @()
    foreach ($file in Get-ChildItem -LiteralPath $package -Recurse -File) {
        $relative = $file.FullName.Substring($package.Length + 1).Replace('\','/')
        $files += @{ path = $relative; size = $file.Length; sha256 = (Hash $file.FullName); seedOnly = ($relative -match '^(resourcepacks/|mods/|inactive-shaderpacks/)') }
    }
    @{ schemaVersion = 1; version = $request.version; resourceCommit = $commit.sha; files = $files } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $package 'game-build.json') -Encoding UTF8
    return $package
}
