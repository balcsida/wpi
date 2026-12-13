<#
.SYNOPSIS
    Records what the original does to the partition images of a phone when it
    unlocks the boot loader or enables root access on them. The tests of the
    wpi-imagepatch crate compare the port against this.

.DESCRIPTION
    No phone and no disk of this PC is involved. Everything runs on copies of
    the partitions of the FFU images in C:\ProgramData\WPinternals\Repository,
    below the scratch folder, and nothing is run elevated.

    What is the original here:

      - LumiaGetFirstEFIESPSectorCount, LumiaGenerateEFIESPFlashPayload,
        LumiaGenerateUndoEFIESPFlashPayload and LumiaPatchEFIESP of
        LumiaUnlockBootloaderViewModel are called as they are, through
        reflection, with App.PatchEngine set to a patch engine of the original.
      - The image commands of CommandLine.cs (unlockbootloaderonimage,
        enablerootaccessonimage and the two for mounted images) are one big
        method that reads the command line, so their statements are run here
        in the same order, on the same DiscUtils objects and with the patch
        engine of the original. The BCD statements are the copy in
        wpi-reghive.ps1 (OriginalBcd).
      - The commands for mounted images patch through TargetPath, a folder
        of the host. For a path with a drive letter the patch engine takes
        ownership of every file it writes, which needs a privilege that this
        script does not have, and for a path without one it fails with a
        NullReferenceException before the first write. So the folders are
        handed to the patch engine as DiscUtils.NativeFileSystem through
        TargetImage: the same matching and the same writes. The donor copy
        and the BCD go through File.Open, as in the original.
      - The undo of the relock flow: its BCD statements are run. The Restore
        of the patch engine cannot be run (it only works through TargetPath,
        see above); the test checks that the undo of the port gives back the
        files of the FFU image.
      - HasNewBootloaderFromMassStorage and HasV11PatchesFromMassStorage of
        LumiaUnlockRootViewModel are called on disk images made of the
        partition table and the UEFI partition of the FFU images.

    Records, in <Out>\usb\wpi-imagepatch:

        sector-count-*   the first sector count and the flash payloads, for
                         EFIESP partitions of several sizes
        patch-efiesp-*   LumiaPatchEFIESP on an EFIESP partition, a second run,
                         and the undo
        image-*          the image commands on the EFIESP and MainOS
                         partitions of one FFU image, one after the other,
                         and the undo
        mounted-*        the commands for mounted images, on folders
        disk-*           the checks of the root access flow on a disk image
        small-mainos     a small NTFS volume with the files of the MainOS
                         definitions, and what the patch engine does to it

    The changes to an EFIESP image are recorded as the sectors that differ
    from the partition of the FFU image, with their new content as a blob, so
    the test can rebuild the image of the original. The changes to a MainOS
    image are recorded as byte ranges.

    With -Verify, nothing is recorded: the script reads the images that the
    Rust test has written (WPI_IMAGEPATCH_KEEP_DIR) with DiscUtils and the
    patch engine of the original, and checks them against the manifests of
    the tests.

.PARAMETER Assembly
    Path of a built WPinternals.dll. The DiscUtils libraries next to it are used.

.PARAMETER Out
    The oracle folder, as given to oracle.ps1.

.PARAMETER Scratch
    Folder for the partition images. They are several GB and are removed at
    the end.

.PARAMETER SkipMainOs
    Leaves out the records with MainOS partitions, which take most of the time.

.PARAMETER Verify
    A folder with the manifest-*.json files of the Rust tests. See above.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle'),
    [string]$Scratch = (Join-Path $Out 'usb\wpi-imagepatch-scratch'),
    [switch]$SkipMainOs,
    [string]$Verify = ''
)

# DiscUtils, the BCD statements of the original (OriginalBcd) and the
# functions that read a hive (Get-DiscUtilsTree). This also loads the common
# functions of the harness, sets strict mode and makes every error stop.
$scriptArguments = @{ Assembly = $Assembly; Out = $Out; Scratch = $Scratch; SkipMainOs = $SkipMainOs; Verify = $Verify }
. (Join-Path $PSScriptRoot 'wpi-reghive.ps1') -Assembly $Assembly -Out $Out -LibraryOnly
$Assembly = [IO.Path]::GetFullPath($scriptArguments.Assembly)
$Out = [IO.Path]::GetFullPath($scriptArguments.Out)
$Scratch = [IO.Path]::GetFullPath($scriptArguments.Scratch)
$SkipMainOs = $scriptArguments.SkipMainOs
$Verify = $scriptArguments.Verify
$binaries = Split-Path $Assembly -Parent

[void][Reflection.Assembly]::LoadFrom((Join-Path $binaries 'DiscUtils.Ntfs.dll'))

Add-Type -IgnoreWarnings -WarningAction Ignore -ReferencedAssemblies @(
    (Join-Path $binaries 'DiscUtils.Ntfs.dll'), (Join-Path $binaries 'DiscUtils.Core.dll'),
    (Join-Path $binaries 'DiscUtils.Streams.dll'),
    'System.Runtime', 'System.Collections', 'System.Linq', 'System.Memory', 'netstandard',
    'System.Security.Cryptography', 'System.IO.FileSystem'
) -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;

public static class ImagePatchOracle
{
    // The bytes that stand for a new EFIESP partition: byte i is
    // (i * 13 + seed * 7 + (i >> 8)) & 0xFF, the rule of wpi-storage.ps1.
    public static byte[] Fill(int length, int seed)
    {
        byte[] data = new byte[length];
        for (int index = 0; index < length; index++)
        {
            data[index] = (byte)(index * 13 + seed * 7 + (index >> 8));
        }
        return data;
    }

    // The runs of sectors in which two images of the same size differ, as
    // first sector and number of sectors.
    public static long[] ChangedSectors(byte[] before, byte[] after)
    {
        if (before.Length != after.Length) throw new ArgumentException("the images differ in size");
        List<long> runs = new List<long>();
        long sectors = before.Length / 512;
        for (long sector = 0; sector < sectors; sector++)
        {
            if (!new ReadOnlySpan<byte>(before, (int)(sector * 512), 512).SequenceEqual(new ReadOnlySpan<byte>(after, (int)(sector * 512), 512)))
            {
                int last = runs.Count - 2;
                if (last >= 0 && runs[last] + runs[last + 1] == sector) runs[last + 1]++;
                else { runs.Add(sector); runs.Add(1); }
            }
        }
        return runs.ToArray();
    }

    // The content of these sectors, one after the other.
    public static byte[] Sectors(byte[] image, long[] runs)
    {
        MemoryStream result = new MemoryStream();
        for (int index = 0; index < runs.Length; index += 2)
        {
            result.Write(image, (int)(runs[index] * 512), (int)(runs[index + 1] * 512));
        }
        return result.ToArray();
    }

