<#
.SYNOPSIS
    Records what the original does with the disk of a phone in Mass Storage
    mode and with the files of its MainOS volume. The tests of the wpi-storage
    crate compare the port against this.

.DESCRIPTION
    No phone and no disk of this PC is involved: everything runs on image
    files below <Out>.

    Disk operations. The MassStorage class of the original opens its disk by a
    path, which is a file here: an image with the partition table of a real
    phone (from a record of oracle.ps1) and sectors that tell their number.
    The object is made without its constructor, which would look through the
    disks of this PC. Every step starts from a fresh copy of the image.

    Files of MainOS. The original patches the files of a mounted phone through
    the drive letter that Windows gives the volume, and the files of an image
    through DiscUtils. This script takes the MainOS partition out of every FFU
    image in the repository with the original, lists it with DiscUtils, and
    runs the patch engine of the original on a copy: the definitions
    SecureBootHack-MainOS and RootAccess-MainOS of PatchDefinitions.xml, and
    a definition that is made here for files of the image that are stored in
    different ways (in fragments, in one piece, in the file record).

    The partition images are several GB each. They are removed at the end.

    Records, in <Out>\usb\wpi-storage:

        disk-ops   the steps on the disk image, with results and image hashes
        ntfs-*     one MainOS volume: listing, sample files, patch results

    With -Verify, nothing is recorded. The script then reads the volumes that
    the Rust test has patched with DiscUtils, and compares every patched file
    with the hash that the test expects. The test writes the volumes and a
    manifest when WPI_STORAGE_KEEP_DIR names a folder:

        $env:WPI_ORACLE_DIR = 'rust\target\oracle'
        $env:WPI_STORAGE_KEEP_DIR = 'rust\target\agent-wpi-storage\scratch\keep'
        cargo test -p wpi-storage --test oracle
        pwsh rust\tools\oracle\usb\wpi-storage.ps1 -Verify $env:WPI_STORAGE_KEEP_DIR

.PARAMETER Assembly
    Path of a built WPinternals.dll. The DiscUtils libraries next to it are used.

.PARAMETER Out
    The oracle folder, as given to oracle.ps1.

.PARAMETER Verify
    A folder with manifest.json of the Rust test. See above.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle'),
    [string]$Verify = ''
)

. (Join-Path $PSScriptRoot '..\usb-common.ps1')

$Assembly = [IO.Path]::GetFullPath($Assembly)
$Out = [IO.Path]::GetFullPath($Out)
$binaries = Split-Path $Assembly -Parent

# ---------------------------------------------------------------------------
# The libraries
# ---------------------------------------------------------------------------

foreach ($library in 'DiscUtils.Streams', 'DiscUtils.Core', 'DiscUtils.Ntfs') {
    [void][Reflection.Assembly]::LoadFrom((Join-Path $binaries "$library.dll"))
}

# The loops over tens of thousands of files are too slow in PowerShell. (The
# warning that is ignored says that DiscUtils was built for an older .NET.)
Add-Type -IgnoreWarnings -WarningAction Ignore -ReferencedAssemblies @(
    (Join-Path $binaries 'DiscUtils.Ntfs.dll'), (Join-Path $binaries 'DiscUtils.Core.dll'),
    (Join-Path $binaries 'DiscUtils.Streams.dll'),
    'System.Runtime', 'System.Collections', 'System.Linq', 'System.Memory', 'netstandard',
    'System.Security.Cryptography', 'System.IO.FileSystem', 'System.Text.Encoding.Extensions'
) -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using DiscUtils.Ntfs;
using DiscUtils.Ntfs.Internals;

public static class NtfsOracle
{
    public static NtfsFileSystem Open(Stream stream)
    {
        NtfsFileSystem fileSystem = new NtfsFileSystem(stream);
        // The files of the phone are hidden and system files for the most part.
        fileSystem.NtfsOptions.HideHiddenFiles = false;
        fileSystem.NtfsOptions.HideSystemFiles = false;
        fileSystem.NtfsOptions.FileLengthFromDirectoryEntries = false;
        return fileSystem;
    }

