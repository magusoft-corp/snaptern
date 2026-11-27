param(
    [Parameter(Mandatory)][string]$Runtime,
    [Parameter(Mandatory)][ValidateSet('x64', 'arm64')][string]$Arch
)
$ErrorActionPreference = 'Stop'

# The Microsoft ONNX Runtime DLL links the redistributable Visual C++ runtime.
# App-local copies also support the portable zip and do not need elevation.
$VsWhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$VisualStudio = & $VsWhere -latest -products '*' -property installationPath
if (!$VisualStudio) {
    throw 'Visual Studio installation not found'
}
$Redist = Get-ChildItem (Join-Path $VisualStudio "VC/Redist/MSVC/*/$Arch/Microsoft.VC*.CRT") -Directory |
    Sort-Object { [version]$_.Parent.Parent.Name } -Descending |
    Select-Object -First 1
if (!$Redist) {
    throw "Visual C++ redistributable DLLs for $Arch not found"
}

$Dlls = @('msvcp140.dll', 'msvcp140_1.dll', 'vcruntime140.dll', 'vcruntime140_1.dll')
foreach ($Dll in $Dlls) {
    $Path = Join-Path $Redist.FullName $Dll
    if (Test-Path -LiteralPath $Path) {
        Copy-Item -LiteralPath $Path -Destination $Runtime
    } elseif ($Dll -ne 'vcruntime140_1.dll' -or $Arch -eq 'x64') {
        throw "Visual C++ runtime DLL missing: $Path"
    }
}

$NoticeDir = New-Item -Force -ItemType Directory -Path (Join-Path $Runtime 'licenses/msvc')
'Microsoft Visual C++ Redistributable (app-local runtime DLLs)
https://learn.microsoft.com/cpp/windows/redistributing-visual-cpp-files
https://visualstudio.microsoft.com/license-terms/' |
    Set-Content -Encoding utf8 (Join-Path $NoticeDir.FullName 'SOURCE.txt')
