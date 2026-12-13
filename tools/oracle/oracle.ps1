<#
.SYNOPSIS
    Runs the original C# code of WPinternals on firmware files and writes what
    it returns as JSON, as a reference for the tests of the Rust port.

.DESCRIPTION
    Loads a built WPinternals.dll, calls its internal model classes through
    reflection and records the results. The Rust crates have tests that read
    these files when the environment variable WPI_ORACLE_DIR points at the
    output folder, and compare their own results against them.

    Nothing is written outside the output folder. The original code logs to
    %ALLUSERSPROFILE%\WPInternals\WPInternals.log; this script points that at
    a folder inside the output folder for the duration of the run.

.PARAMETER Assembly
    Path of a built WPinternals.dll. The other assemblies of the build have to
    be in the same folder.

.PARAMETER Repository
    Folder that is searched for *.ffu and *.ffupart images, and for emergency
    files: flash programmers (*.hex, *.ede), their payloads (*.edp) and raw
    disk images that start with a GPT (*.mbn, *.img).

.PARAMETER Extra
    More folders that are searched for emergency files. They are only read.

.PARAMETER PatchDefinitions
    The patch definitions that the patch engine is run with.

.PARAMETER Out
    Output folder.

.EXAMPLE
    pwsh rust/tools/oracle/oracle.ps1
    $env:WPI_ORACLE_DIR = 'rust/target/oracle'; cargo test --manifest-path rust/Cargo.toml
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Repository = (Join-Path $env:ALLUSERSPROFILE 'WPinternals\Repository'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\target\oracle'),
    [string[]]$Extra = @(),
    [string]$PatchDefinitions = (Join-Path $PSScriptRoot '..\..\..\WPinternals\Assets\PatchDefinitions.xml')
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3

$Out = [IO.Path]::GetFullPath($Out)
[void](New-Item -ItemType Directory -Force -Path $Out)

# Keep the log file of the original code out of the real application folder.
$sandbox = Join-Path $Out 'sandbox'
[void](New-Item -ItemType Directory -Force -Path $sandbox)
$env:ALLUSERSPROFILE = $sandbox

$asm = [Reflection.Assembly]::LoadFrom([IO.Path]::GetFullPath($Assembly))
$all = [Reflection.BindingFlags]'Instance,Static,Public,NonPublic'

# Partitions up to this size are read into memory and hashed as a whole.
$MaxWholePartition = 256MB

function Get-ModelType([string]$Name) {
    $type = $asm.GetType($Name)
    if (-not $type) { throw "Type $Name is not in $Assembly" }
    $type
}

function New-Model([string]$TypeName, [type[]]$Signature, [object[]]$Arguments) {
    (Get-ModelType $TypeName).GetConstructor($all, $null, $Signature, $null).Invoke($Arguments)
}

function Get-Member2($Object, [string]$Name) {
    $type = $Object.GetType()
    while ($type) {
        $field = $type.GetField($Name, $all)
        if ($field) { return , $field.GetValue($Object) }
        $property = $type.GetProperty($Name, $all)
        if ($property) { return , $property.GetValue($Object) }
        $type = $type.BaseType
    }
    throw "No member $Name on $($Object.GetType().FullName)"
}

function Invoke-Model($Object, [string]$Name, [type[]]$Signature, [object[]]$Arguments) {
    $method = $Object.GetType().GetMethod($Name, $all, $null, $Signature, $null)
    if (-not $method) { throw "No method $Name on $($Object.GetType().FullName)" }
    , $method.Invoke($Object, $Arguments)
}

function Invoke-Static([string]$TypeName, [string]$Name, [type[]]$Signature, [object[]]$Arguments) {
    $method = (Get-ModelType $TypeName).GetMethod($Name, $all, $null, $Signature, $null)
    if (-not $method) { throw "No method $Name on $TypeName" }
    , $method.Invoke($null, $Arguments)
}

function Get-Sha256([byte[]]$Bytes) {
    [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Bytes)).ToLowerInvariant()
}

function Get-RootException($ErrorRecord) {
    $e = $ErrorRecord.Exception
    while ($e.InnerException -and (
            $e -is [Management.Automation.MethodInvocationException] -or
            $e -is [Reflection.TargetInvocationException])) {
        $e = $e.InnerException
    }
    $e
}

# Runs a script block and returns its result, or the type of the exception.
function Invoke-Recorded([scriptblock]$Body) {
    try {
        $value = & $Body
        [ordered]@{ ok = $true; value = $value }
    }
    catch {
        $e = Get-RootException $_
        [ordered]@{ ok = $false; error = $e.GetType().Name; message = $e.Message }
    }
}

function Get-PartitionInfo($Partition) {
    [ordered]@{
        name         = $Partition.Name
        type_guid    = $Partition.PartitionTypeGuid.ToString()
        guid         = $Partition.PartitionGuid.ToString()
        first_sector = [uint64](Get-Member2 $Partition 'FirstSector')
        last_sector  = [uint64](Get-Member2 $Partition 'LastSector')
        attributes   = [uint64](Get-Member2 $Partition 'Attributes')
    }
}

function Get-PartitionList($Gpt) {
    , @(foreach ($p in (Get-Member2 $Gpt 'Partitions')) { Get-PartitionInfo $p })
}

function New-Gpt([byte[]]$Buffer) {
    New-Model 'WPinternals.GPT' @([byte[]]) @(, ([byte[]]$Buffer.Clone()))
}

