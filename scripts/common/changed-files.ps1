# ========================================================================
# Script Name : changed-files.ps1
# Description : 変更ファイルから品質チェックの対象 (rust / pnpm / e2e) を判定する (ドットソース用。check.ps1 -Quick が使う)
# Usage       : . (Join-Path $PSScriptRoot 'changed-files.ps1')
# Requires    : PowerShell 7.0+, Git
# ========================================================================

#requires -Version 7.0

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# 比較の基準にするブランチ (先に見つかったもの)。develop から切る運用のため develop を優先する
$script:QuickBaseCandidates = @(
    'origin/develop', 'github/develop', 'develop', 'origin/main', 'github/main', 'main'
)

# 基準ブランチとの分岐点以降に変更されたファイル (コミット済み + 作業ツリー + 未追跡) を返す
#
# 基準が見つからない・git が失敗した場合は $null を返す (呼び出し側は全チェックにする)
function Get-ChangedFiles {
    [CmdletBinding()]
    param()

    $base = $null
    foreach ($candidate in $script:QuickBaseCandidates) {
        git rev-parse --verify --quiet "$candidate^{commit}" *> $null
        if ($LASTEXITCODE -eq 0) {
            $base = $candidate
            break
        }
    }
    if (-not $base) {
        return $null
    }

    $mergeBase = git merge-base HEAD $base 2>$null
    if ($LASTEXITCODE -ne 0 -or -not $mergeBase) {
        return $null
    }

    $committed = @(git diff --name-only $mergeBase HEAD)
    if ($LASTEXITCODE -ne 0) { return $null }
    $working = @(git diff --name-only HEAD)
    if ($LASTEXITCODE -ne 0) { return $null }
    $untracked = @(git ls-files --others --exclude-standard)
    if ($LASTEXITCODE -ne 0) { return $null }

    return @($committed + $working + $untracked | Where-Object { $_ } | Sort-Object -Unique)
}

# 変更ファイルから実行すべきチェックを判定する
#
# 既知の 2 種類だけを絞り込み、どちらにも当たらないファイルは全レーンにする (迷うときは実行する側に倒す)。
# - Rust だけに効くファイル (.rs・Cargo.*・clippy.toml・rustfmt.toml など): pnpm 側は結果が変わらない
# - pnpm だけに効くファイル (e2e/ や ESLint・Prettier の設定など): Rust 側は結果が変わらない
# crates/ docs/ scripts/ などは `cargo test` が docs / CHANGELOG / UI バンドルとの整合も検証するため全レーンにする。
# 変更が無い (空) 場合はすべて $false になる。呼び出し側が全チェックへ戻す
function Get-QuickCheckPlan {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [AllowEmptyCollection()]
        [string[]]$Files
    )

    $rustOnlyPattern = '(\.rs|^Cargo\.(toml|lock)|(^|/)Cargo\.toml|^deny\.toml|^clippy\.toml|^rustfmt\.toml|^about\.toml|^rust-toolchain\.toml|^\.cargo/.*)$'
    $pnpmOnlyPattern = '(^e2e/|^package\.json$|^pnpm-lock\.yaml$|^pnpm-workspace\.yaml$|^\.?(eslint|prettier|markdownlint|knip|tsconfig)[^/]*$|^scripts/common/[^/]*\.ts$)'
    $appPattern = '(^e2e/|^crates/clip-refiner/|^crates/clip-refiner-updater/|^Cargo\.|^\.cargo/|^rust-toolchain\.toml$|^package\.json$|^pnpm-lock\.yaml$)'

    $rust = $false
    $pnpm = $false
    $e2e = $false
    foreach ($file in $Files) {
        $path = $file.Replace('\', '/')
        if ($path -match $rustOnlyPattern) {
            $rust = $true
        }
        elseif ($path -match $pnpmOnlyPattern) {
            $pnpm = $true
        }
        else {
            $rust = $true
            $pnpm = $true
        }
        if ($path -match $appPattern) { $e2e = $true }
    }

    return [pscustomobject]@{ Rust = $rust; Pnpm = $pnpm; E2E = $e2e }
}