    // The byte ranges in which two files of the same size differ, as offset
    // and length.
    public static long[] ChangedRanges(string first, string second)
    {
        const int Chunk = 4 << 20;
        List<long> ranges = new List<long>();
        using (FileStream a = File.OpenRead(first))
        using (FileStream b = File.OpenRead(second))
        {
            if (a.Length != b.Length) throw new ArgumentException("the files differ in size");
            byte[] x = new byte[Chunk];
            byte[] y = new byte[Chunk];
            long offset = 0;
            while (true)
            {
                int length = ReadFull(a, x);
                if (ReadFull(b, y) != length) throw new IOException("short read");
                if (length == 0) break;
                if (!new ReadOnlySpan<byte>(x, 0, length).SequenceEqual(new ReadOnlySpan<byte>(y, 0, length)))
                {
                    for (int index = 0; index < length; index++)
                    {
                        if (x[index] == y[index]) continue;
                        long position = offset + index;
                        int last = ranges.Count - 2;
                        if (last >= 0 && ranges[last] + ranges[last + 1] == position) ranges[last + 1]++;
                        else { ranges.Add(position); ranges.Add(1); }
                    }
                }
                offset += length;
            }
        }
        return ranges.ToArray();
    }

    static int ReadFull(Stream stream, byte[] buffer)
    {
        int length = 0;
        while (length < buffer.Length)
        {
            int count = stream.Read(buffer, length, buffer.Length - length);
            if (count == 0) break;
            length += count;
        }
        return length;
    }

    public static string Sha256(Stream stream)
    {
        using (SHA256 sha = SHA256.Create())
        {
            return Convert.ToHexString(sha.ComputeHash(stream)).ToLowerInvariant();
        }
    }

    public static byte[] ReadAll(Stream stream)
    {
        using (MemoryStream copy = new MemoryStream())
        {
            stream.CopyTo(copy);
            return copy.ToArray();
        }
    }

    public static DiscUtils.Ntfs.NtfsFileSystem OpenNtfs(Stream stream)
    {
        DiscUtils.Ntfs.NtfsFileSystem fileSystem = new DiscUtils.Ntfs.NtfsFileSystem(stream);
        fileSystem.NtfsOptions.HideHiddenFiles = false;
        fileSystem.NtfsOptions.HideSystemFiles = false;
        return fileSystem;
    }
}
'@

$All = [Reflection.BindingFlags]'Instance,Static,Public,NonPublic'
$NtfsFileSystemType = [DiscUtils.Ntfs.NtfsFileSystem]
$definitionsPath = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..\..\..\WPinternals\Assets\PatchDefinitions.xml'))
$definitionsXml = [IO.File]::ReadAllText($definitionsPath)
$repository = 'C:\ProgramData\WPinternals\Repository'

$MobileStartupPath = '\Windows\System32\Boot\mobilestartup.efi'
$MobileStartupObject = 'Objects\{01de5a27-8705-40db-bad6-96fa5187d4a6}'
$WinLoadObject = 'Objects\{7619dcc9-fafe-11d9-b411-000476eba25f}'
$NoIntegrityChecksKey = 'Elements\16000048'
$BcdPath = '\efi\Microsoft\Boot\BCD'
$EfiespDefinitions = 'SecureBootHack-V2-EFIESP', 'SecureBootHack-V1.1-EFIESP', 'SecureBootHack-V1-EFIESP'
$MainOsDefinitions = 'SecureBootHack-MainOS', 'RootAccess-MainOS'

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

function New-FatFileSystem([IO.Stream]$Stream) {
    [Activator]::CreateInstance($FatFileSystemType, [object[]]@($Stream))
}

function Get-FileSha256([string]$Path) {
    $stream = [IO.File]::OpenRead($Path)
    try { [ImagePatchOracle]::Sha256($stream) } finally { $stream.Dispose() }
}