function New-Zip($Entries) {
    $stream = [IO.MemoryStream]::new()
    $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create, $true)
    foreach ($entry in $Entries) {
        $item = $zip.CreateEntry($entry.name, [IO.Compression.CompressionLevel]::Fastest)
        $target = $item.Open()
        if ($entry.Contains('content')) {
            $target.Write($entry.content, 0, $entry.content.Length)
        }
        else {
            $zeros = [byte[]]::new(0x10000)
            $left = [long]$entry.size
            while ($left -gt 0) {
                $now = [int][Math]::Min($left, $zeros.Length)
                $target.Write($zeros, 0, $now)
                $left -= $now
            }
        }
        $target.Dispose()
    }
    $zip.Dispose()
    $stream.Position = 0
    [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
}

# A compressed partition image as the original code writes it.
function New-CompressedPartition([long]$Size) {
    $stream = [IO.MemoryStream]::new()
    $compressed = New-Model 'WPinternals.HelperClasses.CompressedStream' @([IO.Stream], [uint64]) @($stream, [uint64]$Size)
    $zeros = [byte[]]::new(0x10000)
    $left = $Size
    while ($left -gt 0) {
        $now = [int][Math]::Min($left, $zeros.Length)
        $compressed.Write($zeros, 0, $now)
        $left -= $now
    }
    $compressed.Close()
    , $stream.ToArray()
}

function Get-MergeResult([byte[]]$GptBuffer, $Scenario) {
    $gpt = New-Gpt $GptBuffer
    $archive = $null
    if ($Scenario.Contains('archive')) { $archive = New-Zip $Scenario.archive }
    $result = Invoke-Recorded {
        [void](Invoke-Model $gpt 'MergePartitions' @([string], [bool], [IO.Compression.ZipArchive]) @($Scenario.xml, [bool]$Scenario.round, $archive))
        $true
    }
    if ($archive) { $archive.Dispose() }

    $entries = @()
    if ($Scenario.Contains('archive')) {
        $entries = @(foreach ($entry in $Scenario.archive) {
                [ordered]@{ name = $entry.name; size = [uint64]$entry.size }
            })
    }
    [ordered]@{
        name       = $Scenario.name
        xml        = $Scenario.xml
        round      = [bool]$Scenario.round
        archive    = if ($Scenario.Contains('archive')) { , $entries } else { $null }
        ok         = $result.ok
        error      = if ($result.ok) { $null } else { $result.error }
        message    = if ($result.ok) { $null } else { $result.message }
        partitions = Get-PartitionList $gpt
    }
}

