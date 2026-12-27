param([ValidateSet('Release','Debug')][string]$Configuration = 'Release')
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    foreach ($tool in @('nuget','cmake','go','cargo')) {
        if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
            throw "Install $tool and add it to PATH. Also install Visual Studio 2022 Desktop development with C++."
        }
    }
    # The WARP helper is embedded in the executable as a resource.
    go build -C warp -trimpath -ldflags '-s -w -buildid=' -o bin/ulb-warp.exe .
    if ($LASTEXITCODE -ne 0) { throw 'WARP helper build failed.' }
    python tools/fetch_naive.py win-x64 warp/bin/naive.exe   # NaiveProxy client (BSD-3-Clause), embedded as a resource
    if ($LASTEXITCODE -ne 0) { throw 'NaiveProxy client download failed.' }
    nuget restore packages.config -PackagesDirectory packages
    if ($LASTEXITCODE -ne 0) { throw 'NuGet restore failed.' }
    python tools/pack_f8964.py resources/f8964.pack   # freedom8964.com offline snapshot (start page entry)
    if ($LASTEXITCODE -ne 0) { throw 'freedom8964.com snapshot failed' }
    cmake -B build -S . -G 'Visual Studio 17 2022' -A x64
    if ($LASTEXITCODE -ne 0) { throw 'CMake configure failed.' }
    cmake --build build --config $Configuration --parallel
    if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }
    $exe = "build\$Configuration\UltraLightBrowser.exe"
    if (-not (Test-Path $exe)) { throw 'Executable missing.' }
    $packageDirectory = "dist\$Configuration"
    New-Item -ItemType Directory -Force -Path $packageDirectory | Out-Null
    Copy-Item $exe $packageDirectory -Force
    $loader = "build\$Configuration\WebView2Loader.dll"
    if (Test-Path $loader) { Copy-Item $loader $packageDirectory -Force }
    foreach ($file in @('LICENSE','FULL_VERSION_GUIDE.md')) {
        Copy-Item $file $packageDirectory -Force
    }
    Write-Host "Ready: $packageDirectory\UltraLightBrowser.exe"
} finally { Pop-Location }
