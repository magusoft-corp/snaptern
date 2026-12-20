param(
    [Parameter(Mandatory)][ValidateSet('zip', 'msi')][string]$Format,
    [Parameter(Mandatory)][string]$Payload,
    [Parameter(Mandatory)][string]$OutputPrefix,
    [Parameter(Mandatory)][ValidateSet('x64', 'arm64')][string]$Arch,
    [Parameter(Mandatory)][string]$Version
)
$ErrorActionPreference = 'Stop'

$Payload = (Resolve-Path -LiteralPath $Payload).Path
$OutputPrefix = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputPrefix)

$TempDir = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP ([guid]::NewGuid().ToString()))
try {
    $Output = Join-Path $TempDir.FullName "Snaptern.$Format"
    if ($Format -eq 'zip') {
        # Extract into a single folder named like the archive.
        $Root = Join-Path $TempDir.FullName (Split-Path -Leaf $OutputPrefix)
        Copy-Item -LiteralPath $Payload -Destination $Root -Recurse
        # Compress files in parallel while keeping standard ZIP/Deflate for Explorer
        # and the in-app updater. Local builds without 7-Zip still work.
        $SevenZip = Get-Command 7z.exe -CommandType Application -ErrorAction SilentlyContinue
        if (!$SevenZip) {
            $SevenZip = Get-Command "$env:ProgramFiles/7-Zip/7z.exe" -CommandType Application -ErrorAction SilentlyContinue
        }
        if ($SevenZip) {
            & $SevenZip.Source a -tzip -mm=Deflate -mx=1 -mmt=6 $Output $Root
            if ($LASTEXITCODE -ne 0) { throw "7-Zip failed with exit code $LASTEXITCODE" }
        } else {
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            [System.IO.Compression.ZipFile]::CreateFromDirectory($Root, $Output, [System.IO.Compression.CompressionLevel]::Optimal, $true)
        }
    } else {
        # Windows Installer uses a numeric major.minor.patch version.
        $MsiVersion = ($Version -split '[-+]', 2)[0]
        if ($MsiVersion -notmatch '^\d+\.\d+\.\d+$') {
            throw "Invalid MSI version: $MsiVersion"
        }
        $Parts = $MsiVersion.Split('.')
        if ([int]$Parts[0] -gt 255 -or [int]$Parts[1] -gt 255 -or [int]$Parts[2] -gt 65535) {
            throw "Version exceeds MSI limits: $MsiVersion"
        }

        $Wix = Join-Path $env:RUNNER_TEMP 'snaptern-wix/wix.exe'
        & $Wix build "$PSScriptRoot/Snaptern.wxs" -arch $Arch -d "Version=$MsiVersion" -bindpath "Payload=$Payload" -out $Output
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    }
    Move-Item -LiteralPath $Output -Destination "$OutputPrefix.$Format"
} finally {
    Remove-Item -LiteralPath $TempDir.FullName -Recurse -Force
}