function Get-MergeScenarios($Partitions) {
    $byName = @{}
    foreach ($p in $Partitions) { $byName[$p.name] = $p }
    $last = [uint64]0
    foreach ($p in $Partitions) { if ($p.last_sector -gt $last) { $last = $p.last_sector } }
    $tail = @($Partitions | Sort-Object { $_.first_sector } | Select-Object -Last 2)
    $xml = { param($body) "<?xml version=`"1.0`" encoding=`"utf-8`"?><Partitions>$body</Partitions>" }
    $hex = { param($value) '0x{0:X16}' -f [uint64]$value }

    $scenarios = [Collections.Generic.List[object]]::new()
    $scenarios.Add([ordered]@{ name = 'no-change'; round = $false
            xml = & $xml "<Partition><Name>$($tail[0].name)</Name></Partition>" })
    $scenarios.Add([ordered]@{ name = 'new-partition-at-end'; round = $false
            xml = & $xml "<Partition><Name>WPITEST</Name><FirstSector>$(& $hex ($last + 0x100))</FirstSector><LastSector>$(& $hex ($last + 0x2FF))</LastSector><Attributes>0x0000000000000001</Attributes></Partition>" })
    $scenarios.Add([ordered]@{ name = 'new-partition-without-length'; round = $false
            xml = & $xml '<Partition><Name>WPITEST</Name></Partition>' })
    $scenarios.Add([ordered]@{ name = 'overlap-removes-last-two'; round = $false
            xml = & $xml "<Partition><Name>WPITEST</Name><FirstSector>$(& $hex ($tail[0].last_sector - 0x10))</FirstSector><LastSector>$(& $hex ($tail[1].first_sector + 0x10))</LastSector></Partition>" })
    $scenarios.Add([ordered]@{ name = 'move-without-image'; round = $false
            xml = & $xml "<Partition><Name>$($tail[0].name)</Name><FirstSector>$(& $hex ($tail[0].first_sector + 0x100))</FirstSector></Partition>" })
    $scenarios.Add([ordered]@{ name = 'resize-without-image'; round = $false
            xml = & $xml "<Partition><Name>$($tail[0].name)</Name><LastSector>$(& $hex ($tail[0].last_sector - 0x100))</LastSector></Partition>" })
    $scenarios.Add([ordered]@{ name = 'attributes-only'; round = $false
            xml = & $xml "<Partition><Name>$($tail[1].name)</Name><Attributes>0x0000000000000004</Attributes></Partition>" })
    if ($byName.ContainsKey('DPP')) {
        $scenarios.Add([ordered]@{ name = 'dpp-in-list'; round = $false
                xml = & $xml '<Partition><Name>DPP</Name></Partition>' })
        $scenarios.Add([ordered]@{ name = 'before-dpp'; round = $false
                xml = & $xml "<Partition><Name>WPITEST</Name><FirstSector>0x0000000000000100</FirstSector><LastSector>0x00000000000001FF</LastSector></Partition>" })
    }

    # With images in an archive. The last two partitions get new, smaller images.
    $a = $tail[0].name; $b = $tail[1].name
    foreach ($round in $false, $true) {
        $scenarios.Add([ordered]@{ name = "archive-tail-round-$round"; round = $round; xml = $null
                archive = @(@{ name = "$a.bin"; size = 0x1234 * 0x200 }, @{ name = "$($b.ToUpperInvariant())"; size = 0x777 * 0x200 }) })
    }
    $scenarios.Add([ordered]@{ name = 'archive-only-last'; round = $true; xml = $null
            archive = @(@{ name = "$b.img"; size = 0x1001 * 0x200 }) })
    $scenarios.Add([ordered]@{ name = 'archive-with-pinned-partition'; round = $true
            xml = & $xml "<Partition><Name>$a</Name><FirstSector>$(& $hex $tail[0].first_sector)</FirstSector></Partition>"
            archive = @(@{ name = "$a.bin"; size = 0x800 * 0x200 }, @{ name = "$b.bin"; size = 0x900 * 0x200 }) })
    $scenarios.Add([ordered]@{ name = 'archive-size-mismatch'; round = $true
            xml = & $xml "<Partition><Name>$b</Name><FirstSector>$(& $hex $tail[1].first_sector)</FirstSector><LastSector>$(& $hex ($tail[1].first_sector + 0xFF))</LastSector></Partition>"
            archive = @(@{ name = "$b.bin"; size = 0x200 * 0x200 }) })
    $scenarios.Add([ordered]@{ name = 'archive-new-partition'; round = $true
            xml = & $xml "<Partition><Name>WPITEST</Name><FirstSector>$(& $hex ($last + 0x100))</FirstSector></Partition>"
            archive = @(@{ name = 'WPITEST.bin'; size = 0x300 * 0x200 }) })
    $scenarios.Add([ordered]@{ name = 'archive-image-too-large'; round = $true; xml = $null
            archive = @(@{ name = "$a.bin"; size = ([uint64]($tail[1].first_sector - $tail[0].first_sector) + 1) * 0x200 }) })
    $compressedSize = 0x345 * 0x200
    $scenarios.Add([ordered]@{ name = 'archive-compressed-image'; round = $true; xml = $null
            archive = @(@{ name = "$b.bin"; size = $compressedSize; content = (New-CompressedPartition $compressedSize) }) })
    , $scenarios
}

function Get-GptOperations([byte[]]$GptBuffer) {
    $result = [ordered]@{}

    $gpt = New-Gpt $GptBuffer
    $result.rebuild = Invoke-Recorded { Get-Sha256 (Invoke-Model $gpt 'Rebuild' @() @()) }

    $gpt = New-Gpt $GptBuffer
    $result.insert_hack = Invoke-Recorded { Get-Sha256 (Invoke-Model $gpt 'InsertHack' @() @()) }
    $result.insert_hack.partitions = Get-PartitionList $gpt
    $result.remove_hack = Invoke-Recorded { Get-Sha256 (Invoke-Model $gpt 'RemoveHack' @() @()) }
    $result.remove_hack.partitions = Get-PartitionList $gpt

    $gpt = New-Gpt $GptBuffer
    $result.restore_backup = Invoke-Recorded { [void](Invoke-Model $gpt 'RestoreBackupPartitions' @() @()); $true }
    $result.restore_backup.partitions = Get-PartitionList $gpt
    $result.restore_backup.has_changed = [bool](Get-Member2 $gpt 'HasChanged')

    $result
}

function Get-SampleRanges($Partitions, [uint64]$SectorsPerChunk) {
    $ranges = [Collections.Generic.List[object]]::new()
    $ranges.Add(@(0, 1))
    $ranges.Add(@(1, 0x21))
    $ranges.Add(@(($SectorsPerChunk - 3), 7))
    foreach ($p in $Partitions) {
        $size = $p.last_sector - $p.first_sector + 1
        $count = [uint64][Math]::Min($size, 0x180)
        $ranges.Add(@($p.first_sector, $count))
        if ($size -gt 0x400) {
            $ranges.Add(@(($p.last_sector - $count + 1), $count))
            $middle = $p.first_sector + [uint64][Math]::Floor($size / 2) - 5
            $ranges.Add(@($middle, 0x105))
            $third = $p.first_sector + [uint64][Math]::Floor($size / 3) + 1
            $ranges.Add(@($third, 0x40))
        }
    }
    , $ranges
}

function Export-Ffu([string]$Path) {
    Write-Host "FFU  $Path"
    $ffu = New-Model 'WPinternals.FFU' @([string]) @($Path)
    $gpt = Get-Member2 $ffu 'GPT'
    $gptBuffer = [byte[]](Get-Member2 $gpt 'GPTBuffer')
    $chunkSize = [int](Get-Member2 $ffu 'ChunkSize')
    $securityHeader = [byte[]](Get-Member2 $ffu 'SecurityHeader')
    $imageHeader = [byte[]](Get-Member2 $ffu 'ImageHeader')
    $storeHeader = [byte[]](Get-Member2 $ffu 'StoreHeader')
    $isPartial = [bool](Get-Member2 $ffu 'IsPartial')

    $xmlStream = [IO.MemoryStream]::new()
    [void](Invoke-Model $gpt 'WritePartitions' @([IO.Stream]) @($xmlStream))

    $partitions = Get-PartitionList $gpt
    foreach ($p in $partitions) {
        $name = $p.name
        $present = Invoke-Recorded { [bool](Invoke-Model $ffu 'IsPartitionPresentInFFU' @([string]) @($name)) }
        $p.present = if ($present.ok) { $present.value } else { $null }
        $p.present_error = if ($present.ok) { $null } else { $present.error }

        $size = ($p.last_sector - $p.first_sector + 1) * 0x200
        $p.sha256 = $null
        $p.read_error = $null
        if ($size -le $MaxWholePartition) {
            $content = Invoke-Recorded { Get-Sha256 (Invoke-Model $ffu 'GetPartition' @([string]) @($name)) }
            if ($content.ok) { $p.sha256 = $content.value } else { $p.read_error = $content.error }
        }
    }

    $samples = @(foreach ($range in (Get-SampleRanges $partitions ([uint64]($chunkSize / 0x200)))) {
            $start = [uint64]$range[0]; $count = [uint64]$range[1]
            $read = Invoke-Recorded { Get-Sha256 (Invoke-Model $ffu 'GetSectors' @([int], [int]) @([int]$start, [int]$count)) }
            [ordered]@{
                start_sector = $start
                sector_count = $count
                sha256       = if ($read.ok) { $read.value } else { $null }
                error        = if ($read.ok) { $null } else { $read.error }
            }
        })

    # The parts of the file that a partial download fetches, for a few sets of partitions.
    $predicateType = [Func`2].MakeGenericType((Get-ModelType 'WPinternals.Partition'), [bool])
    $extentSets = [ordered]@{
        none   = @()
        boot   = @('SBL1', 'SBL2', 'SBL3', 'UEFI', 'TZ', 'RPM', 'WINSECAPP', 'PLAT', 'EFIESP')
        efiesp = @('EFIESP')
        all    = @($partitions | ForEach-Object { $_.name })
    }
    $extents = [ordered]@{}
    foreach ($set in $extentSets.GetEnumerator()) {
        $names = $set.Value
        $predicate = [Management.Automation.LanguagePrimitives]::ConvertTo({ param($p) $names -contains $p.Name }.GetNewClosure(), $predicateType)
        $list = Invoke-Model $ffu 'GetFileExtents' @($predicateType) @($predicate)
        $extents[$set.Key] = [ordered]@{
            names   = @($names)
            extents = @(foreach ($extent in $list) { , @([uint64]$extent.Item1, [uint64]$extent.Item2) })
        }
    }

    # Hash table checks on the first chunks after the security header.
    $verify = @()
    $stream = Invoke-Model $ffu 'OpenStream' @() @()
    try {
        foreach ($case in @(@{ chunk = 0; count = 2 }, @{ chunk = 1; count = 1 })) {
            $offset = [long]$securityHeader.Length + [long]$case.chunk * $chunkSize
            $data = [byte[]]::new($case.count * $chunkSize)
            $stream.Position = $offset
            $stream.ReadExactly($data, 0, $data.Length)
            $good = [bool](Invoke-Model $ffu 'VerifyChunks' @([long], [byte[]]) @($offset, $data))
            $data[$data.Length - 9] = $data[$data.Length - 9] -bxor 0x40
            $bad = [bool](Invoke-Model $ffu 'VerifyChunks' @([long], [byte[]]) @($offset, $data))
            $verify += [ordered]@{ file_offset = [uint64]$offset; chunk_count = $case.count; intact = $good; damaged = $bad }
        }
    }
    finally { $stream.Dispose() }

    $firmware = Invoke-Recorded { Invoke-Model $ffu 'GetFirmwareVersion' @() @() }
    $os = Invoke-Recorded { Invoke-Model $ffu 'GetOSVersion' @() @() }

    $merges = @(foreach ($scenario in (Get-MergeScenarios $partitions)) { Get-MergeResult $gptBuffer $scenario })

    [ordered]@{
        kind                = 'ffu'
        path                = $Path
        is_partial          = $isPartial
        platform_id         = [string](Get-Member2 $ffu 'PlatformID')
        chunk_size          = [uint64]$chunkSize
        security_header_len = [uint64]$securityHeader.Length
        image_header_len    = [uint64]$imageHeader.Length
        store_header_len    = [uint64]$storeHeader.Length
        security_header_sha256 = Get-Sha256 $securityHeader
        image_header_sha256 = Get-Sha256 $imageHeader
        store_header_sha256 = Get-Sha256 $storeHeader
        header_size         = [uint64](Get-Member2 $ffu 'HeaderSize')
        payload_size        = [uint64](Get-Member2 $ffu 'PayloadSize')
        total_size          = [uint64](Get-Member2 $ffu 'TotalSize')
        total_chunk_count   = [uint64](Get-Member2 $ffu 'TotalChunkCount')
        firmware_version    = if ($firmware.ok) { $firmware.value } else { $null }
        firmware_error      = if ($firmware.ok) { $null } else { $firmware.error }
        os_version          = if ($os.ok) { $os.value } else { $null }
        os_error            = if ($os.ok) { $null } else { $os.error }
        gpt                 = [ordered]@{
            first_usable_sector = [uint64](Get-Member2 $gpt 'FirstUsableSector')
            last_usable_sector  = [uint64](Get-Member2 $gpt 'LastUsableSector')
            buffer_sha256       = Get-Sha256 $gptBuffer
            buffer_blob         = Save-Blob $gptBuffer
            xml                 = [Text.Encoding]::UTF8.GetString($xmlStream.ToArray())
            partitions          = $partitions
        }
        samples             = $samples
        extents             = $extents
        verify              = $verify
        gpt_operations      = Get-GptOperations $gptBuffer
        merges              = $merges
    }
}

# ---------------------------------------------------------------------------
# Boot images: Qualcomm headers, SBL1 and UEFI
# ---------------------------------------------------------------------------

$blobs = Join-Path $Out 'blobs'
[void](New-Item -ItemType Directory -Force -Path $blobs)

# Saves bytes under their hash, so the Rust tests can read the same input.
function Save-Blob([byte[]]$Bytes) {
    $hash = Get-Sha256 $Bytes
    $path = Join-Path $blobs "$hash.bin"
    if (-not (Test-Path $path)) { [IO.File]::WriteAllBytes($path, $Bytes) }
    "blobs/$hash.bin"
}

function Get-QualcommInfo($Partition) {
    $rootKeyHash = Get-Member2 $Partition 'RootKeyHash'
    [ordered]@{
        header_offset       = [uint64](Get-Member2 $Partition 'HeaderOffset')
        header_type         = [string](Get-Member2 $Partition 'HeaderType')
        image_offset        = [uint64](Get-Member2 $Partition 'ImageOffset')
        image_address       = [uint64](Get-Member2 $Partition 'ImageAddress')
        image_size          = [uint64](Get-Member2 $Partition 'ImageSize')
        code_size           = [uint64](Get-Member2 $Partition 'CodeSize')
        signature_address   = [uint64](Get-Member2 $Partition 'SignatureAddress')
        signature_size      = [uint64](Get-Member2 $Partition 'SignatureSize')
        signature_offset    = [uint64](Get-Member2 $Partition 'SignatureOffset')
        certificates_address = [uint64](Get-Member2 $Partition 'CertificatesAddress')
        certificates_size   = [uint64](Get-Member2 $Partition 'CertificatesSize')
        certificates_offset = [uint64](Get-Member2 $Partition 'CertificatesOffset')
        root_key_hash       = if ($null -eq $rootKeyHash) { $null } else { [Convert]::ToHexString([byte[]]$rootKeyHash) }
    }
}

# Result of a script block that returns a dictionary, with the error merged in.
function Invoke-RecordedInfo([scriptblock]$Body) {
    try {
        $info = & $Body
        $info.ok = $true
        $info
    }
    catch {
        $e = Get-RootException $_
        [ordered]@{ ok = $false; error = $e.GetType().Name; message = $e.Message }
    }
}

function Get-EfiList($Uefi) {
    , @(foreach ($efi in (Get-Member2 $Uefi 'EFIs')) {
            $guid = [Guid](Get-Member2 $efi 'Guid')
            $content = Invoke-Recorded { Get-Sha256 (Invoke-Model $Uefi 'GetFile' @([Guid]) @($guid)) }
            [ordered]@{
                guid           = $guid.ToString()
                name           = Get-Member2 $efi 'Name'
                type           = [int](Get-Member2 $efi 'Type')
                size           = [uint64](Get-Member2 $efi 'Size')
                file_offset    = [uint64](Get-Member2 $efi 'FileOffset')
                section_offset = [uint64](Get-Member2 $efi 'SectionOffset')
                binary_offset  = [uint64](Get-Member2 $efi 'BinaryOffset')
                sha256         = if ($content.ok) { $content.value } else { $null }
            }
        })
}

function Get-UefiState($Uefi) {
    $decompressed = [byte[]](Get-Member2 $Uefi 'DecompressedImage')
    [ordered]@{
        decompressed_len       = [uint64]$decompressed.Length
        decompressed_sha256    = Get-Sha256 $decompressed
        compressed_sub_image_size = [uint64](Get-Member2 $Uefi 'CompressedSubImageSize')
        efis                   = Get-EfiList $Uefi
    }
}

function New-Uefi([byte[]]$Bytes) {
    New-Model 'WPinternals.UEFI' @([byte[]]) @(, ([byte[]]$Bytes.Clone()))
}

# New content for a file inside the UEFI volume, made from the old content
# so that both sides can produce the same bytes.
function Get-ReplacementContent([byte[]]$Old, [int]$Delta) {
    $new = [byte[]]::new($Old.Length + $Delta)
    for ($i = 0; $i -lt $new.Length; $i++) {
        $source = if ($i -lt $Old.Length) { $Old[$i] } else { [byte]($i -band 0xFF) }
        $new[$i] = $source -bxor 0x5A
    }
    , $new
}

function Get-UefiInfo([byte[]]$Bytes) {
    Invoke-RecordedInfo {
        $uefi = New-Uefi $Bytes
        $info = [ordered]@{
            padding_byte                             = [int](Get-Member2 $uefi 'PaddingByteValue')
            decompressed_volume_section_header_offset = [uint64](Get-Member2 $uefi 'DecompressedVolumeSectionHeaderOffset')
            decompressed_volume_header_offset        = [uint64](Get-Member2 $uefi 'DecompressedVolumeHeaderOffset')
            volume_size                              = [uint64](Get-Member2 $uefi 'VolumeSize')
            volume_header_size                       = [uint64](Get-Member2 $uefi 'VolumeHeaderSize')
            file_header_offset                       = [uint64](Get-Member2 $uefi 'FileHeaderOffset')
            section_header_offset                    = [uint64](Get-Member2 $uefi 'SectionHeaderOffset')
            compressed_sub_image_offset              = [uint64](Get-Member2 $uefi 'CompressedSubImageOffset')
            volume_header_offset                     = [uint64](Get-Member2 $uefi 'VolumeHeaderOffset')
        }
        $state = Get-UefiState $uefi
        foreach ($key in $state.Keys) { $info[$key] = $state[$key] }
        $info.decompressed_blob = Save-Blob ([byte[]](Get-Member2 $uefi 'DecompressedImage'))

        # Lookup by name and by GUID text, in another case.
        $named = @($info.efis | Where-Object { $_.name })
        $info.lookups = @(foreach ($key in @(
                    $(if ($named.Count) { $named[0].name.ToUpperInvariant() }),
                    $(if ($named.Count) { $named[-1].name.ToLowerInvariant() }),
                    $info.efis[0].guid.ToUpperInvariant(),
                    'NoSuchFileInThisVolume') | Where-Object { $_ }) {
                $found = Invoke-Model $uefi 'GetFile' @([string]) @([string]$key)
                [ordered]@{ key = [string]$key; sha256 = if ($null -eq $found) { $null } else { Get-Sha256 $found } }
            })

        # Rebuilding without a change. The compressed size depends on the
        # LZMA encoder, so the bytes are only expected to match when the Rust
        # encoder makes the same choices; the result is saved so that the Rust
        # code can at least be checked to read it back.
        $rebuilt = Invoke-RecordedInfo {
            $fresh = New-Uefi $Bytes
            $binary = [byte[]](Invoke-Model $fresh 'Rebuild' @() @())
            $result = Get-UefiState $fresh
            $result.len = [uint64]$binary.Length
            $result.sha256 = Get-Sha256 $binary
            $result.blob = Save-Blob $binary
            $result
        }
        $info.rebuild = $rebuilt

        # The patch that disables the Secure Boot checks.
        $info.patch = Invoke-RecordedInfo {
            $fresh = New-Uefi $Bytes
            $binary = [byte[]](Invoke-Model $fresh 'Patch' @() @())
            $result = Get-UefiState $fresh
            $result.len = [uint64]$binary.Length
            $result.sha256 = Get-Sha256 $binary
            $result.blob = Save-Blob $binary
            $result
        }

        # Replacing files, with the same size, smaller and larger.
        $targets = [Collections.Generic.List[object]]::new()
        if ($named.Count) {
            $targets.Add($named[0])
            $targets.Add($named[[int][Math]::Floor($named.Count / 2)])
            $targets.Add($named[-1])
            $targets.Add(($named | Sort-Object { $_.size } | Select-Object -Last 1))
        }
        $info.replacements = @(foreach ($target in ($targets | Sort-Object { $_.file_offset } -Unique)) {
                foreach ($delta in 0, -5, -8, 3, 0x123) {
                    $name = [string]$target.name
                    $result = Invoke-RecordedInfo {
                        $fresh = New-Uefi $Bytes
                        $old = [byte[]](Invoke-Model $fresh 'GetFile' @([string]) @($name))
                        $new = Get-ReplacementContent $old $delta
                        [void](Invoke-Model $fresh 'ReplaceFile' @([string], [byte[]]) @($name, $new))
                        Get-UefiState $fresh
                    }
                    $result.name = $name
                    $result.delta = $delta
                    $result
                }
            })
        $info
    }
}

# The same partition content is only analysed once, however many images hold it.
$imageCache = @{}

function Get-ImageRecord([string]$Name, [byte[]]$Bytes) {
    $hash = Get-Sha256 $Bytes
    $cacheKey = "$($Name.ToUpperInvariant())/$hash"
    if ($imageCache.ContainsKey($cacheKey)) { return $imageCache[$cacheKey] }

    $image = [ordered]@{
        partition = $Name
        len       = [uint64]$Bytes.Length
        sha256    = $hash
        blob      = Save-Blob $Bytes
        qualcomm  = Invoke-RecordedInfo {
            Get-QualcommInfo (New-Model 'WPinternals.QualcommPartition' @([byte[]], [uint32]) @(([byte[]]$Bytes.Clone()), [uint32]0))
        }
    }
    if ($Name -eq 'SBL1') {
        $image.sbl1 = Invoke-RecordedInfo {
            Get-QualcommInfo (New-Model 'WPinternals.SBL1' @([byte[]]) @(, ([byte[]]$Bytes.Clone())))
        }
        # The extra sector of the Spec A unlock. The caller passes the first
        # 12 bytes of SBL2; any 12 bytes show the same code path.
        $header = [byte[]](1..12)
        $sector = Invoke-Recorded {
            $sbl1 = New-Model 'WPinternals.SBL1' @([byte[]]) @(, ([byte[]]$Bytes.Clone()))
            [Convert]::ToHexString([byte[]](Invoke-Model $sbl1 'GenerateExtraSector' @([byte[]]) @(, $header)))
        }
        $image.extra_sector = [ordered]@{
            header = [Convert]::ToHexString($header)
            ok     = $sector.ok
            sector = if ($sector.ok) { $sector.value } else { $null }
            error  = if ($sector.ok) { $null } else { $sector.error }
        }
    }
    if ($Name -eq 'SBL2' -or $Name -eq 'SBL3') {
        $type = "WPinternals.$($Name.ToUpperInvariant())"
        $patched = Invoke-Recorded {
            $model = New-Model $type @([byte[]]) @(, ([byte[]]$Bytes.Clone()))
            $result = [byte[]](Invoke-Model $model 'Patch' @() @())
            [ordered]@{ sha256 = Get-Sha256 $result; blob = Save-Blob $result }
        }
        $image.patch = [ordered]@{
            ok     = $patched.ok
            sha256 = if ($patched.ok) { $patched.value.sha256 } else { $null }
            blob   = if ($patched.ok) { $patched.value.blob } else { $null }
            error  = if ($patched.ok) { $null } else { $patched.error }
        }
    }
    if ($Name -eq 'UEFI') {
        $image.uefi = Get-UefiInfo $Bytes
    }
    $imageCache[$cacheKey] = $image
    $image
}

function Export-Images($Ffu, [string]$Path, $Partitions) {
    $images = @(foreach ($p in $Partitions) {
            $size = ($p.last_sector - $p.first_sector + 1) * 0x200
            if (-not $p.present -or $p.read_error -or $size -gt 16MB) { continue }
            Get-ImageRecord $p.name ([byte[]](Invoke-Model $Ffu 'GetPartition' @([string]) @([string]$p.name)))
        })
    [ordered]@{ kind = 'images'; path = $Path; images = $images }
}

# A raw disk image that starts with a GPT, such as the emergency images of
# Bootloader Spec A phones. Returns nothing for any other file.
function Export-DiskImage([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $gptSize = 34 * 0x200
    if ($bytes.Length -lt $gptSize -or [Text.Encoding]::ASCII.GetString($bytes, 0x200, 8) -ne 'EFI PART') { return $null }
    Write-Host "DISK $Path"

    $gptBuffer = [byte[]]::new($gptSize)
    [Array]::Copy($bytes, $gptBuffer, $gptSize)
    $gpt = New-Gpt $gptBuffer
    $partitions = Get-PartitionList $gpt
    $xmlStream = [IO.MemoryStream]::new()
    [void](Invoke-Model $gpt 'WritePartitions' @([IO.Stream]) @($xmlStream))

    $images = @(foreach ($p in $partitions) {
            $start = [long]$p.first_sector * 0x200
            $size = ([long]$p.last_sector - [long]$p.first_sector + 1) * 0x200
            if ($size -le 0 -or $size -gt 16MB -or ($start + $size) -gt $bytes.Length) { continue }
            $content = [byte[]]::new($size)
            [Array]::Copy($bytes, $start, $content, 0, $size)
            Get-ImageRecord $p.name $content
        })

    [ordered]@{
        kind   = 'disk'
        path   = $Path
        len    = [uint64]$bytes.Length
        sha256 = Get-Sha256 $bytes
        gpt    = [ordered]@{
            first_usable_sector = [uint64](Get-Member2 $gpt 'FirstUsableSector')
            last_usable_sector  = [uint64](Get-Member2 $gpt 'LastUsableSector')
            buffer_sha256       = Get-Sha256 $gptBuffer
            buffer_blob         = Save-Blob $gptBuffer
            xml                 = [Text.Encoding]::UTF8.GetString($xmlStream.ToArray())
            partitions          = $partitions
        }
        gpt_operations = Get-GptOperations $gptBuffer
        merges = @(foreach ($scenario in (Get-MergeScenarios $partitions)) { Get-MergeResult $gptBuffer $scenario })
        images = $images
    }
}

# Flash programmers and their payloads: files of at most 0x80000 bytes, the
# limit below which the original looks at a file when it searches for a loader.
function Export-LooseFiles([string[]]$Roots, $KnownHashes) {
    $files = @(Get-ChildItem -Path $Roots -Recurse -File | Where-Object {
            $_.Length -le 0x80000 -and $_.Extension -in '.ede', '.edp', '.hex', '.mbn', '.elf'
        } | Sort-Object FullName)
    Write-Host "FILES $($files.Count) programmers and payloads"
    $records = @(foreach ($file in $files) {
            $bytes = [IO.File]::ReadAllBytes($file.FullName)
            $path = $file.FullName
            $hex = Invoke-Static 'WPinternals.QualcommLoaders' 'ParseAsHexFile' @([string]) @($path)
            $loader = $null
            if ($null -ne $hex) {
                $loader = Invoke-RecordedInfo {
                    Get-QualcommInfo (New-Model 'WPinternals.QualcommPartition' @([byte[]], [uint32]) @(([byte[]]$hex), [uint32]0))
                }
            }
            [ordered]@{
                path       = $path
                len        = [uint64]$bytes.Length
                sha256     = Get-Sha256 $bytes
                hex_len    = if ($null -eq $hex) { $null } else { [uint64]$hex.Length }
                hex_sha256 = if ($null -eq $hex) { $null } else { Get-Sha256 ([byte[]]$hex) }
                # The file as it is, and what the hex text decodes to.
                qualcomm   = Invoke-RecordedInfo {
                    Get-QualcommInfo (New-Model 'WPinternals.QualcommPartition' @([string]) @($path))
                }
                hex_qualcomm = $loader
            }
        })

    # Which files the original picks as flash loaders for a root key hash:
    # none given, a blank one, the ones known for the folder, and a foreign one.
    $foreign = 'AB' * 32
    $lookups = @(foreach ($group in ($files | Group-Object DirectoryName | Sort-Object Name)) {
            $folder = [string]$group.Name
            $own = @($records | Where-Object { (Split-Path $_.path -Parent) -eq $folder } | ForEach-Object {
                    if ($_.qualcomm.ok) { $_.qualcomm.root_key_hash }
                    if ($_.hex_qualcomm -and $_.hex_qualcomm.ok) { $_.hex_qualcomm.root_key_hash }
                })
            if ($KnownHashes.ContainsKey($folder)) { $own += $KnownHashes[$folder] }
            $hashes = @($own | Where-Object { $_ } | Sort-Object -Unique)
            foreach ($hash in (@($null, ('00' * 32), $foreign) + $hashes)) {
                [byte[]]$key = if ($null -eq $hash) { $null } else { [Convert]::FromHexString([string]$hash) }
                $found = Invoke-Static 'WPinternals.QualcommLoaders' 'GetPossibleLoadersForRootKeyHash' @([string], [byte[]]) @($folder, $key)
                [ordered]@{
                    folder        = $folder
                    root_key_hash = if ($null -eq $hash) { $null } else { [string]$hash }
                    loaders       = @(foreach ($loader in $found) { Get-Sha256 ([byte[]](Get-Member2 $loader 'Binary')) })
                }
            }
        })
    [ordered]@{ kind = 'files'; files = $records; loader_lookups = $lookups }
}

# ---------------------------------------------------------------------------
# The patch engine on a FAT partition image
# ---------------------------------------------------------------------------

$fatAssembly = [Reflection.Assembly]::LoadFrom((Join-Path (Split-Path ([IO.Path]::GetFullPath($Assembly)) -Parent) 'DiscUtils.Fat.WPI.dll'))
$fatType = $fatAssembly.GetType('DiscUtils.Fat.FatFileSystem')
if (-not $fatType) { throw 'DiscUtils.Fat.FatFileSystem is not in DiscUtils.Fat.WPI.dll' }
$definitionsXml = [IO.File]::ReadAllText([IO.Path]::GetFullPath($PatchDefinitions))
$definitionsHash = Get-Sha256 ([IO.File]::ReadAllBytes([IO.Path]::GetFullPath($PatchDefinitions)))

function New-FatFileSystem([byte[]]$Bytes) {
    # A stream that can be written, with a copy of the image.
    $stream = [IO.MemoryStream]::new()
    $stream.Write($Bytes, 0, $Bytes.Length)
    $stream.Position = 0
    [Activator]::CreateInstance($fatType, [object[]]@($stream))
}

# Every file of the file system with the hash of its content.
function Get-FatFiles($FileSystem) {
    $paths = [Collections.Generic.List[string]]::new()
    $pending = [Collections.Generic.Queue[string]]::new()
    $pending.Enqueue('')
    while ($pending.Count) {
        $folder = $pending.Dequeue()
        foreach ($sub in $FileSystem.GetDirectories($folder)) { $pending.Enqueue([string]$sub) }
        foreach ($file in $FileSystem.GetFiles($folder)) { $paths.Add([string]$file) }
    }
    $paths.Sort([StringComparer]::Ordinal)

    $result = [ordered]@{}
    foreach ($path in $paths) {
        $stream = $FileSystem.OpenFile($path, [IO.FileMode]::Open, [IO.FileAccess]::Read)
        try {
            $bytes = [byte[]]::new($stream.Length)
            $done = 0
            while ($done -lt $bytes.Length) {
                $read = $stream.Read($bytes, $done, $bytes.Length - $done)
                if ($read -le 0) { throw "Short read of $path" }
                $done += $read
            }
            $result[$path.TrimStart('\')] = Get-Sha256 $bytes
        }
        finally { $stream.Dispose() }
    }
    $result
}

$fatCache = @{}

function Export-FatPatches($Ffu, [string]$Path, $Partitions) {
    $partition = @($Partitions | Where-Object { $_.name -eq 'EFIESP' -and $_.present -and -not $_.read_error })
    if ($partition.Count -eq 0) { return $null }
    $bytes = [byte[]](Invoke-Model $Ffu 'GetPartition' @([string]) @('EFIESP'))
    $hash = Get-Sha256 $bytes
    if ($fatCache.ContainsKey($hash)) { return $null }
    $fatCache[$hash] = $true
    Write-Host "FAT  EFIESP of $Path"

    $fileSystem = New-FatFileSystem $bytes
    $original = Get-FatFiles $fileSystem
    $fileSystem.Dispose()

    $patches = @(foreach ($name in 'SecureBootHack-V2-EFIESP', 'SecureBootHack-V1.1-EFIESP', 'SecureBootHack-V1-EFIESP') {
            $fileSystem = New-FatFileSystem $bytes
            $engine = New-Model 'WPinternals.PatchEngine' @([string]) @($definitionsXml)
            $engine.GetType().GetProperty('TargetImage', $all).SetValue($engine, $fileSystem)
            $result = Invoke-Recorded { [bool](Invoke-Model $engine 'Patch' @([string]) @($name)) }

            $after = Get-FatFiles $fileSystem
            $fileSystem.Dispose()
            $changed = [ordered]@{}
            foreach ($file in $after.Keys) {
                if (-not $original.Contains($file) -or $original[$file] -ne $after[$file]) { $changed[$file] = $after[$file] }
            }
            [ordered]@{
                name    = $name
                ok      = $result.ok
                patched = if ($result.ok) { $result.value } else { $null }
                error   = if ($result.ok) { $null } else { $result.error }
                message = if ($result.ok) { $null } else { $result.message }
                file_count = $after.Count
                changed = $changed
            }
        })

    [ordered]@{
        kind               = 'fat'
        path               = $Path
        partition          = 'EFIESP'
        len                = [uint64]$bytes.Length
        sha256             = $hash
        blob               = Save-Blob $bytes
        definitions_sha256 = $definitionsHash
        files              = $original
        patches            = $patches
    }
}

function Save-Record($Record, [string]$Name) {
    $target = Join-Path $Out $Name
    $Record | ConvertTo-Json -Depth 14 | Set-Content -Path $target -Encoding utf8NoBOM
    Write-Host "  -> $target"
}

# Start from a clean set of records, so that a file that is gone does not
# leave a stale reference behind.
Get-ChildItem -Path $Out -File | Where-Object {
    $_.Name -like '*.ffu.json' -or $_.Name -like '*.ffupart.json' -or $_.Name -like '*.images.json' -or
    $_.Name -like '*.disk.json' -or $_.Name -like '*.fat.json' -or $_.Name -eq 'loose-files.json'
} | Remove-Item

$files = @(Get-ChildItem -Path $Repository -Recurse -File -Include '*.ffu', '*.ffupart' | Sort-Object FullName)
if ($files.Count -eq 0) { Write-Warning "No FFU images under $Repository" }

foreach ($file in $files) {
    $record = Export-Ffu $file.FullName
    Save-Record $record ($file.Name + '.json')

    $ffu = New-Model 'WPinternals.FFU' @([string]) @($file.FullName)
    Save-Record (Export-Images $ffu $file.FullName $record.gpt.partitions) ($file.Name + '.images.json')

    $fat = Export-FatPatches $ffu $file.FullName $record.gpt.partitions
    if ($null -ne $fat) { Save-Record $fat ($file.Name + '.fat.json') }
}

$roots = @($Repository) + @($Extra | Where-Object { $_ })

# Root key hashes of the SBL1 inside each disk image, for the loader lookups.
$knownHashes = @{}
foreach ($file in @(Get-ChildItem -Path $roots -Recurse -File -Include '*.mbn', '*.img' | Where-Object { $_.Length -le 64MB } | Sort-Object FullName)) {
    $record = Export-DiskImage $file.FullName
    if ($null -eq $record) { continue }
    Save-Record $record ("$($file.Directory.Name)-$($file.Name).disk.json")
    foreach ($image in $record.images) {
        foreach ($info in @($image.qualcomm, $(if ($image.Contains('sbl1')) { $image.sbl1 }))) {
            if ($info -and $info.ok -and $info.root_key_hash) {
                $knownHashes[$file.DirectoryName] = @($knownHashes[$file.DirectoryName]) + $info.root_key_hash
            }
        }
    }
}

Save-Record (Export-LooseFiles $roots $knownHashes) 'loose-files.json'

Write-Host "Done. Set WPI_ORACLE_DIR=$Out and run cargo test."