    // One line for every file and folder: F or D, the length, the attributes
    // as a number, and the path. A folder that is a reparse point is listed
    // and not entered. An entry that DiscUtils cannot read is listed as E.
    public static string List(NtfsFileSystem fileSystem)
    {
        StringBuilder lines = new StringBuilder();
        Stack<string> folders = new Stack<string>();
        folders.Push("");
        while (folders.Count > 0)
        {
            string folder = folders.Pop();
            string[] files = fileSystem.GetFiles(folder);
            Array.Sort(files, StringComparer.Ordinal);
            foreach (string file in files)
            {
                string path = file.TrimStart('\\');
                try
                {
                    int attributes = (int)fileSystem.GetAttributes(path);
                    long length = fileSystem.GetFileLength(path);
                    lines.Append("F\t").Append(length).Append('\t').Append(attributes).Append('\t').Append(path).Append('\n');
                }
                catch (Exception exception)
                {
                    lines.Append("E\t0\t0\t").Append(path).Append('\t').Append(exception.GetType().Name).Append('\n');
                }
            }
            string[] subfolders = fileSystem.GetDirectories(folder);
            Array.Sort(subfolders, StringComparer.Ordinal);
            foreach (string subfolder in subfolders)
            {
                string path = subfolder.TrimStart('\\');
                int attributes = (int)fileSystem.GetAttributes(path);
                lines.Append("D\t0\t").Append(attributes).Append('\t').Append(path).Append('\n');
                if ((attributes & (int)FileAttributes.ReparsePoint) == 0)
                {
                    folders.Push(path);
                }
            }
        }
        return lines.ToString();
    }

    public static string Sha256(NtfsFileSystem fileSystem, string path)
    {
        using (Stream stream = fileSystem.OpenFile(path, FileMode.Open, FileAccess.Read))
        using (SHA256 sha = SHA256.Create())
        {
            return Convert.ToHexString(sha.ComputeHash(stream)).ToLowerInvariant();
        }
    }

    public static byte[] ReadAll(NtfsFileSystem fileSystem, string path)
    {
        using (Stream stream = fileSystem.OpenFile(path, FileMode.Open, FileAccess.Read))
        using (MemoryStream copy = new MemoryStream())
        {
            stream.CopyTo(copy);
            return copy.ToArray();
        }
    }

    // First cluster and number of clusters of every run of the file.
    public static long[] Clusters(NtfsFileSystem fileSystem, string path)
    {
        List<long> flat = new List<long>();
        foreach (var range in fileSystem.PathToClusters(path))
        {
            flat.Add(range.Offset);
            flat.Add(range.Count);
        }
        return flat.ToArray();
    }

    // 1 when the content of the file is in its file record, 0 when it is in
    // clusters, -1 when the record has no content: then it is in another
    // record of the file, or the file has none.
    public static int IsResident(NtfsFileSystem fileSystem, string path)
    {
        long record = fileSystem.GetFileId(path) & 0xFFFFFFFFFFFFL;
        MasterFileTableEntry entry = fileSystem.GetMasterFileTable()[record];
        foreach (GenericAttribute attribute in entry.Attributes)
        {
            if (attribute.AttributeType == AttributeType.Data && string.IsNullOrEmpty(attribute.Name))
            {
                return attribute.IsResident ? 1 : 0;
            }
        }
        return -1;
    }
}

public static class OracleData
{
    // The bytes that the steps write: the Rust test makes the same.
    public static byte[] Fill(int length, int seed)
    {
        byte[] data = new byte[length];
        for (int index = 0; index < length; index++)
        {
            data[index] = (byte)(index * 13 + seed * 7 + (index >> 8));
        }
        return data;
    }

    // A disk: sector 0 is empty, the partition table follows, and every
    // later sector holds its number and then a byte that depends on it.
    public static byte[] Disk(int sectors, byte[] partitionTable)
    {
        byte[] disk = new byte[sectors * 0x200];
        for (int sector = 0; sector < sectors; sector++)
        {
            int offset = sector * 0x200;
            Array.Fill(disk, (byte)(sector % 251), offset, 0x200);
            BitConverter.TryWriteBytes(new Span<byte>(disk, offset, 4), sector);
        }
        Array.Clear(disk, 0, 0x200);
        Array.Copy(partitionTable, 0, disk, 0x200, partitionTable.Length);
        return disk;
    }
}
'@

function Get-FileSha256([string]$Path) {
    $stream = [IO.File]::OpenRead($Path)
    try {
        [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream)).ToLowerInvariant()
    } finally {
        $stream.Dispose()
    }
}

function Open-Ntfs([string]$Path, [switch]$Write) {
    $access = if ($Write) { [IO.FileAccess]::ReadWrite } else { [IO.FileAccess]::Read }
    $stream = [IO.File]::Open($Path, [IO.FileMode]::Open, $access, [IO.FileShare]::Read)
    try {
        $fileSystem = [NtfsOracle]::Open($stream)
    } catch {
        $stream.Dispose()
        throw
    }
    $script:NtfsStreams[$fileSystem] = $stream
    $fileSystem
}

