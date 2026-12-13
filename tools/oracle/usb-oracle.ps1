<#
.SYNOPSIS
    Runs the original protocol code of WPinternals against scripted phones and
    records the conversations, as a reference for the tests of the Rust port.

.DESCRIPTION
    Runs every suite script in usb\ (or the ones named with -Suite), each in a
    process of its own. See usb-common.ps1 for how a suite works and what it
    writes. No real device is opened: the original code is given a stand-in for
    its USB library.

.EXAMPLE
    pwsh rust/tools/oracle/usb-oracle.ps1
    $env:WPI_ORACLE_DIR = 'rust/target/oracle'; cargo test --manifest-path rust/Cargo.toml
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\target\oracle'),
    [string[]]$Suite = @()
)

$ErrorActionPreference = 'Stop'
$failed = @()
foreach ($script in Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'usb') -Filter '*.ps1' | Sort-Object Name) {
    if ($Suite.Count -gt 0 -and $script.BaseName -notin $Suite) { continue }
    Write-Host "$($script.BaseName):"
    & (Get-Process -Id $PID).Path -NoProfile -File $script.FullName -Assembly $Assembly -Out $Out
    if ($LASTEXITCODE -ne 0) { $failed += $script.BaseName }
}
if ($failed.Count -gt 0) {
    Write-Error "These suites failed: $($failed -join ', ')"
    exit 1
}
