# 打包绿色版：release 构建 + WebView2 固定运行时，整个目录拷到别的电脑即可运行。
# 用法: powershell -ExecutionPolicy Bypass -File scripts\package-portable.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

# 1. 编译 release 可执行文件
Push-Location (Join-Path $root 'app')
try {
    $env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-msvc'
    npx tauri build --no-bundle
} finally {
    Pop-Location
}
$exe = Join-Path $root 'app\src-tauri\target\release\app.exe'
if (-not (Test-Path $exe)) { throw "没有找到编译结果: $exe" }

# 2. 整理输出目录
$out = Join-Path $root 'dist\usb-kvm-portable'
if (Test-Path $out) {
    Write-Host "清理输出目录: $out"
    Remove-Item $out -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $out | Out-Null
Copy-Item $exe (Join-Path $out 'usb-kvm.exe') -Force
New-Item -ItemType Directory -Force -Path (Join-Path $out 'usb-kvm-data') | Out-Null

# 3. WebView2 固定运行时（从本机已安装版本复制）
$webviewSource = Get-ChildItem 'C:\Program Files (x86)\Microsoft\EdgeWebView\Application' -Directory |
    Where-Object { $_.Name -match '^\d+\.' } |
    Sort-Object { [version]($_.Name -replace '[^0-9.].*$','') } -Descending |
    Select-Object -First 1
if (-not $webviewSource) { throw '没有找到已安装的 WebView2 运行时' }
$webviewTarget = Join-Path $out 'webview2'
New-Item -ItemType Directory -Force -Path $webviewTarget | Out-Null
Copy-Item (Join-Path $webviewSource.FullName '*') $webviewTarget -Recurse -Force
Write-Host "WebView2 运行时: $($webviewSource.Name)"

# 4. WebView2Loader.dll（如果 release 目录里有）
$loader = Join-Path $root 'app\src-tauri\target\release\WebView2Loader.dll'
if (Test-Path $loader) { Copy-Item $loader $out -Force }

# 5. 启动脚本：指定固定运行时并启动
$launcher = @'
@echo off
set WEBVIEW2_BROWSER_EXECUTABLE_FOLDER=%~dp0webview2
start "" "%~dp0usb-kvm.exe"
'@
Set-Content -Path (Join-Path $out '启动-usb-kvm.cmd') -Value $launcher -Encoding OEM

Copy-Item (Join-Path $root 'README.md') $out -Force
Write-Host "绿色版输出: $out"