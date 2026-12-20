param([switch]$Offline)
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    $cargoDir = Join-Path $env:USERPROFILE '.cargo\bin'
    $env:PATH = "$cargoDir;$env:PATH"
    $env:CARGO_HTTP_MULTIPLEXING = 'false'
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (!$vs) { throw 'MSVC x64 build tools not found' }
    $vc = Get-ChildItem "$vs\VC\Tools\MSVC" -Directory | Where-Object {Test-Path "$($_.FullName)\lib\x64\msvcrt.lib"} | Sort-Object {[version]$_.Name} -Descending | Select-Object -First 1 -ExpandProperty FullName
    $kits = Get-ItemPropertyValue 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots' KitsRoot10
    $sdk = Get-ChildItem "$kits\Lib" -Directory | Where-Object {(Test-Path "$($_.FullName)\um\x64\user32.lib") -and (Test-Path "$kits\bin\$($_.Name)\x64\rc.exe")} | Sort-Object {[version]$_.Name} -Descending | Select-Object -First 1 -ExpandProperty Name
    if (!$vc -or !$sdk) { throw 'Install Windows SDK and Visual C++ x64' }
    $env:LIB = "$vc\lib\x64;$kits\Lib\$sdk\um\x64;$kits\Lib\$sdk\ucrt\x64"
    $env:PATH = "$vc\bin\Hostx64\x64;$kits\bin\$sdk\x64;$env:PATH"
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = "$vc\bin\Hostx64\x64\link.exe"
    if (!$env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\VKADev\target" }
    $flags = @('--locked','--release')
    if ($Offline) { $flags += '--offline' }
    cargo fmt --check
    if ($LASTEXITCODE) { throw 'Format check failed' }
    New-Item -ItemType Directory -Force -Path dist | Out-Null
    cargo build --bin vka @flags
    if ($LASTEXITCODE) { throw 'Build vka failed' }
    Copy-Item -LiteralPath "$env:CARGO_TARGET_DIR\release\vka.exe" -Destination 'dist\VKA.exe' -Force
    cargo clippy @flags --all-targets -- -D warnings
    if ($LASTEXITCODE) { throw 'Lint failed' }
    cargo test --bin vka @flags
    if ($LASTEXITCODE) { throw 'Tests failed' }
    cargo build --bin vka-setup @flags
    if ($LASTEXITCODE) { throw 'Build vka-setup failed' }
    Copy-Item -LiteralPath "$env:CARGO_TARGET_DIR\release\vka-setup.exe" -Destination 'dist\VKA-0.2.0-Setup.exe' -Force
    Get-FileHash 'dist\VKA.exe', 'dist\VKA-0.2.0-Setup.exe'
} finally { Pop-Location }
