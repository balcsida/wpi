<#
.SYNOPSIS
    Lets the original C# code of WPinternals read the UEFI images that the
    Rust port built, and checks that it finds the same volume in them.

.DESCRIPTION
    The LZMA encoder of the Rust port is not the one of the C# code, so the
    images that the port rebuilds or patches cannot be compared byte for byte.
    The tests of the wpi-uefi crate write those images to the folder rust-out
    below the oracle folder, with a list of what each has to contain. This
    script loads a built WPinternals.dll, parses each image with its UEFI
    class and compares the decompressed volume and every file in it.

    Run oracle.ps1 first, then the Rust tests with WPI_ORACLE_DIR set, then
    this script. It exits with 1 when an image does not match.

.PARAMETER Assembly
    Path of a built WPinternals.dll.

.PARAMETER Out
    The oracle folder, as given to oracle.ps1.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\target\oracle')
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3

$Out = [IO.Path]::GetFullPath($Out)
$rustOut = Join-Path $Out 'rust-out'
$manifestPath = Join-Path $rustOut 'uefi-manifest.json'
if (-not (Test-Path $manifestPath)) {
    throw "No $manifestPath. Run the Rust tests with WPI_ORACLE_DIR=$Out first."
}

# Keep the log file of the original code out of the real application folder.
$sandbox = Join-Path $Out 'sandbox'
[void](New-Item -ItemType Directory -Force -Path $sandbox)
$env:ALLUSERSPROFILE = $sandbox

$asm = [Reflection.Assembly]::LoadFrom([IO.Path]::GetFullPath($Assembly))
$all = [Reflection.BindingFlags]'Instance,Static,Public,NonPublic'
$uefiType = $asm.GetType('WPinternals.UEFI')
$efiType = $asm.GetType('WPinternals.EFI')
$constructor = $uefiType.GetConstructor($all, $null, @([byte[]]), $null)
$getFile = $uefiType.GetMethod('GetFile', $all, $null, @([Guid]), $null)

function Get-Sha256([byte[]]$Bytes) {
    [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Bytes)).ToLowerInvariant()
}

function Get-EfiField($Efi, [string]$Name) {
    $efiType.GetField($Name, $all).GetValue($Efi)
}

$manifest = Get-Content $manifestPath -Raw | ConvertFrom-Json -AsHashtable
$failures = [Collections.Generic.List[string]]::new()
$files = 0

foreach ($entry in $manifest) {
    $name = [string]$entry.file
    $bytes = [IO.File]::ReadAllBytes((Join-Path $rustOut $name))
    if ((Get-Sha256 $bytes) -ne $entry.sha256) {
        $failures.Add("${name}: the file is not the one the manifest describes")
        continue
    }

    try {
        $uefi = $constructor.Invoke(@(, $bytes))
    }
    catch {
        $e = $_.Exception
        while ($e.InnerException) { $e = $e.InnerException }
        $failures.Add("${name}: the original cannot read it: $($e.GetType().Name): $($e.Message)")
        continue
    }

    $decompressed = [byte[]]$uefiType.GetField('DecompressedImage', $all).GetValue($uefi)
    if ((Get-Sha256 $decompressed) -ne $entry.decompressed_sha256) {
        $failures.Add("${name}: the decompressed volume differs")
        continue
    }

    $efis = @($uefiType.GetField('EFIs', $all).GetValue($uefi))
    $expected = @($entry.efis)
    if ($efis.Count -ne $expected.Count) {
        $failures.Add("${name}: $($efis.Count) files instead of $($expected.Count)")
        continue
    }
    for ($i = 0; $i -lt $efis.Count; $i++) {
        $efi = $efis[$i]
        $want = $expected[$i]
        $guid = [Guid](Get-EfiField $efi 'Guid')
        $same = $guid.ToString() -eq $want.guid -and
            (Get-EfiField $efi 'Name') -eq $want.name -and
            [uint64](Get-EfiField $efi 'Size') -eq [uint64]$want.size -and
            [uint64](Get-EfiField $efi 'FileOffset') -eq [uint64]$want.file_offset -and
            [uint64](Get-EfiField $efi 'BinaryOffset') -eq [uint64]$want.binary_offset
        if ($same -and $null -ne $want.sha256) {
            $content = [byte[]]$getFile.Invoke($uefi, @($guid))
            $same = (Get-Sha256 $content) -eq $want.sha256
        }
        if (-not $same) {
            $failures.Add("${name}: file $i ($guid) differs")
            break
        }
        $files++
    }
}

if ($failures.Count) {
    $failures | ForEach-Object { Write-Host "FAILED $_" }
    Write-Host "$($failures.Count) of $($manifest.Count) images built by the Rust port do not match."
    exit 1
}
Write-Host "The original reads all $($manifest.Count) images built by the Rust port: same decompressed volume, same $files files."
