# 气泡工具 Bubble Tool 便携包构建脚本（#31）。
#
# 用法（仓库根目录）：
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package-portable.ps1
#   powershell ... -File scripts\package-portable.ps1 -SkipBuild
#   powershell ... -File scripts\package-portable.ps1 -Version 0.2.0
#
# 产物：
#   target\installer\payload\                               与安装器共用的 staging
#   target\portable\BubbleTool-<version>-portable.zip       exe + plugins\official + README.txt
#
# 便携包默认仍把用户数据写到 %APPDATA%\BubbleTool；需要随身数据时用
# BUBBLETOOL_DATA_DIR 指向程序旁边的目录（见随包 README.txt）。

[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [string]$Version
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'release-common.ps1')

$appVersion = Get-AppVersion -RepoRoot $repoRoot -Override $Version
Write-Host "气泡工具 Bubble Tool $appVersion（便携 zip）"

if (-not $SkipBuild) {
    Invoke-CargoReleaseBuild -RepoRoot $repoRoot
}

$payload = New-InstallerPayload -RepoRoot $repoRoot -Version $appVersion
$outputDir = Join-Path $repoRoot 'target\portable'
New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
$zipPath = Join-Path $outputDir ("BubbleTool-{0}-portable.zip" -f $appVersion)
if (Test-Path -LiteralPath $zipPath) {
    Remove-Item -LiteralPath $zipPath -Force
}

Compress-Archive -Path (Join-Path $payload '*') -DestinationPath $zipPath -CompressionLevel Optimal
if (-not (Test-Path -LiteralPath $zipPath)) {
    throw "便携包生成失败：$zipPath"
}

$info = Get-Item -LiteralPath $zipPath
Write-Host ("便携包：{0}（{1:N1} MB）" -f $info.FullName, ($info.Length / 1MB))
