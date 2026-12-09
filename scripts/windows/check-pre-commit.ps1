# ========================================================================
# Script Name : check-pre-commit.ps1
# Description : pre-commit フック用の軽量品質チェック (cargo fmt --check + Prettier)
# Usage       : Git フック経由、または手動で ./check-pre-commit.ps1
# Requires    : PowerShell 7.0+
# ========================================================================

#requires -Version 7.0

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ($env:CLIP_REFINER_SKIP_HOOK -eq '1') {
    Write-Host 'note: pre-commit をスキップ (CLIP_REFINER_SKIP_HOOK=1)'
    exit 0
}

. (Join-Path $PSScriptRoot '..\common\console-encoding.ps1')
$originalEncoding = Set-Utf8ConsoleEncoding
. (Join-Path $PSScriptRoot '..\common\cd-project-root.ps1')
. (Join-Path $PSScriptRoot '..\common\cargo.ps1')
. (Join-Path $PSScriptRoot '..\common\pnpm.ps1')

Write-Host 'pre-commit: コード整形を検証中...'
$exitCode = 0
try {
    Invoke-CargoFmtCheck
    Invoke-PnpmScript -Name 'format:check'
} catch {
    Write-Host ''
    Write-Host $_.Exception.Message
    Write-Host '  修正: cargo fmt / pnpm run format または ./scripts/windows/format.ps1'
    Write-Host '  スキップ: git commit --no-verify'
    $exitCode = 1
} finally {
    # 対話セッションから直接実行しても呼び出し元のエンコーディングを変えたままにしない
    Restore-ConsoleEncoding -Previous $originalEncoding
}

exit $exitCode