# Every file of a FAT volume, with the SHA-256 of its content, by the path
# that DiscUtils gives it: the short names, as in the records of oracle.ps1.
function Get-VolumeFiles($FileSystem) {
    $paths = [Collections.Generic.List[string]]::new()
    $pending = [Collections.Generic.Queue[string]]::new()
    $pending.Enqueue('')
    while ($pending.Count) {
        $folder = $pending.Dequeue()
        foreach ($sub in $FileSystem.GetDirectories($folder)) { $pending.Enqueue([string]$sub) }
        foreach ($file in $FileSystem.GetFiles($folder)) { $paths.Add([string]$file) }
    }
    $paths.Sort([StringComparer]::Ordinal)
    $files = [ordered]@{}
    foreach ($path in $paths) {
        $stream = $FileSystem.OpenFile($path, [IO.FileMode]::Open, [IO.FileAccess]::Read)
        try { $files[$path.TrimStart('\')] = [ImagePatchOracle]::Sha256($stream) } finally { $stream.Dispose() }
    }
    $files
}

# The files of EFIESP that the commands for mounted images read and write,
# by their long names.
$MountedEfiespFiles = 'efi\boot\bootarm.efi', 'Windows\System32\Boot\mobilestartup.efi', 'efi\Microsoft\Boot\BCD'

function Get-FatFiles([byte[]]$Image) {
    $fileSystem = New-FatFileSystem ([IO.MemoryStream]::new($Image, $false))
    try { Get-VolumeFiles $fileSystem } finally { $fileSystem.Dispose() }
}

# The keys and values of the BCD inside an EFIESP image, as DiscUtils reads them.
function Get-FatBcdTree([byte[]]$Image) {
    $fileSystem = New-FatFileSystem ([IO.MemoryStream]::new($Image, $false))
    try {
        $stream = $fileSystem.OpenFile($BcdPath, [IO.FileMode]::Open, [IO.FileAccess]::Read)
        try {
            $hive = New-DiscUtilsHive ([IO.MemoryStream]::new([ImagePatchOracle]::ReadAll($stream), $false))
            try { Get-DiscUtilsTree $hive.Root } finally { $hive.Dispose() }
        } finally { $stream.Dispose() }
    } finally { $fileSystem.Dispose() }
}

function Get-BcdTreeOfFile([string]$Path) {
    $hive = New-DiscUtilsHive ([IO.MemoryStream]::new([IO.File]::ReadAllBytes($Path), $false))
    try { Get-DiscUtilsTree $hive.Root } finally { $hive.Dispose() }
}

# An EFIESP image as a record holds it: the sectors that differ from the
# partition of the FFU image, with their content, its files and its BCD.
function Get-EfiespState([byte[]]$Pristine, [byte[]]$Image) {
    $runs = [ImagePatchOracle]::ChangedSectors($Pristine, $Image)
    $state = [ordered]@{
        sha256          = Get-Sha256 $Image
        changed_sectors = @($runs)
        changed_data    = if ($runs.Length) { ConvertTo-Payload ([ImagePatchOracle]::Sectors($Image, $runs)) } else { $null }
        files           = Get-FatFiles $Image
    }
    $state.bcd_tree = (Invoke-Recorded { Get-FatBcdTree $Image })
    $state
}

# A patch engine of the original, which is also App.PatchEngine: the methods
# of the view models use that one.
function New-AppPatchEngine {
    $engine = New-Model 'WPinternals.PatchEngine' @([string]$definitionsXml) -Signature @([string])
    (Get-ModelType 'WPinternals.App').GetField('PatchEngine', $All).SetValue($null, $engine)
    $engine
}

function New-OriginalException([string]$Message, [string]$SubMessage) {
    New-Model 'WPinternals.HelperClasses.WPinternalsException' @($Message, $SubMessage) -Signature @([string], [string])
}

function Read-FileOfImage($FileSystem, [string]$Path) {
    $stream = $FileSystem.OpenFile($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read)
    try { [ImagePatchOracle]::ReadAll($stream) } finally { $stream.Dispose() }
}

function Get-DefinitionPaths([string]$Name) {
    $document = [xml]$definitionsXml
    $definition = $document.PatchDefinitions.PatchDefinition | Where-Object Name -EQ $Name
    $paths = [Collections.Generic.List[string]]::new()
    foreach ($file in $definition.SelectNodes('TargetVersions/TargetVersion/TargetFiles/TargetFile')) {
        $known = $paths | Where-Object { $_ -ieq $file.Path }
        if (-not $known) { $paths.Add($file.Path) }
    }
    , $paths.ToArray()
}

# The BCD statements of the relock flow (LumiaRelockUEFI) on the BCD of an
# EFIESP image. The Restore of the patch engine, the other half of the undo,
# cannot be run here: it only works on files of the host, and there it
# writes through a stream that it opens only for a path with a drive letter,
# after it has taken ownership of the file, which needs a privilege that
# this script does not have. (On a path without a drive letter it fails
# with a NullReferenceException that it catches itself.)
function Get-EfiespUndo([byte[]]$Image) {
    $fileSystem = New-FatFileSystem ([IO.MemoryStream]::new($Image, $false))
    try {
        $bcd = Read-FileOfImage $fileSystem $BcdPath
    } finally { $fileSystem.Dispose() }
    $stream = [IO.MemoryStream]::new()
    $stream.Write($bcd, 0, $bcd.Length)
    $relock = Invoke-Recorded {
        $hive = New-DiscUtilsHive $stream
        try { [OriginalBcd]::Relock($hive) } finally { $hive.Dispose() }
        $reader = New-DiscUtilsHive ([IO.MemoryStream]::new($stream.ToArray(), $false))
        try { Get-DiscUtilsTree $reader.Root } finally { $reader.Dispose() }
    }
    [ordered]@{ bcd_tree = $relock }
}

# ---------------------------------------------------------------------------
# -Verify: read what the Rust test has written
# ---------------------------------------------------------------------------

if ($Verify) {
    Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'wpi-imagepatch-verify'
    # Each test writes its own manifest-<test>.json.
    $images = @(Get-ChildItem -LiteralPath $Verify -Filter 'manifest*.json' | Sort-Object Name | ForEach-Object {
        (Get-Content -Raw -LiteralPath $_.FullName | ConvertFrom-Json).images
    })
    $failed = 0
    $checked = 0
    function Test-Equal($Expected, $Actual, [string]$What) {
        $script:checked++
        if ($Expected -ne $Actual) {
            $script:failed++
            Write-Host "  FAILED $What`: the test expects $Expected, DiscUtils reads $Actual"
        }
    }
    foreach ($image in $images) {
        Write-Host "$($image.file) ($($image.kind)):"
        $imagePath = Join-Path $Verify $image.file
        if ($image.kind -eq 'efiesp') {
            $bytes = [IO.File]::ReadAllBytes($imagePath)
            # The FAT code of the original reads every file with the content the test expects.
            $files = Get-FatFiles $bytes
            foreach ($file in $image.files.PSObject.Properties) {
                $found = @($files.Keys | Where-Object { $_ -ieq $file.Name })
                if ($found.Count -ne 1) { $script:failed++; Write-Host "  FAILED $($file.Name): DiscUtils does not find it"; continue }
                Test-Equal $file.Value $files[$found[0]] $file.Name
            }
            Test-Equal @($image.files.PSObject.Properties).Count $files.Count 'number of files'
            # DiscUtils.BootConfig reads the BCD, with or without the element of the unlock.
            $tree = Get-FatBcdTree $bytes
            $text = Get-TreeText $tree
            $mobileStartup = $text -match [regex]::Escape("[$MobileStartupObject\$NoIntegrityChecksKey]")
            $winLoad = $text -match [regex]::Escape("[$WinLoadObject\$NoIntegrityChecksKey]")
            Test-Equal ([bool]$image.unlocked) $mobileStartup 'nointegritychecks of mobilestartup'
            Test-Equal ([bool]$image.unlocked) $winLoad 'nointegritychecks of winload'
            # The patch engine of the original finds the state the test expects.
            foreach ($check in $image.patch_checks) {
                $copy = [byte[]]$bytes.Clone()
                $stream = [IO.MemoryStream]::new($copy)
                $fileSystem = New-FatFileSystem $stream
                $engine = New-AppPatchEngine
                Set-Member2 $engine 'TargetImage' $fileSystem
                $result = Invoke-Recorded { [bool](Invoke-Model $engine 'Patch' @([string]$check.definition)) }
                Test-Equal $check.patch_result ($result.ok -and $result.value) "Patch($($check.definition))"
                # DiscUtils may write the times of a file it opens; the content stays.
                $after = Get-FatFiles $copy
                $same = $after.Count -eq $files.Count -and -not @($files.Keys | Where-Object { $after[$_] -ne $files[$_] })
                Test-Equal $true $same "no file changed by Patch($($check.definition))"
            }
        } else {
            # MainOS images are larger than an array can be.
            $stream = [IO.FileStream]::new($imagePath, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
            $fileSystem = [ImagePatchOracle]::OpenNtfs($stream)
            try {
                foreach ($file in $image.files.PSObject.Properties) {
                    if (-not $fileSystem.FileExists($file.Name)) { $script:failed++; Write-Host "  FAILED $($file.Name): DiscUtils does not find it"; continue }
                    $content = $fileSystem.OpenFile($file.Name, [IO.FileMode]::Open, [IO.FileAccess]::Read)
                    try { Test-Equal $file.Value ([ImagePatchOracle]::Sha256($content)) $file.Name } finally { $content.Dispose() }
                }
                foreach ($check in $image.patch_checks) {
                    $engine = New-AppPatchEngine
                    Set-Member2 $engine 'TargetImage' $fileSystem
                    $result = Invoke-Recorded { [bool](Invoke-Model $engine 'Patch' @([string]$check.definition)) }
                    Test-Equal $check.patch_result ($result.ok -and $result.value) "Patch($($check.definition))"
                }
            } finally { $fileSystem.Dispose(); $stream.Dispose() }
        }
    }
    Remove-Item -LiteralPath (Join-Path $Out 'usb\wpi-imagepatch-verify') -Recurse -Force -ErrorAction Ignore
    Write-Host "verify: $checked checks on $($images.Count) images read with DiscUtils and the original, $failed failed"
    if ($failed -gt 0 -or $checked -eq 0) { exit 1 }
    exit 0
}

Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'wpi-imagepatch'
$work = Join-Path $Scratch 'oracle-work'
Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Ignore
[void](New-Item -ItemType Directory -Force -Path $work)

$ViewModel = 'WPinternals.LumiaUnlockBootloaderViewModel'

# ---------------------------------------------------------------------------
# The FFU images and their records
# ---------------------------------------------------------------------------

$images = @(foreach ($ffuRecord in (Get-ChildItem -LiteralPath $Out -Filter '*.ffu.json' | Sort-Object Name)) {
        $json = Get-Content -Raw -LiteralPath $ffuRecord.FullName | ConvertFrom-Json
        $fatRecord = Join-Path $Out ($ffuRecord.Name -replace '\.ffu\.json$', '.ffu.fat.json')
        if (-not (Test-Path -LiteralPath $fatRecord) -or -not (Test-Path -LiteralPath $json.path)) { continue }
        $fat = Get-Content -Raw -LiteralPath $fatRecord | ConvertFrom-Json
        $ffu = New-Model 'WPinternals.FFU' @([string]$json.path) -Signature @([string])
        $efiesp = [byte[]](Invoke-Model $ffu 'GetPartition' @('EFIESP'))
        if ((Get-Sha256 $efiesp) -ne $fat.sha256) { throw "The EFIESP of $($json.path) is not the one of $fatRecord" }
        [pscustomobject]@{
            name        = ($ffuRecord.Name -replace '\.ffu\.json$', '') -replace '[^A-Za-z0-9.-]', '_'
            short       = $ffuRecord.Name.Substring(0, $ffuRecord.Name.IndexOf('_'))
            path        = [string]$json.path
            ffu         = $ffu
            chunk_size  = [int](Get-Member2 $ffu 'ChunkSize')
            os_version  = [string](Invoke-Model $ffu 'GetOSVersion')
            gpt_blob    = [string]$json.gpt.buffer_blob
            gpt_bytes   = [IO.File]::ReadAllBytes((Join-Path $Out $json.gpt.buffer_blob))
            efiesp      = $efiesp
            efiesp_blob = [string]$fat.blob
            efiesp_sha  = [string]$fat.sha256
        }
    })
if ($images.Count -eq 0) { throw "No FFU image with records in $Out. Run oracle.ps1 first." }
foreach ($image in $images) { Write-Host "  $($image.short): OS $($image.os_version), chunks of $($image.chunk_size)" }

function New-OriginalGpt([byte[]]$Bytes) {
    New-Model 'WPinternals.GPT' @(, [byte[]]$Bytes.Clone()) -Signature @([byte[]])
}

function ConvertTo-Parts($Parts) {
    @(foreach ($part in $Parts) {
            $data = $part.Stream.ToArray()
            [ordered]@{ start_sector = [uint32]$part.StartSector; len = $data.Length; sha256 = Get-Sha256 $data }
        })
}

# ---------------------------------------------------------------------------
# The first sector count and the flash payloads
# ---------------------------------------------------------------------------

function Export-SectorCount($Image) {
    $sizes = @(0x10000, 0x1FFFA, 0x1FFFE, 0x1FFFF, 0x20000, 0x20001, 0x20002, 0x20003, 0x20004, 0x20005, 0x2010B, 0x40000,
        0x8000, 0x100, 0x101, 0x3FF, 0x8, 0x7, 0x6, 0x2, 0x1)
    $cases = @(foreach ($size in $sizes) {
            foreach ($specB in $false, $true) {
                $gpt = New-OriginalGpt $Image.gpt_bytes
                $partition = Invoke-Model $gpt 'GetPartition' @('EFIESP')
                $first = [uint64](Get-Member2 $partition 'FirstSector')
                Set-Member2 $partition 'LastSector' ([uint64]($first + $size - 1))
                $count = Invoke-Recorded { [int](Invoke-Static $ViewModel 'LumiaGetFirstEFIESPSectorCount' @($gpt, $Image.ffu, $specB)) }
                $undo = Invoke-Recorded { , @(ConvertTo-Parts (Invoke-Static $ViewModel 'LumiaGenerateUndoEFIESPFlashPayload' @($gpt, $Image.ffu, $specB))) }
                $payloads = @(foreach ($variant in @(@{ len = [int]($size * 512); seed = 1 }, @{ len = $Image.efiesp.Length; seed = 2 }, @{ len = 0x1000; seed = 3 })) {
                        if ($variant.len -gt 0x4000000) { continue }
                        $newEfiesp = [ImagePatchOracle]::Fill($variant.len, $variant.seed)
                        [ordered]@{
                            new_len = $variant.len
                            seed    = $variant.seed
                            parts   = Invoke-Recorded { , @(ConvertTo-Parts (Invoke-Static $ViewModel 'LumiaGenerateEFIESPFlashPayload' @($newEfiesp, $gpt, $Image.ffu, $specB))) }
                        }
                    })
                [ordered]@{ first_sector = $first; size = $size; spec_b = $specB; count = $count; undo = $undo; payloads = $payloads }
            }
        })
    # Without an EFIESP partition in the partition table.
    $gpt = New-OriginalGpt $Image.gpt_bytes
    Set-Member2 (Invoke-Model $gpt 'GetPartition' @('EFIESP')) 'Name' 'EFIESX'
    $missing = [ordered]@{
        count = Invoke-Recorded { [int](Invoke-Static $ViewModel 'LumiaGetFirstEFIESPSectorCount' @($gpt, $Image.ffu, $true)) }
        undo  = Invoke-Recorded { , @(ConvertTo-Parts (Invoke-Static $ViewModel 'LumiaGenerateUndoEFIESPFlashPayload' @($gpt, $Image.ffu, $true))) }
        parts = Invoke-Recorded { , @(ConvertTo-Parts (Invoke-Static $ViewModel 'LumiaGenerateEFIESPFlashPayload' @($Image.efiesp, $gpt, $Image.ffu, $true))) }
    }
    Save-OracleRecord -Name "sector-count-$($Image.name)" -Data ([ordered]@{
            kind           = 'sector-count'
            ffu            = $Image.path
            chunk_size     = $Image.chunk_size
            efiesp_blob    = $Image.efiesp_blob
            efiesp_sha256  = $Image.efiesp_sha
            gpt_blob       = $Image.gpt_blob
            fill_rule      = 'byte i of a new EFIESP is (i * 13 + seed * 7 + (i >> 8)) & 0xFF'
            cases          = $cases
            missing_efiesp = $missing
        })
}

# ---------------------------------------------------------------------------
# LumiaPatchEFIESP
# ---------------------------------------------------------------------------

function Export-PatchEfiesp($Image, $Donor, [bool]$SpecB) {
    $copy = [byte[]]$Image.efiesp.Clone()
    [void](New-AppPatchEngine)
    $first = Invoke-Recorded { [void](Invoke-Static $ViewModel 'LumiaPatchEFIESP' @($Donor.ffu, $copy, $SpecB)) }
    $afterFirst = [byte[]]$copy.Clone()
    [void](New-AppPatchEngine)
    $second = Invoke-Recorded { [void](Invoke-Static $ViewModel 'LumiaPatchEFIESP' @($Donor.ffu, $copy, $SpecB)) }
    $record = [ordered]@{
        kind          = 'patch-efiesp'
        ffu           = $Image.path
        efiesp_blob   = $Image.efiesp_blob
        efiesp_sha256 = $Image.efiesp_sha
        donor         = $Donor.path
        donor_efiesp_blob = $Donor.efiesp_blob
        spec_b        = $SpecB
        first         = [ordered]@{ ok = $first.ok; error = $first.error; state = Get-EfiespState $Image.efiesp $afterFirst }
        second        = [ordered]@{ ok = $second.ok; error = $second.error; changed = (Get-Sha256 $copy) -ne (Get-Sha256 $afterFirst); state = Get-EfiespState $Image.efiesp $copy }
        undo          = Get-EfiespUndo $afterFirst
    }
    $name = "patch-efiesp-$($Image.short)-$(if ($SpecB) { 'b' } else { 'a' })-donor-$($Donor.short)"
    Save-OracleRecord -Name $name -Data $record
    Write-Host ("    first: {0}; second: {1}" -f $(if ($first.ok) { 'ok' } else { $first.error.message }), $(if ($second.ok) { 'ok' } else { $second.error.message }))
}

# ---------------------------------------------------------------------------
# The image commands of CommandLine.cs
# ---------------------------------------------------------------------------

# The donor part of the image commands: mobilestartup.efi of the donor FFU
# image, written over the one of the target.
function Get-DonorMobileStartup([string]$FfuPath) {
    $supportedFfu = New-Model 'WPinternals.FFU' @([string]$FfuPath) -Signature @([string])
    $supportedEfiesp = [byte[]](Invoke-Model $supportedFfu 'GetPartition' @('EFIESP'))
    $supportedFileSystem = New-FatFileSystem ([IO.MemoryStream]::new($supportedEfiesp))
    $stream = $supportedFileSystem.OpenFile($MobileStartupPath, [IO.FileMode]::Open)
    $memory = [IO.MemoryStream]::new()
    $stream.CopyTo($memory)
    $bytes = $memory.ToArray()
    $memory.Close()
    $stream.Close()
    , $bytes
}

$FailedBootloader = 'Failed to patch bootloader'
$FailedBootloaderSub = 'An error occured while patching Operating System files on the EFIESP partition provided. Make sure no boot files have been tampered with and you use the latest version of the tool. This error cannot be caused by an incorrect Operating System version as the tool automatically uses replacement if the version isn''t supported, unless the replacement files have been tampered with or are not compatible.'
$FailedMainOs = 'Failed to patch MainOS'
$FailedMainOsSub = 'An error occured while patching Operating System files on the MainOS partition you provided. Make sure your phone runs a supported Operating System version.'
$FailedRootSub = 'An error occured while modifying Operating System files on the MainOS partition you provided for Root Access. Make sure your phone runs a supported Operating System version.'

# unlockbootloaderonimage and enablerootaccessonimage, statement by statement.
function Invoke-ImageCommand([string]$Command, [string]$EfiEspImagePath, [string]$MainOsImagePath, [string]$FFUFilePath) {
    $engine = New-AppPatchEngine
    $fileSystemStream = [IO.FileStream]::new($EfiEspImagePath, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite)
    try {
        $unlockedEfiespFileSystem = New-FatFileSystem $fileSystemStream
        if ($FFUFilePath) {
            $supportedMobileStartup = Get-DonorMobileStartup $FFUFilePath
            $mobileStartupStream = $unlockedEfiespFileSystem.OpenFile($MobileStartupPath, [IO.FileMode]::Create, [IO.FileAccess]::Write)
            $mobileStartupStream.Write($supportedMobileStartup, 0, $supportedMobileStartup.Length)
            $mobileStartupStream.Close()
        }
        Set-Member2 $engine 'TargetImage' $unlockedEfiespFileSystem
        if (-not [bool](Invoke-Model $engine 'Patch' @('SecureBootHack-V2-EFIESP'))) { throw (New-OriginalException $FailedBootloader $FailedBootloaderSub) }
        $bcdFileStream = $unlockedEfiespFileSystem.OpenFile($BcdPath, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite)
        try {
            $bcdHive = New-DiscUtilsHive $bcdFileStream
            try { [OriginalBcd]::Unlock($bcdHive) } finally { $bcdHive.Dispose() }
        } finally { $bcdFileStream.Dispose() }
    } finally {
        $fileSystemStream.Dispose()
    }

    if ($MainOsImagePath) {
        $fileSystemStream = [IO.FileStream]::new($MainOsImagePath, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite)
        try {
            $unlockedMainOsFileSystem = [Activator]::CreateInstance($NtfsFileSystemType, [object[]]@($fileSystemStream))
            Set-Member2 $engine 'TargetImage' $unlockedMainOsFileSystem
            if (-not [bool](Invoke-Model $engine 'Patch' @('SecureBootHack-MainOS'))) { throw (New-OriginalException $FailedMainOs $FailedMainOsSub) }
            if ($Command -eq 'enablerootaccessonimage') {
                if (-not [bool](Invoke-Model $engine 'Patch' @('RootAccess-MainOS'))) { throw (New-OriginalException $FailedMainOs $FailedRootSub) }
            }
        } finally {
            $fileSystemStream.Dispose()
        }
    }
}

# unlockbootloaderonmountedimage and enablerootaccessonmountedimage, on
# folders. The patch engine reaches them through DiscUtils.NativeFileSystem
# (see the description at the top).
function Invoke-MountedCommand([string]$Command, [string]$EfiEspImagePath, [string]$MainOsImagePath, [string]$FFUFilePath) {
    $engine = New-AppPatchEngine
    if ($FFUFilePath) {
        $supportedMobileStartup = Get-DonorMobileStartup $FFUFilePath
        $mobileStartupStream = [IO.File]::Open([IO.Path]::Combine($EfiEspImagePath, 'Windows\System32\Boot\mobilestartup.efi'), [IO.FileMode]::Create, [IO.FileAccess]::Write)
        $mobileStartupStream.Write($supportedMobileStartup, 0, $supportedMobileStartup.Length)
        $mobileStartupStream.Close()
    }
    Set-Member2 $engine 'TargetImage' ([DiscUtils.NativeFileSystem]::new($EfiEspImagePath, $false))
    if (-not [bool](Invoke-Model $engine 'Patch' @('SecureBootHack-V2-EFIESP'))) { throw (New-OriginalException $FailedBootloader $FailedBootloaderSub) }
    $bcdFileStream = [IO.File]::Open([IO.Path]::Combine($EfiEspImagePath, 'efi\Microsoft\Boot\BCD'), [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite)
    try {
        $bcdHive = New-DiscUtilsHive $bcdFileStream
        try { [OriginalBcd]::Unlock($bcdHive) } finally { $bcdHive.Dispose() }
    } finally { $bcdFileStream.Dispose() }
    if ($MainOsImagePath) {
        Set-Member2 $engine 'TargetImage' ([DiscUtils.NativeFileSystem]::new($MainOsImagePath, $false))
        if (-not [bool](Invoke-Model $engine 'Patch' @('SecureBootHack-MainOS'))) { throw (New-OriginalException $FailedMainOs $FailedMainOsSub) }
        if ($Command -eq 'enablerootaccessonmountedimage') {
            if (-not [bool](Invoke-Model $engine 'Patch' @('RootAccess-MainOS'))) { throw (New-OriginalException $FailedMainOs $FailedRootSub) }
        }
    }
}

function Get-MainOsFiles([string]$ImagePath) {
    $stream = [IO.File]::OpenRead($ImagePath)
    try {
        $fileSystem = [ImagePatchOracle]::OpenNtfs($stream)
        try {
            $hashes = [ordered]@{}
            foreach ($definition in $MainOsDefinitions) {
                foreach ($path in (Get-DefinitionPaths $definition)) {
                    if ($fileSystem.FileExists($path) -and -not $hashes.Contains($path)) {
                        $file = $fileSystem.OpenFile($path, [IO.FileMode]::Open, [IO.FileAccess]::Read)
                        try { $hashes[$path] = [ImagePatchOracle]::Sha256($file) } finally { $file.Dispose() }
                    }
                }
            }
            $hashes
        } finally { $fileSystem.Dispose() }
    } finally { $stream.Dispose() }
}

function Export-ImageCommands($Image, $Donor) {
    $efiespPath = Join-Path $work 'EFIESP.img'
    $steps = [Collections.Generic.List[object]]::new()

    # EFIESP alone, without and with a donor.
    foreach ($donorPath in @($null, $Donor.path)) {
        [IO.File]::WriteAllBytes($efiespPath, $Image.efiesp)
        $result = Invoke-Recorded { Invoke-ImageCommand 'unlockbootloaderonimage' $efiespPath $null $donorPath }
        $after = [IO.File]::ReadAllBytes($efiespPath)
        $steps.Add([ordered]@{
                command = 'unlockbootloaderonimage'; fresh = $true; main_os = $false; donor = $donorPath
                ok = $result.ok; error = $result.error; efiesp = Get-EfiespState $Image.efiesp $after
            })
        Write-Host ("    unlockbootloaderonimage donor={0}: {1}" -f [bool]$donorPath, $(if ($result.ok) { 'ok' } else { $result.error.message }))
    }

    $mainOs = $null
    if (-not $SkipMainOs) {
        $pristine = Join-Path $work 'MainOS.img'
        $mainOsPath = Join-Path $work 'MainOS-work.img'
        Remove-Item -LiteralPath $pristine, $mainOsPath -Force -ErrorAction Ignore
        [void](Invoke-Model $Image.ffu 'WritePartition' @('MainOS', [string]$pristine, $false) -Signature @([string], [string], [bool]))
        Copy-Item -LiteralPath $pristine -Destination $mainOsPath
        $mainOs = [ordered]@{
            len    = (Get-Item -LiteralPath $pristine).Length
            sha256 = Get-FileSha256 $pristine
            files  = Get-MainOsFiles $pristine
        }

        # The commands with MainOS, one after the other on the same images,
        # as a user would run them.
        [IO.File]::WriteAllBytes($efiespPath, $Image.efiesp)
        $sequence = @(
            @{ command = 'unlockbootloaderonimage'; donor = $Donor.path },
            @{ command = 'enablerootaccessonimage'; donor = $null },
            @{ command = 'enablerootaccessonimage'; donor = $null }
        )
        $first = $true
        foreach ($entry in $sequence) {
            $result = Invoke-Recorded { Invoke-ImageCommand $entry.command $efiespPath $mainOsPath $entry.donor }
            $after = [IO.File]::ReadAllBytes($efiespPath)
            $steps.Add([ordered]@{
                    command = $entry.command; fresh = $first; main_os = $true; donor = $entry.donor
                    ok = $result.ok; error = $result.error; efiesp = Get-EfiespState $Image.efiesp $after
                    main_os_files = Get-MainOsFiles $mainOsPath
                    main_os_changed = @([ImagePatchOracle]::ChangedRanges($pristine, $mainOsPath))
                })
            Write-Host ("    {0} with MainOS: {1}" -f $entry.command, $(if ($result.ok) { 'ok' } else { $result.error.message }))
            $first = $false
        }
        $mainOs.efiesp_undo = Get-EfiespUndo ([IO.File]::ReadAllBytes($efiespPath))
        Remove-Item -LiteralPath $pristine, $mainOsPath -Force
    }

    Save-OracleRecord -Name "image-$($Image.short)" -Data ([ordered]@{
            kind          = 'image'
            ffu           = $Image.path
            efiesp_blob   = $Image.efiesp_blob
            efiesp_sha256 = $Image.efiesp_sha
            main_os       = $mainOs
            steps         = $steps.ToArray()
        })
}

# The commands for mounted images, on folders with the files of EFIESP and
# the files of the MainOS definitions.
function Export-MountedCommands($Image, $Donor) {
    $steps = [Collections.Generic.List[object]]::new()
    $mainOsFiles = $null
    if (-not $SkipMainOs) {
        $mainOsFiles = [ordered]@{}
        $stream = [IO.MemoryStream]::new()
        # The files of the definitions, read from the FFU image with the original.
        $pristine = Join-Path $work 'MainOS.img'
        Remove-Item -LiteralPath $pristine -Force -ErrorAction Ignore
        [void](Invoke-Model $Image.ffu 'WritePartition' @('MainOS', [string]$pristine, $false) -Signature @([string], [string], [bool]))
        $file = [IO.File]::OpenRead($pristine)
        try {
            $fileSystem = [ImagePatchOracle]::OpenNtfs($file)
            try {
                foreach ($definition in $MainOsDefinitions) {
                    foreach ($path in (Get-DefinitionPaths $definition)) {
                        if ($fileSystem.FileExists($path) -and -not $mainOsFiles.Contains($path)) {
                            $mainOsFiles[$path] = Read-FileOfImage $fileSystem $path
                        }
                    }
                }
            } finally { $fileSystem.Dispose() }
        } finally { $file.Dispose() }
        Remove-Item -LiteralPath $pristine -Force
    }

    $previous = [Environment]::CurrentDirectory
    [Environment]::CurrentDirectory = $work
    try {
        foreach ($variant in @(
                @{ command = 'unlockbootloaderonmountedimage'; donor = $null; main_os = $false },
                @{ command = 'unlockbootloaderonmountedimage'; donor = $Donor.path; main_os = $false },
                @{ command = 'unlockbootloaderonmountedimage'; donor = $Donor.path; main_os = $true },
                @{ command = 'enablerootaccessonmountedimage'; donor = $Donor.path; main_os = $true })) {
            if ($variant.main_os -and $null -eq $mainOsFiles) { continue }
            foreach ($folder in 'efiesp', 'mainos') { Remove-Item -LiteralPath (Join-Path $work $folder) -Recurse -Force -ErrorAction Ignore }
            # The files of EFIESP that the commands use, by their long names.
            $fileSystem = New-FatFileSystem ([IO.MemoryStream]::new($Image.efiesp, $false))
            try {
                foreach ($path in $MountedEfiespFiles) {
                    if (-not $fileSystem.FileExists($path)) { continue }
                    $target = Join-Path (Join-Path $work 'efiesp') $path
                    [void](New-Item -ItemType Directory -Force -Path (Split-Path $target -Parent))
                    [IO.File]::WriteAllBytes($target, (Read-FileOfImage $fileSystem $path))
                }
            } finally { $fileSystem.Dispose() }
            if ($variant.main_os) {
                foreach ($entry in $mainOsFiles.GetEnumerator()) {
                    $target = Join-Path (Join-Path $work 'mainos') $entry.Key
                    [void](New-Item -ItemType Directory -Force -Path (Split-Path $target -Parent))
                    [IO.File]::WriteAllBytes($target, $entry.Value)
                }
            }
            $mainOsArgument = if ($variant.main_os) { Join-Path $work 'mainos' } else { $null }
            $result = Invoke-Recorded { Invoke-MountedCommand $variant.command (Join-Path $work 'efiesp') $mainOsArgument $variant.donor }
            # The patch engine leaves the files it has read open when no version
            # matches. The garbage collector closes them.
            [GC]::Collect()
            [GC]::WaitForPendingFinalizers()
            $efiespHashes = [ordered]@{}
            foreach ($file in (Get-ChildItem -LiteralPath (Join-Path $work 'efiesp') -Recurse -File | Sort-Object FullName)) {
                $efiespHashes[$file.FullName.Substring((Join-Path $work 'efiesp').Length + 1)] = Get-FileSha256 $file.FullName
            }
            $mainOsHashes = $null
            if ($variant.main_os) {
                $mainOsHashes = [ordered]@{}
                foreach ($path in $mainOsFiles.Keys) { $mainOsHashes[$path] = Get-FileSha256 (Join-Path (Join-Path $work 'mainos') $path) }
            }
            $steps.Add([ordered]@{
                    command = $variant.command; donor = $variant.donor; main_os = $variant.main_os
                    ok = $result.ok; error = $result.error
                    efiesp_files = $efiespHashes
                    bcd_tree = Invoke-Recorded { Get-BcdTreeOfFile (Join-Path $work 'efiesp\efi\Microsoft\Boot\BCD') }
                    main_os_files = $mainOsHashes
                })
            Write-Host ("    {0} donor={1} mainos={2}: {3}" -f $variant.command, [bool]$variant.donor, $variant.main_os, $(if ($result.ok) { 'ok' } else { $result.error.message }))
        }
    } finally {
        [Environment]::CurrentDirectory = $previous
        foreach ($folder in 'efiesp', 'mainos') { Remove-Item -LiteralPath (Join-Path $work $folder) -Recurse -Force -ErrorAction Ignore }
    }

    $mainOsRecord = $null
    if ($null -ne $mainOsFiles) {
        $mainOsRecord = [ordered]@{}
        foreach ($entry in $mainOsFiles.GetEnumerator()) { $mainOsRecord[$entry.Key] = Get-Sha256 $entry.Value }
    }
    Save-OracleRecord -Name "mounted-$($Image.short)" -Data ([ordered]@{
            kind          = 'mounted'
            ffu           = $Image.path
            efiesp_blob   = $Image.efiesp_blob
            efiesp_sha256 = $Image.efiesp_sha
            main_os_files = $mainOsRecord
            steps         = $steps.ToArray()
        })
}

# ---------------------------------------------------------------------------
# The checks of the root access flow, on disk images
# ---------------------------------------------------------------------------

function New-MassStorage([string]$ImagePath) {
    $type = Get-ModelType 'WPinternals.MassStorage'
    $storage = [Runtime.CompilerServices.RuntimeHelpers]::GetUninitializedObject($type)
    Set-Member2 $storage 'hVolume' ([IntPtr](-1))
    Set-Member2 $storage 'hDrive' ([IntPtr](-1))
    Set-Member2 $storage 'PhysicalDrive' ([string]$ImagePath)
    $storage
}

function Export-DiskChecks($Image) {
    $uefi = [byte[]](Invoke-Model $Image.ffu 'GetPartition' @('UEFI'))
    foreach ($variant in 'plain', 'v11') {
        $gpt = New-OriginalGpt $Image.gpt_bytes
        if ($variant -eq 'v11') {
            Set-Member2 (Invoke-Model $gpt 'GetPartition' @('UEFI_BS_NV')) 'Name' 'BACKUP_BS_NV'
        }
        $table = [byte[]](Invoke-Model $gpt 'Rebuild')
        $uefiPartition = Invoke-Model $gpt 'GetPartition' @('UEFI')
        $uefiFirst = [uint64](Get-Member2 $uefiPartition 'FirstSector')
        $sectors = $uefiFirst + [uint64](Get-Member2 $uefiPartition 'SizeInSectors')
        $disk = [byte[]]::new($sectors * 512)
        [Array]::Copy($table, 0, $disk, 512, [Math]::Min($table.Length, 33 * 512))
        [Array]::Copy($uefi, 0, $disk, [long]$uefiFirst * 512, $uefi.Length)
        $diskPath = Join-Path $work 'disk.img'
        [IO.File]::WriteAllBytes($diskPath, $disk)

        $storage = New-MassStorage $diskPath
        $notifier = [Runtime.CompilerServices.RuntimeHelpers]::GetUninitializedObject((Get-ModelType 'WPinternals.PhoneNotifierViewModel'))
        Set-Member2 $notifier 'CurrentModel' $storage
        $viewModel = [Runtime.CompilerServices.RuntimeHelpers]::GetUninitializedObject((Get-ModelType 'WPinternals.LumiaUnlockRootViewModel'))
        Set-Member2 $viewModel 'PhoneNotifier' $notifier
        $newBootloader = Invoke-Recorded { [bool](Invoke-Model $viewModel 'HasNewBootloaderFromMassStorage') }
        [void](Invoke-Model $storage 'CloseVolume')
        $v11 = Invoke-Recorded { [bool](Invoke-Model $viewModel 'HasV11PatchesFromMassStorage') }
        [void](Invoke-Model $storage 'CloseVolume')
        Remove-Item -LiteralPath $diskPath -Force

        Save-OracleRecord -Name "disk-$($Image.short)-$variant" -Data ([ordered]@{
                kind               = 'disk'
                ffu                = $Image.path
                variant            = $variant
                rule               = 'sector 0 is zeros; from sector 1 on the partition table (33 sectors at most); the UEFI partition at its place; zeros elsewhere; as many sectors as the end of UEFI'
                sectors            = $sectors
                gpt                = ConvertTo-Payload $table
                uefi               = ConvertTo-Payload $uefi
                has_new_bootloader = $newBootloader
                has_v11_patches    = $v11
            })
        Write-Host ("    {0}: new boot loader {1}, V1.1 patches {2}" -f $variant, $newBootloader.value, $v11.value)
    }
}

# ---------------------------------------------------------------------------
# A small NTFS volume with the files of the MainOS definitions
# ---------------------------------------------------------------------------

function Export-SmallMainOs($Image) {
    $pristine = Join-Path $work 'MainOS.img'
    Remove-Item -LiteralPath $pristine -Force -ErrorAction Ignore
    [void](Invoke-Model $Image.ffu 'WritePartition' @('MainOS', [string]$pristine, $false) -Signature @([string], [string], [bool]))
    $files = [ordered]@{}
    $file = [IO.File]::OpenRead($pristine)
    try {
        $fileSystem = [ImagePatchOracle]::OpenNtfs($file)
        try {
            foreach ($definition in $MainOsDefinitions) {
                foreach ($path in (Get-DefinitionPaths $definition)) {
                    if ($fileSystem.FileExists($path) -and -not $files.Contains($path)) { $files[$path] = Read-FileOfImage $fileSystem $path }
                }
            }
        } finally { $fileSystem.Dispose() }
    } finally { $file.Dispose() }
    Remove-Item -LiteralPath $pristine -Force

    # The volume: 0x10000 sectors, made by DiscUtils with the folders the
    # phone has and the files of the definitions.
    $sectorCount = 0x10000
    $volume = [IO.MemoryStream]::new()
    $volume.SetLength($sectorCount * 512)
    $geometry = [DiscUtils.Geometry]::FromCapacity($sectorCount * 512)
    $fileSystem = [DiscUtils.Ntfs.NtfsFileSystem]::Format($volume, 'MainOS', $geometry, 0, $sectorCount)
    try {
        foreach ($folder in 'EFIESP', 'DPP', 'Data', 'Windows\System32\Boot') { $fileSystem.CreateDirectory($folder) }
        foreach ($entry in $files.GetEnumerator()) {
            $folder = Split-Path $entry.Key -Parent
            if (-not $fileSystem.DirectoryExists($folder)) { $fileSystem.CreateDirectory($folder) }
            $stream = $fileSystem.OpenFile($entry.Key, [IO.FileMode]::Create, [IO.FileAccess]::ReadWrite)
            try { $stream.Write($entry.Value, 0, $entry.Value.Length) } finally { $stream.Dispose() }
        }
    } finally { $fileSystem.Dispose() }
    $pristineVolume = $volume.ToArray()
    # NtfsFileSystem.Format leaves out the jump instruction and the signature
    # of the boot sector, and its copy in the last sector, which Windows and
    # the NTFS code of the port both require. DiscUtils does not read them.
    foreach ($offset in 0, (($sectorCount - 1) * 512)) {
        if ([Text.Encoding]::ASCII.GetString($pristineVolume, $offset + 3, 4) -ne 'NTFS') { continue }
        $pristineVolume[$offset] = 0xEB
        $pristineVolume[$offset + 1] = 0x52
        $pristineVolume[$offset + 2] = 0x90
        $pristineVolume[$offset + 0x1FE] = 0x55
        $pristineVolume[$offset + 0x1FF] = 0xAA
    }

    # The patch engine of the original on it, as the mass storage flows run it.
    $workVolume = [IO.MemoryStream]::new()
    $workVolume.Write($pristineVolume, 0, $pristineVolume.Length)
    $steps = @(foreach ($name in 'RootAccess-MainOS', 'SecureBootHack-MainOS', 'SecureBootHack-MainOS') {
            $fileSystem = [ImagePatchOracle]::OpenNtfs($workVolume)
            try {
                $engine = New-AppPatchEngine
                Set-Member2 $engine 'TargetImage' $fileSystem
                $result = Invoke-Recorded { [bool](Invoke-Model $engine 'Patch' @([string]$name)) }
                $hashes = [ordered]@{}
                foreach ($path in $files.Keys) {
                    $stream = $fileSystem.OpenFile($path, [IO.FileMode]::Open, [IO.FileAccess]::Read)
                    try { $hashes[$path] = [ImagePatchOracle]::Sha256($stream) } finally { $stream.Dispose() }
                }
            } finally { $fileSystem.Dispose() }
            [ordered]@{ definition = $name; ok = $result.ok; patched = $result.value; error = $result.error; files = $hashes }
        })
    $source = [ordered]@{}
    foreach ($entry in $files.GetEnumerator()) { $source[$entry.Key] = Get-Sha256 $entry.Value }
    Save-OracleRecord -Name 'small-mainos' -Data ([ordered]@{
            kind         = 'small-mainos'
            ffu          = $Image.path
            sector_count = $sectorCount
            volume       = ConvertTo-Payload $pristineVolume
            files        = $source
            steps        = $steps
        })
    Write-Host ("    {0}" -f (($steps | ForEach-Object { "$($_.definition)=$($_.patched)" }) -join ', '))
}

# ---------------------------------------------------------------------------

try {
    foreach ($image in $images) {
        Write-Host "  sector counts and payloads of $($image.short)"
        Export-SectorCount $image
    }
    foreach ($image in $images) {
        foreach ($donor in $images) {
            foreach ($specB in $false, $true) {
                Write-Host "  LumiaPatchEFIESP on $($image.short), donor $($donor.short), Spec $(if ($specB) { 'B' } else { 'A' })"
                Export-PatchEfiesp $image $donor $specB
            }
        }
    }
    for ($index = 0; $index -lt $images.Count; $index++) {
        $image = $images[$index]
        # The donor is the newest image: the one with the supported version.
        $donor = $images | Sort-Object { [Version]($_.os_version -replace '[^0-9.].*$', '') } | Select-Object -Last 1
        Write-Host "  image commands on $($image.short), donor $($donor.short)"
        Export-ImageCommands $image $donor
        Write-Host "  mounted image commands on $($image.short), donor $($donor.short)"
        Export-MountedCommands $image $donor
        Write-Host "  disk checks on $($image.short)"
        Export-DiskChecks $image
    }
    if (-not $SkipMainOs) {
        # The volume of an image on which the definitions apply.
        $source = $images | Where-Object { $_.short -eq 'RM1104' } | Select-Object -First 1
        if (-not $source) { $source = $images[0] }
        Write-Host "  small MainOS volume from $($source.short)"
        Export-SmallMainOs $source
    }
} finally {
    [GC]::Collect()
    [GC]::WaitForPendingFinalizers()
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Ignore
}