# DiscUtils does not close the file of a volume.
$script:NtfsStreams = @{}
function Close-Ntfs($FileSystem) {
    $FileSystem.Dispose()
    $script:NtfsStreams[$FileSystem].Dispose()
    $script:NtfsStreams.Remove($FileSystem)
}

# ---------------------------------------------------------------------------
# -Verify: read what the Rust test has patched
# ---------------------------------------------------------------------------

if ($Verify) {
    $manifest = Get-Content -Raw -LiteralPath (Join-Path $Verify 'manifest.json') | ConvertFrom-Json
    $failed = 0
    $checked = 0
    foreach ($image in $manifest.images) {
        Write-Host "$($image.image):"
        $fileSystem = Open-Ntfs $image.image
        try {
            foreach ($file in $image.files) {
                $checked++
                $problem = $null
                try {
                    if (-not $fileSystem.FileExists($file.path)) {
                        $problem = 'DiscUtils does not find it'
                    } else {
                        # The folder of the file is read, too.
                        $folder = Split-Path $file.path -Parent
                        $names = @($fileSystem.GetFiles($folder) | ForEach-Object { $_.TrimStart('\') })
                        $hash = [NtfsOracle]::Sha256($fileSystem, $file.path)
                        if ($names -inotcontains $file.path) {
                            $problem = 'its folder does not list it'
                        } elseif ($hash -ne $file.sha256) {
                            $problem = "DiscUtils reads $hash, the test expects $($file.sha256)"
                        } elseif ($fileSystem.GetFileLength($file.path) -ne $file.len) {
                            $problem = 'its length has changed'
                        }
                    }
                } catch {
                    $problem = (Get-RootException $_).Message
                }
                if ($problem) {
                    $failed++
                    Write-Host "  FAILED $($file.path): $problem"
                } else {
                    Write-Host "  ok     $($file.path)"
                }
            }
        } finally {
            Close-Ntfs $fileSystem
        }
    }
    Write-Host "verify: $checked files of $(@($manifest.images).Count) volumes read with DiscUtils, $failed failed"
    if ($failed -gt 0 -or $checked -eq 0) { exit 1 }
    exit 0
}

Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'wpi-storage'

$work = Join-Path $Out 'usb\wpi-storage-work'
Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Ignore
[void](New-Item -ItemType Directory -Force -Path $work)

# ---------------------------------------------------------------------------
# Disk operations
# ---------------------------------------------------------------------------

# The object of the original, without its constructor: that one asks Windows
# for the disks of this PC. The fields are set as the constructor leaves them,
# with a file in place of the disk.
function New-MassStorage([string]$ImagePath) {
    $type = Get-ModelType 'WPinternals.MassStorage'
    $storage = [Runtime.CompilerServices.RuntimeHelpers]::GetUninitializedObject($type)
    Set-Member2 $storage 'hVolume' ([IntPtr](-1))
    Set-Member2 $storage 'hDrive' ([IntPtr](-1))
    Set-Member2 $storage 'PhysicalDrive' ([string]$ImagePath)
    $storage
}

function Export-DiskOperations {
    # The partition table of a real phone.
    $source = Get-ChildItem -LiteralPath $Out -Filter 'RM1077*.ffu.json' | Select-Object -First 1
    if (-not $source) { $source = Get-ChildItem -LiteralPath $Out -Filter '*.ffu.json' | Select-Object -First 1 }
    if (-not $source) { throw "No record of an FFU image in $Out. Run oracle.ps1 first." }
    $gptBlob = (Get-Content -Raw -LiteralPath $source.FullName | ConvertFrom-Json).gpt.buffer_blob
    $gptBytes = [IO.File]::ReadAllBytes((Join-Path $Out $gptBlob))
    # The buffer of the original starts at sector 1.
    $table = [byte[]]::new(33 * 0x200)
    [Array]::Copy($gptBytes, 0, $table, 0, [Math]::Min($gptBytes.Length, $table.Length))

    $sectors = 0x12000
    $pristineBytes = [OracleData]::Disk($sectors, $table)
    $pristine = Join-Path $work 'disk.img'
    [IO.File]::WriteAllBytes($pristine, $pristineBytes)
    $pristineHash = Get-Sha256 $pristineBytes

    $image = Join-Path $work 'disk-work.img'
    $inputFile = Join-Path $work 'input.bin'
    $outputFile = Join-Path $work 'output.bin'

    # The partition table as the original reads it from its disk.
    $storage = New-MassStorage $pristine
    $read = [byte[]](Invoke-Model $storage 'ReadSectors' @([uint64]1, [uint64]33) -Signature @([uint64], [uint64]))
    $gpt = New-Model 'WPinternals.GPT' @(, $read) -Signature @([byte[]])
    $partitions = @(foreach ($partition in (Get-Member2 $gpt 'Partitions')) {
            [ordered]@{
                name         = Get-Member2 $partition 'Name'
                first_sector = [uint64](Get-Member2 $partition 'FirstSector')
                last_sector  = [uint64](Get-Member2 $partition 'LastSector')
            }
        })

    $definitions = @(
        @{ op = 'read_sectors'; start = 1; count = 33 }
        @{ op = 'read_sectors'; start = 0xD000; count = 4 }
        @{ op = 'read_sectors'; start = 0; count = 1 }
        @{ op = 'read_sectors'; start = 0x11FFE; count = 4 }
        @{ op = 'read_sectors'; start = 0x12000; count = 1 }
        @{ op = 'dump_sectors'; start = 0xF000; count = 0x1000 }
        @{ op = 'dump_sectors'; start = 0x11000; count = 0x3E8 }
        @{ op = 'dump_sectors'; start = 0x9000; count = 0x20 }
        @{ op = 'dump_sectors'; start = 0x9000; count = 0x80 }
        @{ op = 'dump_sectors'; start = 0x9000; count = 0x81 }
        @{ op = 'dump_sectors'; start = 0x9000; count = 0 }
        @{ op = 'dump_sectors'; start = 0x11F00; count = 0x200 }
        @{ op = 'backup_partition'; name = 'TZ' }
        @{ op = 'backup_partition'; name = 'DDR' }
        @{ op = 'backup_partition'; name = 'UEFI' }
        @{ op = 'backup_partition'; name = 'uefi' }
        @{ op = 'backup_partition'; name = 'NOPE' }
        @{ op = 'backup_partition'; name = 'WINSECAPP' }
        @{ op = 'write_sectors'; start = 0xD010; len = 0x600; seed = 1 }
        @{ op = 'write_sectors'; start = 0xD010; len = 0x250; seed = 2 }
        @{ op = 'write_sectors'; start = 0; len = 0x200; seed = 3 }
        @{ op = 'write_sectors'; start = 0x11FFF; len = 0x200; seed = 4 }
        @{ op = 'write_sectors_from_file'; start = 0x5000; len = 0x20400; seed = 5 }
        @{ op = 'write_sectors_from_file'; start = 0x5000; len = 0x8000; seed = 6 }
        @{ op = 'write_sectors_from_file'; start = 0x5000; len = 0x10300; seed = 7 }
        @{ op = 'write_sectors_from_file'; start = 0x5000; len = 0x100; seed = 8 }
        @{ op = 'restore_partition'; name = 'TZ'; len = 0x3E8 * 0x200; seed = 9 }
        @{ op = 'restore_partition'; name = 'UEFI'; len = 0x100 * 0x200; seed = 10 }
        @{ op = 'restore_partition'; name = 'TZ'; len = 0x3E9 * 0x200; seed = 11 }
        @{ op = 'restore_partition'; name = 'DDR'; len = 0x20 * 0x200 + 0x80; seed = 12 }
        @{ op = 'restore_partition'; name = 'tz'; len = 0x3E8 * 0x200; seed = 13 }
        @{ op = 'restore_partition'; name = 'NOPE'; len = 0x200; seed = 14 }
        @{ op = 'restore_partition'; name = 'UEFI'; len = 0x10300; seed = 15 }
    )

    $steps = @(foreach ($definition in $definitions) {
            Copy-Item -LiteralPath $pristine -Destination $image -Force
            Remove-Item -LiteralPath $outputFile -Force -ErrorAction Ignore
            $step = [ordered]@{ op = $definition.op }
            foreach ($key in 'start', 'count', 'name', 'len', 'seed') {
                if ($definition.ContainsKey($key)) { $step[$key] = $definition[$key] }
            }
            if ($definition.ContainsKey('seed')) {
                $data = [OracleData]::Fill($definition.len, $definition.seed)
                [IO.File]::WriteAllBytes($inputFile, $data)
            }

            $storage = New-MassStorage $image
            $result = Invoke-Recorded {
                switch ($definition.op) {
                    'read_sectors' {
                        $bytes = [byte[]](Invoke-Model $storage 'ReadSectors' @([uint64]$definition.start, [uint64]$definition.count) -Signature @([uint64], [uint64]))
                        ConvertTo-Payload $bytes
                    }
                    'dump_sectors' {
                        [void](Invoke-Model $storage 'DumpSectors' @([uint64]$definition.start, [uint64]$definition.count, [string]$outputFile) -Signature @([uint64], [uint64], [string]))
                    }
                    'backup_partition' {
                        [void](Invoke-Model $storage 'BackupPartition' @([string]$definition.name, [string]$outputFile) -Signature @([string], [string]))
                    }
                    'write_sectors' {
                        [void](Invoke-Model $storage 'WriteSectors' @([uint64]$definition.start, $data) -Signature @([uint64], [byte[]]))
                    }
                    'write_sectors_from_file' {
                        [void](Invoke-Model $storage 'WriteSectors' @([uint64]$definition.start, [string]$inputFile) -Signature @([uint64], [string]))
                    }
                    'restore_partition' {
                        [void](Invoke-Model $storage 'RestorePartition' @([string]$inputFile, [string]$definition.name) -Signature @([string], [string]))
                    }
                    default { throw "unknown step $($definition.op)" }
                }
            }
            # A step that fails leaves the file open.
            [void](Invoke-Model $storage 'CloseVolume')

            $step.ok = $result.ok
            $step.error = $result.error
            if ($definition.op -eq 'read_sectors') {
                $step.data = $result.value
            } elseif (Test-Path -LiteralPath $outputFile) {
                $step.output = ConvertTo-Payload ([IO.File]::ReadAllBytes($outputFile))
            } else {
                $step.output = $null
            }
            $after = [IO.File]::ReadAllBytes($image)
            $step.image_len = $after.Length
            $step.image_sha256 = Get-Sha256 $after
            $step.image_changed = $step.image_sha256 -ne $pristineHash

            Write-Host ("    {0,-24} {1}" -f $definition.op, $(if ($result.ok) { 'ok' } else { $result.error.message }))
            $step
        })

    Save-OracleRecord -Name 'disk-ops' -Data ([ordered]@{
            kind       = 'disk-ops'
            disk       = [ordered]@{
                sectors   = $sectors
                gpt_blob  = $gptBlob
                gpt_from  = $source.Name
                sha256    = $pristineHash
                rule      = 'sector 0 is zeros; sectors 1 to 33 are the first 33 sectors of gpt_blob; every later sector s holds s as u32 LE and then 508 bytes of s % 251'
                fill_rule = 'the bytes that a step writes: byte i is (i * 13 + seed * 7 + (i >> 8)) & 0xFF'
            }
            partitions = $partitions
            steps      = $steps
        })
}

# ---------------------------------------------------------------------------
# The files of MainOS
# ---------------------------------------------------------------------------

$definitionsPath = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..\..\..\WPinternals\Assets\PatchDefinitions.xml'))
$definitionsXml = [IO.File]::ReadAllText($definitionsPath)
$shippedNames = 'SecureBootHack-MainOS', 'RootAccess-MainOS'
$syntheticName = 'Oracle-Synthetic'

# The paths that a definition names, in any of its versions.
function Get-DefinitionPaths([string]$Xml, [string]$Name) {
    $document = [xml]$Xml
    $definition = $document.PatchDefinitions.PatchDefinition | Where-Object Name -EQ $Name
    $paths = [Collections.Generic.List[string]]::new()
    foreach ($file in $definition.SelectNodes('TargetVersions/TargetVersion/TargetFiles/TargetFile')) {
        $known = $paths | Where-Object { $_ -ieq $file.Path }
        if (-not $known) { $paths.Add($file.Path) }
    }
    , $paths.ToArray()
}

function Get-Hashes($FileSystem, [string[]]$Paths) {
    $hashes = [ordered]@{}
    foreach ($path in $Paths) {
        if ($FileSystem.FileExists($path)) { $hashes[$path] = [NtfsOracle]::Sha256($FileSystem, $path) }
    }
    $hashes
}

# Runs the patch engine of the original on the volume in a file.
function Invoke-OriginalPatch([string]$ImagePath, [string]$Xml, [string]$Name) {
    $fileSystem = Open-Ntfs $ImagePath -Write
    try {
        $engine = New-Model 'WPinternals.PatchEngine' @([string]$Xml) -Signature @([string])
        Set-Member2 $engine 'TargetImage' $fileSystem
        Invoke-Recorded { [bool](Invoke-Model $engine 'Patch' @([string]$Name) -Signature @([string])) }
    } finally {
        Close-Ntfs $fileSystem
    }
}

# Applies a definition and tells which of its files have changed.
function Export-PatchStep([string]$ImagePath, [string]$Xml, [string]$Name) {
    $paths = Get-DefinitionPaths $Xml $Name
    $fileSystem = Open-Ntfs $ImagePath
    $before = Get-Hashes $fileSystem $paths
    Close-Ntfs $fileSystem

    $first = Invoke-OriginalPatch $ImagePath $Xml $Name
    $fileSystem = Open-Ntfs $ImagePath
    $after = Get-Hashes $fileSystem $paths
    Close-Ntfs $fileSystem

    # A second run finds the files patched and leaves them alone.
    $second = Invoke-OriginalPatch $ImagePath $Xml $Name
    $fileSystem = Open-Ntfs $ImagePath
    $again = Get-Hashes $fileSystem $paths
    Close-Ntfs $fileSystem

    $files = @(foreach ($path in $before.Keys) {
            [ordered]@{ path = $path; before = $before[$path]; after = $after[$path]; after_second_run = $again[$path] }
        })
    $changed = @($files | Where-Object { $_.before -ne $_.after }).Count
    Write-Host ("    {0,-24} {1}, {2} of {3} files changed" -f $Name, $(if ($first.ok) { "returns $($first.value)" } else { $first.error.message }), $changed, $files.Count)
    [ordered]@{
        name           = $Name
        ok             = $first.ok
        patched        = $first.value
        error          = $first.error
        second_ok      = $second.ok
        second_patched = $second.value
        second_error   = $second.error
        files          = $files
    }
}

function Format-Hex([byte[]]$Bytes) { [Convert]::ToHexString($Bytes) }

# A definition for files of this volume. Every patch turns the bits of its
# bytes around.
function New-SyntheticDefinition($FileSystem, $Chosen) {
    $sha1 = [Security.Cryptography.SHA1]::Create()
    $xml = [Text.StringBuilder]::new()
    [void]$xml.AppendLine('<?xml version="1.0" encoding="utf-8"?>')
    [void]$xml.AppendLine('<PatchDefinitions>')
    [void]$xml.AppendLine("  <PatchDefinition Name=`"$syntheticName`">")
    [void]$xml.AppendLine('    <TargetVersions>')
    [void]$xml.AppendLine('      <TargetVersion Description="oracle">')
    [void]$xml.AppendLine('        <TargetFiles>')
    foreach ($file in $Chosen) {
        $content = [NtfsOracle]::ReadAll($FileSystem, $file.path)
        $patched = [byte[]]$content.Clone()
        $patches = @(foreach ($range in $file.ranges) {
                $offset = [int]$range[0]
                $length = [int]$range[1]
                $original = [byte[]]::new($length)
                [Array]::Copy($content, $offset, $original, 0, $length)
                $new = [byte[]]::new($length)
                for ($index = 0; $index -lt $length; $index++) {
                    $new[$index] = $original[$index] -bxor 0xFF
                    $patched[$offset + $index] = $new[$index]
                }
                '              <Patch Address="0x{0:X8}" OriginalBytes="{1}" PatchedBytes="{2}" />' -f $offset, (Format-Hex $original), (Format-Hex $new)
            })
        $hashOriginal = Format-Hex $sha1.ComputeHash($content)
        $hashPatched = Format-Hex $sha1.ComputeHash($patched)
        [void]$xml.AppendLine("          <TargetFile Path=`"$([Security.SecurityElement]::Escape($file.path))`" HashOriginal=`"$hashOriginal`" HashPatched=`"$hashPatched`">")
        [void]$xml.AppendLine('            <Patches>')
        foreach ($patch in $patches) { [void]$xml.AppendLine($patch) }
        [void]$xml.AppendLine('            </Patches>')
        [void]$xml.AppendLine('            <Obsolete />')
        [void]$xml.AppendLine('          </TargetFile>')
    }
    [void]$xml.AppendLine('        </TargetFiles>')
    [void]$xml.AppendLine('      </TargetVersion>')
    [void]$xml.AppendLine('    </TargetVersions>')
    [void]$xml.AppendLine('  </PatchDefinition>')
    [void]$xml.AppendLine('</PatchDefinitions>')
    $xml.ToString()
}

function Export-MainOs($FfuFile) {
    $ffu = New-Model 'WPinternals.FFU' @([string]$FfuFile.FullName) -Signature @([string])
    if (-not [bool](Invoke-Model $ffu 'IsPartitionPresentInFFU' @('MainOS'))) {
        Write-Host "  $($FfuFile.Name): no MainOS"
        return
    }
    Write-Host "  $($FfuFile.Name)"
    $pristine = Join-Path $work 'MainOS.img'
    $patched = Join-Path $work 'MainOS-patched.img'
    Remove-Item -LiteralPath $pristine, $patched -Force -ErrorAction Ignore
    [void](Invoke-Model $ffu 'WritePartition' @('MainOS', [string]$pristine, $false) -Signature @([string], [string], [bool]))
    $length = (Get-Item -LiteralPath $pristine).Length
    $hash = Get-FileSha256 $pristine

    $fileSystem = Open-Ntfs $pristine
    try {
        $clusterSize = [int64]$fileSystem.ClusterSize
        $listing = [NtfsOracle]::List($fileSystem)
        $entries = @($listing.TrimEnd("`n").Split("`n") | ForEach-Object {
                $fields = $_.Split("`t")
                [pscustomobject]@{ kind = $fields[0]; len = [int64]$fields[1]; attributes = [int]$fields[2]; path = $fields[3] }
            })
        $files = @($entries | Where-Object { $_.kind -eq 'F' -and ($_.attributes -band 0x400) -eq 0 })
        $shippedPaths = @(foreach ($name in $shippedNames) {
                foreach ($path in (Get-DefinitionPaths $definitionsXml $name)) { $path }
            })

        # How every file is stored.
        $stored = @(foreach ($file in $files) {
                $clusters = [NtfsOracle]::Clusters($fileSystem, $file.path)
                [pscustomobject]@{
                    path     = $file.path
                    len      = $file.len
                    plain    = ($file.attributes -band 0x4A00) -eq 0
                    clusters = $clusters
                    runs     = [int]($clusters.Length / 2)
                    resident = [NtfsOracle]::IsResident($fileSystem, $file.path)
                }
            })
        $fragmented = @($stored | Where-Object { $_.runs -ge 2 })
        $resident = @($stored | Where-Object { $_.resident -eq 1 -and $_.len -gt 0 })
        $elsewhere = @($stored | Where-Object { $_.resident -eq -1 -and $_.len -gt 0 })

        # The sample: files from all over the volume, and of every kind.
        $step = [Math]::Max(1, [int][Math]::Floor($stored.Count / 120))
        $sample = [ordered]@{}
        $add = { param($items) foreach ($item in $items) { if ($item) { $sample[$item.path] = $item } } }
        & $add @(for ($index = 0; $index -lt $stored.Count; $index += $step) { $stored[$index] })
        & $add @($fragmented | Select-Object -First 12)
        & $add @($fragmented | Sort-Object runs -Descending | Select-Object -First 6)
        & $add @($resident | Select-Object -First 12)
        & $add @($resident | Sort-Object len -Descending | Select-Object -First 6)
        & $add @($elsewhere | Select-Object -First 6)
        & $add @($stored | Sort-Object len -Descending | Select-Object -First 3)
        & $add @($stored | Where-Object { $_.path -match '[^\x20-\x7E]' } | Select-Object -First 6)
        & $add @($stored | Where-Object { $shippedPaths -icontains $_.path })
        $samples = @(foreach ($item in $sample.Values) {
                [ordered]@{
                    path       = $item.path
                    len        = $item.len
                    sha256     = [NtfsOracle]::Sha256($fileSystem, $item.path)
                    record     = [int64]($fileSystem.GetFileId($item.path) -band 0xFFFFFFFFFFFF)
                    links      = $fileSystem.GetHardLinkCount($item.path)
                    resident   = $item.resident
                    clusters   = @($item.clusters)
                    attributes = [int]$fileSystem.GetAttributes($item.path)
                }
            })

        # The files of the definition that is made here: one in many
        # fragments, one in two, one in a single run, and small ones whose
        # content is in the file record. None of them is a file of the
        # definitions of the original, and none is stored compressed, sparse
        # or encrypted: the original patches such a file through DiscUtils or
        # Windows, and the port refuses it.
        $free = { param($items) @($items | Where-Object { $_.plain -and $shippedPaths -inotcontains $_.path -and $_.path -notmatch '[^\x20-\x7E]' -and $_.len -lt 64MB }) }
        $chosen = [Collections.Generic.List[object]]::new()
        $pick = {
            param($item, $ranges)
            if ($item -and -not ($chosen | Where-Object { $_.path -eq $item.path })) {
                $chosen.Add([pscustomobject]@{ path = $item.path; ranges = $ranges })
            }
        }
        # Patches over the places where one fragment ends and the next starts.
        $boundaries = {
            param($item)
            $ranges = [Collections.Generic.List[object]]::new()
            $ranges.Add(@(0, 2))
            $offset = [int64]0
            for ($run = 0; $run -lt $item.runs - 1 -and $ranges.Count -lt 5; $run++) {
                $offset += $item.clusters[2 * $run + 1] * $clusterSize
                if ($offset + 2 -lt $item.len - 3) { $ranges.Add(@(($offset - 2), 4)) }
            }
            $ranges.Add(@(($item.len - 3), 3))
            , $ranges.ToArray()
        }
        $candidates = & $free $fragmented
        $most = $candidates | Sort-Object runs -Descending | Select-Object -First 1
        if ($most) { & $pick $most (& $boundaries $most) }
        $two = $candidates | Where-Object { $_.runs -eq 2 -and $_.len -gt 2 * $clusterSize } | Select-Object -First 1
        if ($two) { & $pick $two (& $boundaries $two) }
        $single = & $free @($stored | Where-Object { $_.runs -eq 1 -and $_.len -gt 4 * $clusterSize }) | Sort-Object len -Descending | Select-Object -First 1
        if ($single) { & $pick $single @(@(0, 4), @(([int64]($clusterSize - 1)), 2), @(($single.len - 1), 1)) }
        $small = & $free $resident | Sort-Object len -Descending
        # The largest ones reach over the end of the first block of their
        # record, where NTFS keeps two bytes elsewhere.
        foreach ($item in ($small | Select-Object -First 3)) {
            if ($item.len -ge 0x40) { & $pick $item @(@(0, 1), @(0x10, ($item.len - 0x18)), @(($item.len - 1), 1)) }
        }
        $tiny = $small | Where-Object { $_.len -le 16 } | Select-Object -First 1
        if ($tiny) { & $pick $tiny @(, @(0, $tiny.len)) }
        $syntheticXml = New-SyntheticDefinition $fileSystem $chosen
    } finally {
        Close-Ntfs $fileSystem
    }

    # The original patches a copy: first with its own definitions, then with
    # the one from here.
    Copy-Item -LiteralPath $pristine -Destination $patched -Force
    $shipped = @(foreach ($name in $shippedNames) { Export-PatchStep $patched $definitionsXml $name })
    $synthetic = Export-PatchStep $patched $syntheticXml $syntheticName

    $errors = @($entries | Where-Object kind -EQ 'E').Count
    Save-OracleRecord -Name ("ntfs-" + ($FfuFile.BaseName -replace '[^A-Za-z0-9.-]', '_')) -Data ([ordered]@{
            kind               = 'ntfs'
            path               = $FfuFile.FullName
            partition          = 'MainOS'
            len                = [uint64]$length
            sha256             = $hash
            cluster_size       = $clusterSize
            file_count         = @($entries | Where-Object kind -EQ 'F').Count
            folder_count       = @($entries | Where-Object kind -EQ 'D').Count
            unreadable_count   = $errors
            fragmented_count   = $fragmented.Count
            resident_count     = $resident.Count
            listing            = Save-Blob ([Text.Encoding]::UTF8.GetBytes($listing))
            samples            = $samples
            definitions        = Save-Blob ([Text.Encoding]::UTF8.GetBytes($definitionsXml))
            definitions_sha256 = Get-Sha256 ([Text.Encoding]::UTF8.GetBytes($definitionsXml))
            shipped            = $shipped
            synthetic_xml      = $syntheticXml
            synthetic          = $synthetic
        })
    Remove-Item -LiteralPath $pristine, $patched -Force
}

try {
    Write-Host '  disk operations'
    Export-DiskOperations

    $repository = 'C:\ProgramData\WPinternals\Repository'
    $ffuFiles = @(Get-ChildItem -LiteralPath $repository -Recurse -File -Filter '*.ffu' |
            Where-Object Extension -EQ '.ffu' | Sort-Object FullName)
    if ($ffuFiles.Count -eq 0) { Write-Warning "No FFU images under $repository" }
    foreach ($ffuFile in $ffuFiles) { Export-MainOs $ffuFile }
} finally {
    [GC]::Collect()
    [GC]::WaitForPendingFinalizers()
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Ignore
}
