# ========================================================================
# Script Name : check.ps1
# Description : Windows 用の品質チェック (fmt / clippy / rustdoc / deny / pnpm audit / UI バンドル最新性 / eslint / prettier / tsc / knip / UI カバレッジ / markdownlint / test / e2e)
# Usage       : ./check.ps1 [-Coverage] [-SkipE2E] [-Quick]
# Requires    : PowerShell 7.0+, Node.js (pnpm), WebView2 Runtime (E2E)
#               -Coverage 時は cargo-llvm-cov と llvm-tools-preview も必要
#               -SkipE2E は WebView E2E だけを省く (pre-push フックが指定する)
#               -Quick は基準ブランチ (develop など) との差分に関係するレーンだけを実行する (例: e2e/ の TS だけの変更なら Rust 側を省く)。
#               基準が見つからない・差分が無い場合は全チェックを実行する。リリース前・PR 前の最終確認は -Quick なしで行うこと
#               対話 GUI セッションが無い場合は E2E を自動でスキップする
#               (CLIP_REFINER_REQUIRE_E2E=1 のときはスキップせず失敗させる。release.ps1 が指定する)
# ========================================================================

#requires -Version 7.0

param(
    [switch]$Coverage,
    [switch]$SkipE2E,
    [switch]$Quick
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot '..\common\wait-if-double-clicked.ps1')

Invoke-ScriptMain {
    . (Join-Path $PSScriptRoot '..\common\cd-project-root.ps1')
    . (Join-Path $PSScriptRoot '..\common\cargo.ps1')
    . (Join-Path $PSScriptRoot '..\common\pnpm.ps1')
    . (Join-Path $PSScriptRoot '..\common\parallel.ps1')
    . (Join-Path $PSScriptRoot '..\common\windows-target.ps1')
    . (Join-Path $PSScriptRoot '..\common\changed-files.ps1')

    $runCoverage = $Coverage -or ($env:CLIP_REFINER_COVERAGE -eq '1')

    $runRust = $true
    $runPnpm = $true
    $runE2E = $true
    if ($Quick) {
        $changed = Get-ChangedFiles
        if ($null -eq $changed -or $changed.Count -eq 0) {
            Write-Host 'note: -Quick: 変更ファイルを判定できないため全チェックを実行します'
        }
        else {
            $plan = Get-QuickCheckPlan -Files $changed
            $runRust = $plan.Rust
            $runPnpm = $plan.Pnpm
            $runE2E = $plan.E2E
            Write-Host "-Quick: 変更 $($changed.Count) ファイル -> rust=$runRust pnpm=$runPnpm e2e=$runE2E"
        }
        Write-Host ''
    }

    Write-Host '品質チェックを実行しています...'
    Write-Host ''

    Write-Host 'Node.js を検証中...'
    Assert-NodeInstalled
    $env:CLIP_REFINER_REQUIRE_NODE = '1'
    # pnpm install --frozen-lockfile はレーン内で走らせると node_modules を書き換えながら cargo のテストが読むため、先に済ませる
    Install-PnpmDependenciesIfNeeded
    Write-Host ''

    # 互いに依存しない処理をレーンに分けて並列に実行する (レーン内は直列で、最初の失敗で止まる)。
    # cargo のビルドは target ディレクトリのロックを取り合うため、clippy / rustdoc / test は 1 つの rust レーンにまとめる。
    # fmt と cargo deny は target を使わない (deny は advisory DB の取得で待つ) ので別レーン (supply) に出す
    $commonDir = Join-Path $PSScriptRoot '..\common'
    $lanes = @()
    if ($runRust) {
        $lanes += @{
            Name   = 'supply'
            Script = {
                param($CommonDir, $RunCoverage)
                . (Join-Path $CommonDir 'cargo.ps1')

                Write-Host 'コード整形を検証中...'
                Invoke-CargoFmtCheck

                Write-Host 'サプライチェーン監査を実行中...'
                . (Join-Path $CommonDir 'cargo-deny-check.ps1')
            }
        }
        $lanes += @{
            Name   = 'rust'
            Script = {
                param($CommonDir, $RunCoverage)
                . (Join-Path $CommonDir 'cargo.ps1')

                Write-Host 'Clippy を実行中...'
                Invoke-CargoClippy

                Write-Host 'rustdoc を検証中...'
                Invoke-CargoDoc

                if ($RunCoverage) {
                    Write-Host 'カバレッジ付きテストを実行中...'
                    Invoke-CargoLlvmCov

                    Write-Host 'doctests を実行中 (カバレッジ対象外)...'
                    Invoke-CargoDocTest
                }
                else {
                    Write-Host 'テストを実行中...'
                    Invoke-CargoTest -IncludeDocTests
                }
            }
        }
    }
    if ($runPnpm) {
        $lanes += @{
            Name   = 'pnpm'
            Script = {
                param($CommonDir, $RunCoverage)
                . (Join-Path $CommonDir 'pnpm.ps1')

                Write-Host 'pnpm 依存の脆弱性監査を実行中...'
                Invoke-PnpmAudit

                Write-Host 'TypeScript リンターを実行中...'
                Invoke-TypeScriptLintCheck

                Write-Host 'Markdown リンターを実行中...'
                Invoke-MarkdownLintCheck
            }
        }
    }

    if ($lanes.Count -gt 0) {
        Write-Host "並列に実行しています ($(($lanes | ForEach-Object { $_.Name }) -join ' / '))..."
        Write-Host ''
        Invoke-ParallelLanes -ArgumentList @($commonDir, $runCoverage) -Lanes $lanes
    }
    Write-Host ''

    if ($SkipE2E) {
        Write-Host 'note: WebView E2E をスキップしました (-SkipE2E)'
        Write-Host ''
    }
    elseif ($Quick -and -not $runE2E) {
        Write-Host 'note: WebView E2E をスキップしました (-Quick: アプリ・E2E に関係する変更なし)'
        Write-Host ''
    }
    elseif ($env:CLIP_REFINER_SKIP_E2E -eq '1') {
        Write-Host 'note: WebView E2E をスキップしました (CLIP_REFINER_SKIP_E2E=1)'
        Write-Host ''
    }
    elseif (($env:CLIP_REFINER_REQUIRE_E2E -ne '1') -and -not [Environment]::UserInteractive) {
        Write-Host 'note: 対話 GUI セッションが無いため WebView E2E をスキップしました'
        Write-Host ''
    }
    else {
        Write-Host 'E2E 用バイナリをビルド中...'
        Invoke-CargoBuild
        Write-Host ''

        Write-Host 'WebView E2E (Playwright) を実行中...'
        Install-PnpmDependenciesIfNeeded
        Assert-PnpmInstalled
        $targetDir = Get-CargoTargetDirectory -ProjectRoot (Get-Location).Path
        $env:CLIP_REFINER_E2E_EXE = Join-Path $targetDir 'debug\ClipRefiner.exe'
        pnpm run test:e2e
        Assert-LastExitCode -CommandLabel 'pnpm run test:e2e'
        Write-Host ''
    }

    Write-Host 'すべてのチェックが完了しました'
}
