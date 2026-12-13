<#
.SYNOPSIS
    Records how the original code talks to a phone in the Qualcomm emergency
    modes: the framing of QualcommSerial, Sahara, Firehose, the download
    protocol and the streaming download protocol of a flash loader.

.DESCRIPTION
    Every QualcommSerial is opened on a fake device path that is not of the COM
    port class, so the original uses its USB branch and with it the stand-in
    USB library. No COM port and no real device is opened.

    Most scenarios use data that is made up here. Some send real files: flash
    programmers through Sahara, an emergency payload through Firehose and flash
    loaders through the download protocol. A scenario whose file is not there
    is left out, with a warning.

.PARAMETER Repository
    Folder with one sub-folder per product type that holds flash programmers
    (*.ede). It is only read.

.PARAMETER EmergencyFiles
    A folder with one sub-folder of emergency files per product type, as the
    Lumia care tools keep them: flash loaders as Intel HEX (*.hex), programmers
    (*.ede) and payloads (*.edp). It is only read. Default: the environment
    variable WPI_EMERGENCY_FILES.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle'),
    [string]$Repository = (Join-Path $env:ALLUSERSPROFILE 'WPinternals\Repository'),
    [string]$EmergencyFiles = $env:WPI_EMERGENCY_FILES
)

. (Join-Path $PSScriptRoot '..\usb-common.ps1')
Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'qcom-edl'

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

# What a cmdlet or a function returns is wrapped in a PSObject, which reflection does not
# take for a string or a byte array. Variables that go into the original code as arguments
# are therefore declared with their type, which unwraps them.

# The full path of a real file, or nothing when its folder was not given or it is not there.
function Find-RealFile([string]$Folder, [string]$Relative) {
    if (-not $Folder) { return $null }
    $path = Join-Path $Folder $Relative
    if (Test-Path -LiteralPath $path) { return $path }
    $null
}

$Crc16 = New-Model 'WPinternals.CRC16' @([uint16]0x1189, [uint16]0xFFFF, [uint16]0xFFFF)

function Join-Hex { ($args | ForEach-Object { "$_" -replace '[\s-]', '' }) -join '' }
function ConvertTo-Hex32([uint32]$Value) { ConvertTo-Hex ([BitConverter]::GetBytes($Value)) }
function ConvertTo-TextHex([string]$Text) { ConvertTo-Hex ([Text.Encoding]::ASCII.GetBytes($Text)) }

# Bytes 0, 1, 2 ... run through a formula, so that every part of a block of test data differs.
function New-TestData([int]$Length, [int]$Seed = 1) {
    $data = [byte[]]::new($Length)
    for ($i = 0; $i -lt $Length; $i++) { $data[$i] = [byte]((($i * 31) + ($i -shr 8) * 7 + $Seed) -band 0xFF) }
    , $data
}

# A frame as the phone sends it: 7E, payload, CRC-16 low byte first, 7E, with 7D and 7E escaped.
#   -BadCrc   a checksum that does not fit
#   -Open     without the closing 7E
function New-Frame([string]$PayloadHex, [switch]$BadCrc, [switch]$Open) {
    $payload = ConvertFrom-Hex $PayloadHex
    $crc = [int]$script:Crc16.CalculateChecksum($payload)
    if ($BadCrc) { $crc = $crc -bxor 0x0101 }
    $body = [Collections.Generic.List[byte]]::new()
    $bytes = [Collections.Generic.List[byte]]::new()
    $bytes.AddRange([byte[]]$payload)
    $bytes.Add([byte]($crc -band 0xFF))
    $bytes.Add([byte](($crc -shr 8) -band 0xFF))
    foreach ($b in $bytes) {
        if ($b -eq 0x7D -or $b -eq 0x7E) { $body.Add(0x7D); $body.Add([byte]($b -bxor 0x20)) } else { $body.Add($b) }
    }
    $end = if ($Open) { '' } else { '7E' }
    '7E' + (ConvertTo-Hex $body.ToArray()) + $end
}

# Long data in a record: inline as hex, or the path of a blob.
function ConvertTo-DataArgument([byte[]]$Bytes) {
    if ($Bytes.Length -le 4096) { return ConvertTo-Hex $Bytes }
    [ordered]@{ blob = Save-Blob $Bytes; len = $Bytes.Length }
}

# Stores bytes in the blob folder and returns the full path of that file, for original
# code that wants a file name.
function Get-BlobFile([byte[]]$Bytes) {
    [string]$relative = Save-Blob $Bytes
    [IO.Path]::Combine($script:UsbOut, $relative.Replace('/', '\'))
}

function New-Serial([string]$DevicePath, [bool]$Encode = $true, [bool]$Decode = $true) {
    $serial = New-Model 'WPinternals.QualcommSerial' @($DevicePath)
    Set-Member2 $serial 'EncodeCommands' $Encode
    Set-Member2 $serial 'DecodeResponses' $Decode
    $serial
}

# Runs -Do with a QualcommSerial on a scripted phone and records the conversation.
# The names of the variables that -Do needs must not be those of the parameters of
# Save-UsbScenario: script blocks see the variables of their callers.
function Save-Serial {
    param(
        [Parameter(Mandatory)][string]$Scenario,
        [Parameter(Mandatory)][string]$Operation,
        [Collections.IDictionary]$With = @{},
        [object[]]$Reads = @(),
        [bool]$Encode = $true,
        [bool]$Decode = $true,
        [Parameter(Mandatory)][scriptblock]$Do
    )
    $recorded = [ordered]@{ encode = $Encode; decode = $Decode }
    foreach ($key in $With.Keys) { $recorded[$key] = $With[$key] }
    $devicePath = Register-FakePhone -Reads $Reads
    Save-UsbScenario -Name $Scenario -Call $Operation -Arguments $recorded -Path $devicePath -Body {
        $serial = New-Serial $devicePath $Encode $Decode
        try {
            & $Do $serial
        } finally {
            $serial.Close()
        }
    }
}

function Wait-Task($Task) { $Task.GetAwaiter().GetResult() }

# ---------------------------------------------------------------------------
# What a phone says
# ---------------------------------------------------------------------------

$Ack = New-Frame '02'

function New-SaharaPacket([uint32]$Command, [uint32[]]$Words = @()) {
    $hex = (ConvertTo-Hex32 $Command) + (ConvertTo-Hex32 (8 + 4 * $Words.Count))
    foreach ($word in $Words) { $hex += ConvertTo-Hex32 $word }
    $hex
}

# Hello of the boot ROM: version 2, lowest version 1, largest packet 0x400, mode, six reserved words.
function New-SaharaHello([uint32]$Mode = 0) { New-SaharaPacket 1 @(2, 1, 0x400, $Mode, 0, 0, 0, 0, 0, 0) }
function New-SaharaReadData([uint32]$Offset, [uint32]$Length, [uint32]$Image = 13) { New-SaharaPacket 3 @($Image, $Offset, $Length) }
function New-SaharaEndTransfer([uint32]$Status = 0, [uint32]$Image = 13) { New-SaharaPacket 4 @($Image, $Status) }

$SaharaHello = New-SaharaHello
$SaharaDone = New-SaharaPacket 6 @(0)
$SaharaCommandReady = New-SaharaPacket 0x0B
function New-SaharaExecuteResponse([uint32]$Length) { New-SaharaPacket 0x0E @(3, $Length) }

# The parts of an image that a boot ROM asks for, as offset and length: first the header,
# then what the header names. -Piece cuts every part into pieces of at most that size.
function Get-ImageParts([byte[]]$Image, [int]$Piece = 0) {
    $parts = [Collections.Generic.List[object]]::new()
    if ($Image[0] -eq 0x7F -and $Image[1] -eq 0x45 -and $Image[2] -eq 0x4C -and $Image[3] -eq 0x46 -and $Image[4] -eq 1) {
        # A 32-bit ELF image: the header, the program headers, the hash table, then the segments.
        $tableOffset = [BitConverter]::ToUInt32($Image, 0x1C)
        $entrySize = [BitConverter]::ToUInt16($Image, 0x2A)
        $count = [BitConverter]::ToUInt16($Image, 0x2C)
        $parts.Add(@(0, 0x34))
        $parts.Add(@($tableOffset, ($entrySize * $count)))
        $segments = for ($i = 1; $i -lt $count; $i++) {
            $entry = $tableOffset + $i * $entrySize
            [pscustomobject]@{
                Offset = [BitConverter]::ToUInt32($Image, $entry + 4)
                Size   = [BitConverter]::ToUInt32($Image, $entry + 0x10)
                Hash   = (([BitConverter]::ToUInt32($Image, $entry + 0x18) -shr 24) -band 7) -eq 2
            }
        }
        foreach ($segment in @($segments | Where-Object Hash) + @($segments | Where-Object { -not $_.Hash })) {
            if ($segment.Size -gt 0) { $parts.Add(@($segment.Offset, $segment.Size)) }
        }
    } else {
        # An image with a header of 0x50 bytes: the header, then the rest.
        $parts.Add(@(0, 0x50))
        $parts.Add(@(0x50, ($Image.Length - 0x50)))
    }
    if ($Piece -le 0) { return $parts.ToArray() }
    $pieces = [Collections.Generic.List[object]]::new()
    foreach ($part in $parts) {
        for ($done = 0; $done -lt $part[1]; $done += $Piece) {
            $pieces.Add(@(($part[0] + $done), [Math]::Min($Piece, $part[1] - $done)))
        }
    }
    $pieces.ToArray()
}

function Get-ImageId([byte[]]$Image) {
    if ($Image[0] -eq 0x7F) { return 13 }
    [BitConverter]::ToUInt32($Image, 8)
}

# The packets of a boot ROM that takes an image: hello, the requests, the end of the transfer.
function Get-SaharaImageReads([byte[]]$Image, [int]$Piece = 0) {
    $id = Get-ImageId $Image
    $reads = @($script:SaharaHello)
    foreach ($part in (Get-ImageParts $Image $Piece)) { $reads += New-SaharaReadData $part[0] $part[1] $id }
    $reads += New-SaharaEndTransfer 0 $id
    $reads
}

function New-FirehoseXml([string]$Inner) { ConvertTo-TextHex "<?xml version=`"1.0`" encoding=`"UTF-8`" ?><data>$Inner</data>" }
function New-FirehoseLog([string]$Text) { New-FirehoseXml "<log value=`"$Text`"/>" }

$FirehoseAck = New-FirehoseXml '<response value="ACK" />'
$FirehoseNak = New-FirehoseXml '<response value="NAK" />'
$FirehoseRawOn = New-FirehoseXml '<response value="ACK" rawmode="true" />'
$FirehoseRawOff = New-FirehoseXml '<response value="ACK" rawmode="false" />'
$FirehoseRejected = New-FirehoseXml '<log value="Failed to authenticate Digital Signature." /><response value="NAK" />'
# What a programmer says by itself when it is the first to talk, in two packets.
$FirehoseGreeting = @(
    (New-FirehoseLog 'Chip serial num: 305419896 (0x12345678)'),
    (New-FirehoseLog 'Supported Functions: program configure power'))

# An emergency payload: a header of 0x800 bytes, then for every message a block of 0x200
# bytes with its name at offset 12 and its data in blocks of 0x200 bytes.
#   -Messages   pairs of a name and the data as bytes
#   -Cut        number of bytes to leave out at the end
function New-EdPayload([object[]]$Messages, [int]$Cut = 0) {
    $stream = [IO.MemoryStream]::new()
    $header = [byte[]]::new(0x800)
    $ascii = [Text.Encoding]::ASCII
    [void]$ascii.GetBytes('Emergency Payload', 0, 17, $header, 0)
    [void]$ascii.GetBytes('12:11:24', 0, 8, $header, 0x64)
    [void]$ascii.GetBytes('Jan 10 2014', 0, 11, $header, 0xC8)
    [void]$ascii.GetBytes('Version 000.000.003', 0, 19, $header, 0x12C)
    $info = 'Made for the tests of the Rust port'
    [void]$ascii.GetBytes($info, 0, $info.Length, $header, 0x190)
    $stream.Write($header, 0, $header.Length)
    foreach ($message in $Messages) {
        $block = [byte[]]::new(0x200)
        [void]$ascii.GetBytes($message[0], 0, $message[0].Length, $block, 12)
        $stream.Write($block, 0, $block.Length)
        [byte[]]$data = $message[1]
        $stream.Write($data, 0, $data.Length)
        $padding = (0x200 - ($data.Length % 0x200)) % 0x200
        $stream.Write([byte[]]::new($padding), 0, $padding)
    }
    $bytes = $stream.ToArray()
    if ($Cut -gt 0) { $bytes = $bytes[0..($bytes.Length - 1 - $Cut)] }
    , [byte[]]$bytes
}

function Get-TextBytes([string]$Text) { , [Text.Encoding]::ASCII.GetBytes($Text) }

# ---------------------------------------------------------------------------
# QualcommSerial: framing
# ---------------------------------------------------------------------------

# SendData with framing. The last payloads have a checksum with 7E or 7D in it.
foreach ($case in @(
        @{ name = 'frame-one-byte'; data = '06' },
        @{ name = 'frame-markers-in-payload'; data = '7E 01 7D 7D 7E 00 5E 5D' },
        @{ name = 'frame-crc-low-7e'; data = 'EC 00' },
        @{ name = 'frame-crc-low-7d'; data = '4D 04' },
        @{ name = 'frame-crc-high-7e'; data = '8A 00' },
        @{ name = 'frame-crc-high-7d'; data = '5D 01' },
        @{ name = 'frame-crc-both-7e'; data = '1B 00' },
        @{ name = 'frame-every-byte-value'; data = (ConvertTo-Hex ([byte[]](0..255))) },
        @{ name = 'frame-long'; data = (ConvertTo-Hex (New-TestData 0x405 7)) },
        @{ name = 'frame-nothing'; data = '' }
    )) {
    Save-Serial -Scenario "serial-send-$($case.name)" -Operation 'serial.send_data' -With @{ data = (Join-Hex $case.data) } -Do {
        param($serial)
        [void](Invoke-Model $serial 'SendData' @(, (ConvertFrom-Hex $case.data)))
    }
}

# SendData without framing: what MassStorage.Reboot sends to a phone of either kind.
foreach ($case in @(
        @{ name = 'sahara-reset'; data = '07 00 00 00 08 00 00 00' },
        @{ name = 'ready-made-frame'; data = '7E 0A 00 00 B6 B5 7E' }
    )) {
    Save-Serial -Scenario "serial-send-raw-$($case.name)" -Operation 'serial.send_data' -Encode $false -With @{ data = (Join-Hex $case.data) } -Do {
        param($serial)
        [void](Invoke-Model $serial 'SendData' @(, (ConvertFrom-Hex $case.data)))
    }
}

# SendCommand: what comes back, and what is made of it.
$longAnswer = ConvertTo-Hex (New-TestData 0x1F00 3)
foreach ($case in @(
        @{ name = 'ack'; command = '06'; pattern = '02'; reads = @($Ack) },
        @{ name = 'answer-without-pattern'; command = '06'; pattern = $null; reads = @((New-Frame '0D 01 02 03')) },
        @{ name = 'answer-with-markers'; command = '0C'; pattern = '7E 7D'; reads = @((New-Frame '7E 7D 00 7D 7E 20 5E')) },
        @{ name = 'answer-crc-low-7e'; command = '0C'; pattern = 'EC'; reads = @((New-Frame 'EC 00')) },
        @{ name = 'answer-crc-high-7d'; command = '0C'; pattern = '5D 01'; reads = @((New-Frame '5D 01')) },
        @{ name = 'answer-crc-both-7e'; command = '0C'; pattern = '1B'; reads = @((New-Frame '1B 00')) },
        @{ name = 'answer-long'; command = '0C'; pattern = $null; reads = @((New-Frame $longAnswer)) },
        @{ name = 'answer-is-the-pattern'; command = '18'; pattern = '18 01 00'; reads = @((New-Frame '18 01 00')) },
        @{ name = 'empty-pattern'; command = '06'; pattern = ''; reads = @($Ack) },
        @{ name = 'nak'; command = '06'; pattern = '02'; reads = @((New-Frame '03 00 06')) },
        @{ name = 'wrong-second-byte'; command = '18'; pattern = '18 01 00'; reads = @((New-Frame '18 02 00 AA')) },
        @{ name = 'answer-shorter-than-pattern'; command = '18'; pattern = '18 01 00'; reads = @((New-Frame '18 01')) },
        @{ name = 'no-answer'; command = '06'; pattern = '02'; reads = @() },
        @{ name = 'empty-transfer'; command = '06'; pattern = '02'; reads = @('') },
        @{ name = 'bad-crc'; command = '06'; pattern = '02'; reads = @((New-Frame '02' -BadCrc)) },
        @{ name = 'bad-crc-without-pattern'; command = '06'; pattern = $null; reads = @((New-Frame '0D 01 02 03' -BadCrc)) },
        @{ name = 'no-start-marker'; command = '06'; pattern = '02'; reads = @('02 6A D3 7E') },
        @{ name = 'garbage-before-frame'; command = '06'; pattern = '02'; reads = @((Join-Hex '00' $Ack)) },
        @{ name = 'only-markers'; command = '06'; pattern = $null; reads = @('7E 7E') },
        @{ name = 'frame-of-one-byte'; command = '06'; pattern = $null; reads = @('7E 02 7E') },
        @{ name = 'frame-of-a-checksum-only'; command = '06'; pattern = $null; reads = @('7E 6A D3 7E') },
        @{ name = 'two-start-markers'; command = '06'; pattern = '02'; reads = @((Join-Hex '7E' $Ack)) },
        @{ name = 'two-frames-in-one-read'; command = '06'; pattern = '02'; reads = @((Join-Hex $Ack (New-Frame '03 00 06'))) },
        @{ name = 'frame-and-garbage'; command = '06'; pattern = '02'; reads = @((Join-Hex $Ack 'FF FF 7D')) },
        @{ name = 'open-frame-then-nothing'; command = '06'; pattern = '02'; reads = @((New-Frame '02' -Open)) },
        @{ name = 'only-start-marker-then-nothing'; command = '06'; pattern = '02'; reads = @('7E') },
        # A frame in two transfers: the second one overwrites the first in the buffer.
        @{ name = 'frame-in-two-reads'; command = '06'; pattern = '02'; reads = @('7E 02 6A', 'D3 7E') },
        @{ name = 'frame-in-two-reads-start-marker-alone'; command = '06'; pattern = '02'; reads = @('7E', '02 6A D3 7E') },
        @{ name = 'part-then-whole-frame'; command = '06'; pattern = '02'; reads = @('7E 02 6A', $Ack) },
        @{ name = 'part-then-short-part-then-whole-frame'; command = '06'; pattern = '02'; reads = @('7E 01 02 03 04 05', '7E 02', $Ack) },
        @{ name = 'part-then-frame-with-old-bytes-behind'; command = '06'; pattern = $null; reads = @('7E 01 02 03 04 05 06 07 08 09', (New-Frame '0D 01')) },
        # The data ends in the escape byte: the byte behind it in the buffer is taken.
        @{ name = 'ends-in-escape'; command = '18'; pattern = $null; reads = @('7E 18 01 00 7D') },
        @{ name = 'ends-in-escape-and-fits'; command = '0C'; pattern = '78 01'; reads = @('7E 78 01 CA 7D') },
        @{ name = 'escape-before-end-marker'; command = '0C'; pattern = $null; reads = @('7E 78 01 CA 7D 7E') }
    )) {
    $with = @{ command = (Join-Hex $case.command); pattern = $(if ($null -eq $case.pattern) { $null } else { Join-Hex $case.pattern }) }
    Save-Serial -Scenario "serial-command-$($case.name)" -Operation 'serial.send_command' -With $with -Reads $case.reads -Do {
        param($serial)
        $pattern = if ($null -eq $case.pattern) { $null } else { ConvertFrom-Hex $case.pattern }
        ConvertTo-Hex (Invoke-Model $serial 'SendCommand' @((ConvertFrom-Hex $case.command), $pattern))
    }
}

# The framing switched off in one direction or in both.
foreach ($case in @(
        @{ name = 'raw-both'; encode = $false; decode = $false; command = '7E 01 7D'; pattern = '01 00 00 00'; reads = @('01 00 00 00 30 00 00 00 7E 7D') },
        @{ name = 'raw-both-wrong-answer'; encode = $false; decode = $false; command = '05 00 00 00 08 00 00 00'; pattern = '06 00 00 00'; reads = @('04 00 00 00 10 00 00 00') },
        @{ name = 'raw-both-short-answer'; encode = $false; decode = $false; command = '05 00 00 00 08 00 00 00'; pattern = '06 00 00 00'; reads = @('06 00') },
        @{ name = 'raw-both-no-answer'; encode = $false; decode = $false; command = '05 00 00 00 08 00 00 00'; pattern = '06 00 00 00'; reads = @() },
        @{ name = 'raw-both-empty-transfer'; encode = $false; decode = $false; command = '05 00 00 00 08 00 00 00'; pattern = $null; reads = @('') },
        @{ name = 'raw-command-framed-answer'; encode = $false; decode = $true; command = '07 00 02 00 00 AA 7E'; pattern = '08 00 02 00 00'; reads = @((New-Frame '08 00 02 00 00')) },
        @{ name = 'raw-command-unframed-answer'; encode = $false; decode = $true; command = '0B'; pattern = '0C'; reads = @('0C') },
        @{ name = 'framed-command-raw-answer'; encode = $true; decode = $false; command = '06'; pattern = '7E 02'; reads = @($Ack) },
        @{ name = 'framed-command-raw-answer-any'; encode = $true; decode = $false; command = '06'; pattern = $null; reads = @('00 01 02') }
    )) {
    $with = @{ command = (Join-Hex $case.command); pattern = $(if ($null -eq $case.pattern) { $null } else { Join-Hex $case.pattern }) }
    Save-Serial -Scenario "serial-command-$($case.name)" -Operation 'serial.send_command' -With $with -Reads $case.reads -Encode $case.encode -Decode $case.decode -Do {
        param($serial)
        $pattern = if ($null -eq $case.pattern) { $null } else { ConvertFrom-Hex $case.pattern }
        ConvertTo-Hex (Invoke-Model $serial 'SendCommand' @((ConvertFrom-Hex $case.command), $pattern))
    }
}

# GetResponse with a buffer of another size.
$frame17 = New-Frame (ConvertTo-Hex (New-TestData 13 9))
$frame40 = New-Frame (ConvertTo-Hex (New-TestData 36 5))
foreach ($case in @(
        @{ name = 'default-size'; size = 0x2000; decode = $true; pattern = '02'; reads = @($Ack) },
        @{ name = 'answer-fills-buffer'; size = 5; decode = $true; pattern = '02'; reads = @($Ack) },
        # The frame does not fit: its end comes with a second read and lands on the start of the buffer.
        @{ name = 'frame-one-byte-too-long'; size = 16; decode = $true; pattern = $null; reads = @($frame17) },
        @{ name = 'frame-much-too-long'; size = 16; decode = $true; pattern = $null; reads = @($frame40) },
        @{ name = 'raw-fills-buffer'; size = 0x20; decode = $false; pattern = $null; reads = @((ConvertTo-Hex (New-TestData 0x20 2))) },
        @{ name = 'raw-longer-than-buffer'; size = 0x20; decode = $false; pattern = $null; reads = @((ConvertTo-Hex (New-TestData 0x30 2))) },
        @{ name = 'raw-shorter-than-buffer'; size = 0x20; decode = $false; pattern = $null; reads = @('AA BB CC') },
        @{ name = 'raw-one-byte-buffer'; size = 1; decode = $false; pattern = 'AA'; reads = @('AA BB CC') },
        @{ name = 'raw-no-answer'; size = 0x60; decode = $false; pattern = $null; reads = @() }
    )) {
    $with = @{ size = $case.size; pattern = $(if ($null -eq $case.pattern) { $null } else { Join-Hex $case.pattern }) }
    Save-Serial -Scenario "serial-response-$($case.name)" -Operation 'serial.get_response' -With $with -Reads $case.reads -Decode $case.decode -Do {
        param($serial)
        $pattern = if ($null -eq $case.pattern) { $null } else { ConvertFrom-Hex $case.pattern }
        ConvertTo-Hex (Invoke-Model $serial 'GetResponse' @($pattern, [int]$case.size))
    }
}

# SetTimeOut reaches the phone as the time limit of both pipes.
Save-Serial -Scenario 'serial-timeout-then-command' -Operation 'serial.set_timeout_and_command' -With @{ ms = 1500; command = '06'; pattern = '02' } -Reads @($Ack) -Do {
    param($serial)
    [void](Invoke-Model $serial 'SetTimeOut' @(1500))
    ConvertTo-Hex (Invoke-Model $serial 'SendCommand' @((ConvertFrom-Hex '06'), (ConvertFrom-Hex '02')))
}

# ---------------------------------------------------------------------------
# Sahara
# ---------------------------------------------------------------------------

function Save-Sahara {
    param(
        [Parameter(Mandatory)][string]$Scenario,
        [Parameter(Mandatory)][string]$Operation,
        [Collections.IDictionary]$With = @{},
        [object[]]$Reads = @(),
        [Parameter(Mandatory)][scriptblock]$Do
    )
    $saharaDo = $Do
    Save-Serial -Scenario $Scenario -Operation $Operation -With $With -Reads $Reads -Do {
        param($serial)
        $sahara = New-Model 'WPinternals.QualcommSahara' @($serial)
        & $saharaDo $sahara $serial
    }
}

$hash1 = ConvertTo-Hex (New-TestData 0x20 0x11)
$hash3 = ConvertTo-Hex (New-TestData 0x60 0x33)

# GetRKH: hello, command mode, then the question for the hashes.
foreach ($case in @(
        @{ name = 'one-hash'; reads = @((New-SaharaHello 3), $SaharaCommandReady, (New-SaharaExecuteResponse 0x20), $hash1) },
        @{ name = 'three-hashes'; reads = @((New-SaharaHello 3), $SaharaCommandReady, (New-SaharaExecuteResponse 0x60), $hash3) },
        @{ name = 'hello-of-0x18-bytes'; reads = @((Join-Hex '01000000 18000000 02000000 01000000 00040000 00000000'), $SaharaCommandReady, (New-SaharaExecuteResponse 0x20), $hash1) },
        @{ name = 'no-hello'; reads = @() },
        @{ name = 'other-packet-for-hello'; reads = @((New-SaharaReadData 0 0x50)) },
        @{ name = 'hello-of-0x14-bytes'; reads = @((Join-Hex '01000000 14000000 02000000 01000000 00040000'), $SaharaCommandReady) },
        @{ name = 'hello-of-4-bytes'; reads = @('01000000') },
        @{ name = 'no-command-mode'; reads = @((New-SaharaHello 3)) },
        @{ name = 'image-transfer-in-place-of-command-mode'; reads = @((New-SaharaHello 0), (New-SaharaReadData 0 0x50)) },
        @{ name = 'command-mode-answer-of-2-bytes'; reads = @((New-SaharaHello 3), '0B 00') },
        @{ name = 'execute-refused'; reads = @((New-SaharaHello 3), $SaharaCommandReady, (New-SaharaEndTransfer 0x0B)) },
        @{ name = 'execute-not-answered'; reads = @((New-SaharaHello 3), $SaharaCommandReady) },
        @{ name = 'execute-answer-of-12-bytes'; reads = @((New-SaharaHello 3), $SaharaCommandReady, '0E000000 0C000000 03000000') },
        @{ name = 'hashes-do-not-come'; reads = @((New-SaharaHello 3), $SaharaCommandReady, (New-SaharaExecuteResponse 0x20)) },
        @{ name = 'hash-shorter-than-announced'; reads = @((New-SaharaHello 3), $SaharaCommandReady, (New-SaharaExecuteResponse 0x20), (ConvertTo-Hex (New-TestData 0x10 1))) },
        @{ name = 'announced-less-than-a-hash'; reads = @((New-SaharaHello 3), $SaharaCommandReady, (New-SaharaExecuteResponse 0x10), (ConvertTo-Hex (New-TestData 0x10 1))) },
        @{ name = 'more-than-announced'; reads = @((New-SaharaHello 3), $SaharaCommandReady, (New-SaharaExecuteResponse 0x20), $hash3) }
    )) {
    Save-Sahara -Scenario "sahara-rkh-$($case.name)" -Operation 'sahara.get_rkh' -Reads $case.reads -Do {
        param($sahara)
        ConvertTo-Hex (Invoke-Model $sahara 'GetRKH')
    }
}

# GetRKHs alone, on a phone that is in command mode already.
foreach ($case in @(
        @{ name = 'three-hashes'; reads = @((New-SaharaExecuteResponse 0x60), $hash3) },
        @{ name = 'two-hashes-and-a-half'; reads = @((New-SaharaExecuteResponse 0x50), (ConvertTo-Hex (New-TestData 0x50 4))) },
        @{ name = 'half-a-hash'; reads = @((New-SaharaExecuteResponse 0x10), (ConvertTo-Hex (New-TestData 0x10 4))) },
        @{ name = 'data-shorter-than-announced'; reads = @((New-SaharaExecuteResponse 0x40), (ConvertTo-Hex (New-TestData 0x30 4))) },
        @{ name = 'data-does-not-come'; reads = @((New-SaharaExecuteResponse 0x40)) },
        @{ name = 'other-packet'; reads = @($SaharaCommandReady) },
        @{ name = 'answer-of-3-bytes'; reads = @('0E 00 00') },
        @{ name = 'answer-of-8-bytes'; reads = @('0E000000 08000000') },
        @{ name = 'no-answer'; reads = @() }
    )) {
    Save-Sahara -Scenario "sahara-rkhs-$($case.name)" -Operation 'sahara.get_rkhs' -Reads $case.reads -Do {
        param($sahara)
        $hashes = Invoke-Model $sahara 'GetRKHs'
        , @($hashes | ForEach-Object { ConvertTo-Hex $_ })
    }
}

# SendImage with an image made for the test. The requests go back and forth, past the
# end of the image, and repeat a length, which shows what is left in the buffer.
$testImage = New-TestData 0x1234 0x51
[string]$testImageFile = Get-BlobFile $testImage
$testImageBlob = Save-Blob $testImage
foreach ($case in @(
        @{ name = 'in-order'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), (New-SaharaReadData 0x50 0x11E4), (New-SaharaEndTransfer)) },
        @{ name = 'pieces-at-odd-offsets'; reads = @($SaharaHello, (New-SaharaReadData 0 0x34), (New-SaharaReadData 0x34 0x101),
                (New-SaharaReadData 0x1000 0x234), (New-SaharaReadData 0x135 0x7), (New-SaharaReadData 0x13C 0xEC4), (New-SaharaReadData 0x1233 1), (New-SaharaEndTransfer)) },
        @{ name = 'same-part-twice'; reads = @($SaharaHello, (New-SaharaReadData 0x100 0x80), (New-SaharaReadData 0x100 0x80), (New-SaharaEndTransfer)) },
        @{ name = 'past-the-end-new-length'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), (New-SaharaReadData 0x1200 0x100), (New-SaharaEndTransfer)) },
        @{ name = 'past-the-end-same-length'; reads = @($SaharaHello, (New-SaharaReadData 0x200 0x100), (New-SaharaReadData 0x1200 0x100), (New-SaharaReadData 0x1230 0x100), (New-SaharaEndTransfer)) },
        @{ name = 'behind-the-end'; reads = @($SaharaHello, (New-SaharaReadData 0x40 0x20), (New-SaharaReadData 0x2000 0x20), (New-SaharaReadData 0x1234 0x10), (New-SaharaReadData 0xFFFFFFF0u 0x10), (New-SaharaEndTransfer)) },
        @{ name = 'ends-at-once'; reads = @($SaharaHello, (New-SaharaEndTransfer)) },
        @{ name = 'refused-with-a-status'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), (New-SaharaEndTransfer 0x1B)) },
        @{ name = 'end-of-4-bytes'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), '04000000') },
        @{ name = 'request-with-extra-bytes'; reads = @($SaharaHello, (Join-Hex (New-SaharaReadData 0x10 0x20) 'AABBCCDD'), (New-SaharaEndTransfer)) },
        @{ name = 'hello-of-0x18-bytes'; reads = @((Join-Hex '01000000 18000000 02000000 01000000 00040000 00000000'), (New-SaharaReadData 0 0x10), (New-SaharaEndTransfer)) },
        @{ name = 'no-hello'; reads = @() },
        @{ name = 'other-packet-for-hello'; reads = @($SaharaCommandReady) },
        @{ name = 'hello-of-0x17-bytes'; reads = @((Join-Hex '01000000 30000000 02000000 01000000 00040000 000000'), (New-SaharaReadData 0 0x50)) },
        @{ name = 'no-request'; reads = @($SaharaHello) },
        @{ name = 'silence-in-the-middle'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), (New-SaharaReadData 0x50 0x100)) },
        @{ name = 'other-packet-in-the-middle'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), (New-SaharaPacket 8), (New-SaharaReadData 0x50 0x100)) },
        # The request of a 64-bit boot ROM (image, offset and length as 64-bit numbers), which the original does not know.
        @{ name = 'request-in-64-bit-form'; reads = @($SaharaHello, (New-SaharaPacket 0x12 @(13, 0, 0, 0, 0x50, 0)), (New-SaharaEndTransfer)) },
        @{ name = 'request-of-0x10-bytes'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), '03000000 10000000 0D000000 50000000') },
        @{ name = 'request-of-2-bytes'; reads = @($SaharaHello, '03 00') },
        @{ name = 'empty-transfer'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), '') }
    )) {
    Save-Sahara -Scenario "sahara-image-$($case.name)" -Operation 'sahara.send_image' -With @{ path = $testImageFile; image = $testImageBlob } -Reads $case.reads -Do {
        param($sahara)
        Invoke-Model $sahara 'SendImage' @($testImageFile)
    }
}

# The file is opened after the hello was answered.
[string]$noSuchFile = Join-Path $script:UsbOut 'blobs\there-is-no-such-programmer.ede'
Save-Sahara -Scenario 'sahara-image-file-not-there' -Operation 'sahara.send_image' -With @{ path = $noSuchFile; image = $null } -Reads @($SaharaHello, (New-SaharaReadData 0 0x50)) -Do {
    param($sahara)
    Invoke-Model $sahara 'SendImage' @($noSuchFile)
}

# Handshake: the hello, the answer to it, and the first request.
foreach ($case in @(
        @{ name = 'ok'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50)) },
        @{ name = 'no-hello'; reads = @() },
        @{ name = 'short-hello'; reads = @('01000000 30000000') },
        @{ name = 'no-request'; reads = @($SaharaHello) },
        @{ name = 'other-packet-for-request'; reads = @($SaharaHello, (New-SaharaEndTransfer 4)) }
    )) {
    Save-Sahara -Scenario "sahara-handshake-$($case.name)" -Operation 'sahara.handshake' -Reads $case.reads -Do {
        param($sahara)
        Invoke-Model $sahara 'Handshake'
    }
}

foreach ($case in @(
        @{ name = 'ok'; reads = @((New-SaharaPacket 8)) },
        @{ name = 'other-packet'; reads = @($SaharaHello) },
        @{ name = 'short-answer'; reads = @('08 00') },
        @{ name = 'no-answer'; reads = @() }
    )) {
    Save-Sahara -Scenario "sahara-reset-$($case.name)" -Operation 'sahara.reset' -Reads $case.reads -Do {
        param($sahara)
        [void](Invoke-Model $sahara 'ResetSahara')
    }
}

$modeType = Get-ModelType 'WPinternals.QualcommSaharaMode'
foreach ($case in @(
        @{ name = 'image-transfer-pending'; mode = 0; reads = @((New-SaharaEndTransfer)) },
        @{ name = 'image-transfer-pending-other-packet'; mode = 0; reads = @($SaharaHello) },
        @{ name = 'image-transfer-complete-any-packet'; mode = 1; reads = @((New-SaharaPacket 6 @(1))) },
        @{ name = 'image-transfer-complete-no-answer'; mode = 1; reads = @() },
        @{ name = 'memory-debug'; mode = 2; reads = @((New-SaharaPacket 9 @(0x10000000, 0x40))) },
        @{ name = 'memory-debug-other-packet'; mode = 2; reads = @($SaharaCommandReady) },
        @{ name = 'command'; mode = 3; reads = @($SaharaCommandReady) },
        @{ name = 'command-other-packet'; mode = 3; reads = @((New-SaharaEndTransfer)) },
        @{ name = 'command-no-answer'; mode = 3; reads = @() }
    )) {
    Save-Sahara -Scenario "sahara-switch-$($case.name)" -Operation 'sahara.switch_mode' -With @{ mode = $case.mode } -Reads $case.reads -Do {
        param($sahara)
        [void](Invoke-Model $sahara 'SwitchMode' @([Enum]::ToObject($modeType, [uint32]$case.mode)))
    }
}

# StartProgrammer asks up to three times.
foreach ($case in @(
        @{ name = 'first-time'; reads = @($SaharaDone) },
        @{ name = 'second-time-after-silence'; reads = @($null, $SaharaDone) },
        @{ name = 'third-time-after-other-packets'; reads = @((New-SaharaEndTransfer), '06 00', $SaharaDone) },
        @{ name = 'never'; reads = @() },
        @{ name = 'three-other-packets'; reads = @($SaharaHello, $SaharaHello, $SaharaHello, $SaharaDone) }
    )) {
    Save-Sahara -Scenario "sahara-start-$($case.name)" -Operation 'sahara.start_programmer' -Reads $case.reads -Do {
        param($sahara)
        [void](Invoke-Model $sahara 'StartProgrammer')
    }
}

# LoadProgrammer with the test image.
foreach ($case in @(
        @{ name = 'ok'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), (New-SaharaReadData 0x50 0x11E4), (New-SaharaEndTransfer), $SaharaDone) },
        @{ name = 'image-fails'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), (New-SaharaPacket 8), $SaharaDone) },
        @{ name = 'start-fails'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), (New-SaharaEndTransfer 0x1B)) },
        @{ name = 'start-on-second-try'; reads = @($SaharaHello, (New-SaharaReadData 0 0x50), (New-SaharaEndTransfer), $null, $SaharaDone) }
    )) {
    Save-Sahara -Scenario "sahara-load-$($case.name)" -Operation 'sahara.load_programmer' -With @{ path = $testImageFile; image = $testImageBlob } -Reads $case.reads -Do {
        param($sahara)
        Wait-Task (Invoke-Model $sahara 'LoadProgrammer' @($testImageFile))
    }
}

# Real programmers, sent to a phone that asks for them like a boot ROM does.
$programmers = @(
    @{ name = 'mprg8974'; folder = $Repository; file = 'RM-1045\MPRG8974_fh.ede'; piece = 0 },
    @{ name = 'mprg8992-in-pieces'; folder = $Repository; file = 'RM-1104\MPRG8992_fh.ede'; piece = 0x8000 },
    @{ name = 'mprg8909-elf'; folder = $EmergencyFiles; file = 'RM-1127\MPRG8909_fh.ede'; piece = 0 }
)
foreach ($programmer in $programmers) {
    [string]$programmerFile = Find-RealFile $programmer.folder $programmer.file
    if (-not $programmerFile) {
        Write-Warning "The scenarios with $($programmer.file) are left out: the file is not there"
        continue
    }
    $programmerBytes = [IO.File]::ReadAllBytes($programmerFile)
    $programmerWith = @{ path = $programmerFile; image = (Save-Blob $programmerBytes) }
    $programmerReads = Get-SaharaImageReads $programmerBytes $programmer.piece

    Save-Sahara -Scenario "sahara-image-real-$($programmer.name)" -Operation 'sahara.send_image' -With $programmerWith -Reads $programmerReads -Do {
        param($sahara)
        Invoke-Model $sahara 'SendImage' @($programmerFile)
    }
    Save-Sahara -Scenario "sahara-load-real-$($programmer.name)" -Operation 'sahara.load_programmer' -With $programmerWith -Reads ($programmerReads + @($SaharaDone)) -Do {
        param($sahara)
        Wait-Task (Invoke-Model $sahara 'LoadProgrammer' @($programmerFile))
    }
    # What the application does: load the programmer, then let it restart the phone.
    Save-Sahara -Scenario "flow-programmer-and-reset-$($programmer.name)" -Operation 'flow.load_programmer_and_reset' -With $programmerWith `
        -Reads ($programmerReads + @($SaharaDone) + $FirehoseGreeting + @((New-FirehoseLog 'Host is in test mode'), $FirehoseAck, (New-FirehoseLog 'Resetting'), $FirehoseAck)) -Do {
        param($sahara, $serial)
        $firehose = New-Model 'WPinternals.QualcommFirehose' @($serial)
        $loaded = Wait-Task (Invoke-Model $sahara 'LoadProgrammer' @($programmerFile))
        $reset = if ($loaded) { Wait-Task (Invoke-Model $firehose 'Reset') } else { $null }
        [ordered]@{ loaded = $loaded; reset = $reset }
    }
}

# ---------------------------------------------------------------------------
# Firehose
# ---------------------------------------------------------------------------

function Save-Firehose {
    param(
        [Parameter(Mandatory)][string]$Scenario,
        [Parameter(Mandatory)][string]$Operation,
        [Collections.IDictionary]$With = @{},
        [object[]]$Reads = @(),
        [bool]$Framed = $false,
        [Parameter(Mandatory)][scriptblock]$Do
    )
    $firehoseDo = $Do
    Save-Serial -Scenario $Scenario -Operation $Operation -With $With -Reads $Reads -Encode $Framed -Decode $Framed -Do {
        param($serial)
        $firehose = New-Model 'WPinternals.QualcommFirehose' @($serial)
        & $firehoseDo $firehose $serial
    }
}

# ConnectToProgrammer: up to six hello packets, and listening after each of them.
$configure = '<?xml version="1.0" ?><data><configure MaxPayloadSizeToTargetInBytes="32768"/></data>'
$longLog = New-FirehoseLog ('x' * 0x2100)
$splitAck = [Text.Encoding]::ASCII.GetBytes('<?xml version="1.0" encoding="UTF-8" ?><data><response value="ACK" /></data>')
foreach ($case in @(
        @{ name = 'answer-at-once'; reads = @($FirehoseAck) },
        @{ name = 'nak-is-an-answer-too'; reads = @($FirehoseNak) },
        @{ name = 'logs-before-answer'; reads = @((New-FirehoseLog 'Host payload received'), (New-FirehoseLog 'Parsing'), (New-FirehoseLog 'Done'), $FirehoseAck) },
        @{ name = 'programmer-talks-first'; reads = $FirehoseGreeting + @($FirehoseAck) },
        @{ name = 'programmer-talks-first-with-logs'; reads = $FirehoseGreeting + @((New-FirehoseLog 'More'), (New-FirehoseLog 'And more'), $FirehoseAck) },
        @{ name = 'greeting-and-answer-in-two-packets'; reads = @($FirehoseGreeting[0], $FirehoseAck) },
        @{ name = 'greeting-then-silence-then-answer'; reads = @($FirehoseGreeting[0], $null, $FirehoseAck) },
        @{ name = 'greeting-with-answer-in-first-packet'; reads = @((New-FirehoseXml '<log value="Chip serial num: 1"/><response value="ACK" />'), (New-FirehoseLog 'Second packet'), $FirehoseAck) },
        @{ name = 'answer-to-second-hello'; reads = @($null, $FirehoseAck) },
        @{ name = 'answer-to-sixth-hello'; reads = @($null, $null, $null, $null, $null, $FirehoseAck) },
        @{ name = 'no-answer'; reads = @() },
        @{ name = 'logs-but-no-answer'; reads = @((New-FirehoseLog 'One'), (New-FirehoseLog 'Two')) },
        @{ name = 'signature-rejected-every-time'; reads = @($FirehoseRejected) * 6 },
        @{ name = 'signature-rejected-then-accepted'; reads = @($FirehoseRejected, $FirehoseRejected, $FirehoseAck) },
        @{ name = 'empty-transfer-then-answer'; reads = @('', $FirehoseAck) },
        # An answer that is cut where the words are looked for is not found.
        @{ name = 'answer-cut-inside-the-words'; reads = @((ConvertTo-Hex $splitAck[0..58]), (ConvertTo-Hex $splitAck[59..($splitAck.Length - 1)]), $FirehoseAck) },
        @{ name = 'answer-cut-behind-the-words'; reads = @((ConvertTo-Hex $splitAck[0..66]), (ConvertTo-Hex $splitAck[67..($splitAck.Length - 1)])) },
        @{ name = 'log-longer-than-the-buffer'; reads = @($longLog, $FirehoseAck) },
        # The words "response value" are looked for with the search of .NET that follows the
        # rules of a language, which skips most control characters. A tab is not one of them.
        @{ name = 'answer-with-control-characters-in-the-words'; reads = @((ConvertTo-TextHex "<data><resp`0onse`u{1F} va`u{7F}lue=`"ACK`" /></data>")) },
        @{ name = 'answer-with-tab-in-the-words'; reads = @((ConvertTo-TextHex "<data><respon`tse value=`"ACK`" /></data>")) },
        @{ name = 'answer-with-bytes-above-ascii'; reads = @((Join-Hex 'FF 80 00' $FirehoseAck 'C3 A9')) }
    )) {
    Save-Firehose -Scenario "firehose-connect-$($case.name)" -Operation 'firehose.connect' -With @{ hello = (ConvertTo-TextHex $configure) } -Reads $case.reads -Do {
        param($firehose)
        Invoke-Model $firehose 'ConnectToProgrammer' @(, (Get-TextBytes $configure))
    }
}

# Firehose on a connection with framing, which the original does when no Sahara came before.
foreach ($case in @(
        @{ name = 'answer-in-a-frame'; reads = @((New-Frame $FirehoseAck)) },
        @{ name = 'answer-without-a-frame'; reads = @($FirehoseAck) * 6 }
    )) {
    Save-Firehose -Scenario "firehose-connect-framed-$($case.name)" -Operation 'firehose.connect' -With @{ hello = (ConvertTo-TextHex $configure) } -Reads $case.reads -Framed $true -Do {
        param($firehose)
        Invoke-Model $firehose 'ConnectToProgrammer' @(, (Get-TextBytes $configure))
    }
}

foreach ($case in @(
        @{ name = 'ok'; reads = @($FirehoseAck) },
        @{ name = 'programmer-talks-first'; reads = $FirehoseGreeting + @($FirehoseAck) },
        @{ name = 'no-answer'; reads = @() }
    )) {
    Save-Firehose -Scenario "firehose-test-mode-$($case.name)" -Operation 'firehose.connect_test_mode' -Reads $case.reads -Do {
        param($firehose)
        Invoke-Model $firehose 'ConnectToProgrammerInTestMode'
    }
}

# Reset: handshake in test mode, then the power command.
foreach ($case in @(
        @{ name = 'ok'; reads = @($FirehoseAck, $FirehoseAck) },
        @{ name = 'logs-around-the-answers'; reads = $FirehoseGreeting + @((New-FirehoseLog 'Test mode'), $FirehoseAck, (New-FirehoseLog 'Resetting in 2 seconds'), (New-FirehoseLog 'Bye'), $FirehoseAck) },
        @{ name = 'nak-counts-as-done'; reads = @($FirehoseAck, $FirehoseNak) },
        @{ name = 'no-handshake'; reads = @() },
        @{ name = 'no-answer-to-reset'; reads = @($FirehoseAck) },
        @{ name = 'only-logs-after-reset'; reads = @($FirehoseAck, (New-FirehoseLog 'Resetting')) },
        @{ name = 'control-character-in-the-words'; reads = @($FirehoseAck, (ConvertTo-TextHex "<data><response`u{01} value=`"ACK`" /></data>")) }
    )) {
    Save-Firehose -Scenario "firehose-reset-$($case.name)" -Operation 'firehose.reset' -Reads $case.reads -Do {
        param($firehose)
        Wait-Task (Invoke-Model $firehose 'Reset')
    }
}

# SendEdPayload with payloads made for the test. Every call waits two seconds first.
$program = Get-TextBytes '<?xml version="1.0" ?><data><program physical_partition_number="0" start_sector="53248" num_partition_sectors="5"/></data>'
$power = Get-TextBytes '<?xml version="1.0" ?><data><power value="reset"/></data>'
$erase = Get-TextBytes '<?xml version="1.0" ?><data><erase physical_partition_number="0" start_sector="4096" num_partition_sectors="8"/></data>'
$fullPayload = New-EdPayload @(
    @('MSG_SIGNATURE', (New-TestData 0x400 1)),
    @('MSG_HASHTABLE', (New-TestData 0x400 2)),
    @('MSG_XML_CONFIGURE_\8626_edl_fh_image_config.xml', (Get-TextBytes $configure)),
    @('MSG_XML_PROGRAM_SBL1', $program),
    @('MSG_RAW_DATA_FIRST', (New-TestData 0x400 3)),
    @('MSG_RAW_DATA_NEXT', (New-TestData 0x400 4)),
    @('MSG_RAW_DATA_LAST', (New-TestData 0x1F0 5)),
    @('MSG_XML_ERASE_DDR', $erase),
    @('MSG_XML_PROGRAM_8626_gpt_v1_0.bin', $program),
    @('MSG_RAW_DATA_ALL', (New-TestData 0x200 6)),
    @('MSG_XML_POWER', $power))
$fullReads = @($FirehoseAck, $FirehoseAck, (New-FirehoseLog 'Configuring'), $FirehoseAck, $FirehoseRawOn,
    (New-FirehoseLog 'Finished sector address 53252'), $FirehoseRawOff, $FirehoseAck, $FirehoseRawOn, $FirehoseRawOff, $FirehoseAck)
$twoMessages = @(@('MSG_XML_CONFIGURE', (Get-TextBytes $configure)), @('MSG_XML_ERASE_DDR', $erase))
# The second message holds bytes above 0x7F and zero bytes in its XML.
$oddXml = [byte[]](@(0, 0) + [Text.Encoding]::ASCII.GetBytes('<data><note value="') + @(0xE9, 0x00, 0x80, 0xFF) + [Text.Encoding]::ASCII.GetBytes('"/></data>') + @(0, 0, 0))
foreach ($case in @(
        @{ name = 'all-kinds-of-messages'; payload = $fullPayload; reads = $fullReads },
        @{ name = 'programmer-talks-first'; payload = $fullPayload; reads = $FirehoseGreeting + $fullReads },
        @{ name = 'not-a-payload'; payload = (New-TestData 0x1000 1); reads = @() },
        @{ name = 'no-handshake'; payload = (New-EdPayload $twoMessages); reads = @() },
        @{ name = 'nak'; payload = (New-EdPayload $twoMessages); reads = @($FirehoseAck, $FirehoseNak) },
        @{ name = 'no-answer-to-a-message'; payload = (New-EdPayload $twoMessages); reads = @($FirehoseAck) },
        @{ name = 'raw-data-out-of-place'; payload = (New-EdPayload @(@('MSG_XML_CONFIGURE', (Get-TextBytes $configure)), @('MSG_RAW_DATA_ALL', (New-TestData 0x200 6)))); reads = @($FirehoseAck) },
        @{ name = 'command-in-raw-mode'; payload = (New-EdPayload @(@('MSG_XML_CONFIGURE', (Get-TextBytes $configure)), @('MSG_XML_PROGRAM_SBL1', $program), @('MSG_XML_POWER', $power))); reads = @($FirehoseAck, $FirehoseRawOn) },
        @{ name = 'raw-mode-stays-on-after-last'; payload = (New-EdPayload @(@('MSG_XML_CONFIGURE', (Get-TextBytes $configure)), @('MSG_XML_PROGRAM_SBL1', $program),
                    @('MSG_RAW_DATA_LAST', (New-TestData 0x200 7)), @('MSG_RAW_DATA_ALL', (New-TestData 0x200 8)))); reads = @($FirehoseAck, $FirehoseRawOn, $FirehoseAck, $FirehoseRawOff) },
        # All other words are looked for as they are: a zero byte in ACK makes it another word.
        @{ name = 'zero-byte-in-ack'; payload = (New-EdPayload $twoMessages); reads = @($FirehoseAck, (ConvertTo-TextHex "<data><res`0ponse value=`"A`0CK`" /></data>")) },
        @{ name = 'zero-byte-in-rawmode'; payload = (New-EdPayload @(@('MSG_XML_CONFIGURE', (Get-TextBytes $configure)), @('MSG_XML_PROGRAM_SBL1', $program), @('MSG_XML_POWER', $power)));
            reads = @($FirehoseAck, (ConvertTo-TextHex "<data><response value=`"ACK`" raw`0mode=`"true`" /></data>"), $FirehoseAck) },
        @{ name = 'xml-with-odd-bytes'; payload = (New-EdPayload @(@('MSG_XML_CONFIGURE', (Get-TextBytes $configure)), @('MSG_XML_NOTE', $oddXml))); reads = @($FirehoseAck, $FirehoseAck) },
        @{ name = 'last-block-cut-short'; payload = (New-EdPayload @(@('MSG_SIGNATURE', (New-TestData 0x400 1)), @('MSG_HASHTABLE', (New-TestData 0x600 2))) -Cut 0x90); reads = @($FirehoseAck, $FirehoseAck) }
    )) {
    [string]$payloadFile = Get-BlobFile $case.payload
    Save-Firehose -Scenario "firehose-payload-$($case.name)" -Operation 'firehose.send_ed_payload' -With @{ path = $payloadFile; payload = (Save-Blob $case.payload) } -Reads $case.reads -Do {
        param($firehose)
        Invoke-Model $firehose 'SendEdPayload' @($null, $payloadFile)
    }
}

# A real payload. The phone answers every message the way a programmer does.
[string]$realPayload = Find-RealFile $EmergencyFiles 'RM-1010\RM1010_fh.edp'
if ($realPayload) {
    $payloadBytes = [IO.File]::ReadAllBytes($realPayload)
    $payloadReads = [Collections.Generic.List[object]]::new()
    $raw = $false
    $first = $true
    for ($at = 0x800; $at -lt $payloadBytes.Length; $at += 0x200) {
        if ([Text.Encoding]::ASCII.GetString($payloadBytes, $at + 12, 4) -ne 'MSG_') { continue }
        $messageName = [Text.Encoding]::ASCII.GetString($payloadBytes, $at + 12, 0x80).Trim([char]0)
        if ($first) {
            # The first message is the hello: the programmer greets, then accepts.
            foreach ($packet in $FirehoseGreeting) { $payloadReads.Add($packet) }
            $payloadReads.Add($FirehoseAck)
            $first = $false
        } elseif ($messageName -match 'XML_PROGRAM') {
            $payloadReads.Add((New-FirehoseLog "start $messageName"))
            $payloadReads.Add($FirehoseRawOn)
            $raw = $true
        } elseif ($messageName -match 'RAW_DATA_(LAST|ALL)') {
            $payloadReads.Add((New-FirehoseLog 'Finished sector address'))
            $payloadReads.Add($FirehoseRawOff)
            $raw = $false
        } elseif (-not $raw) {
            $payloadReads.Add($FirehoseAck)
        }
    }
    Save-Firehose -Scenario 'firehose-payload-real-rm1010' -Operation 'firehose.send_ed_payload' -With @{ path = $realPayload; payload = (Save-Blob $payloadBytes) } -Reads $payloadReads.ToArray() -Do {
        param($firehose)
        Invoke-Model $firehose 'SendEdPayload' @($null, $realPayload)
    }
} else {
    Write-Warning 'The scenario with RM-1010\RM1010_fh.edp is left out: the file is not there'
}

# ---------------------------------------------------------------------------
# The download protocol of the boot ROM
# ---------------------------------------------------------------------------

function Save-Download {
    param(
        [Parameter(Mandatory)][string]$Scenario,
        [Parameter(Mandatory)][string]$Operation,
        [Collections.IDictionary]$With = @{},
        [object[]]$Reads = @(),
        [Parameter(Mandatory)][scriptblock]$Do
    )
    $downloadDo = $Do
    Save-Serial -Scenario $Scenario -Operation $Operation -With $With -Reads $Reads -Do {
        param($serial)
        $download = New-Model 'WPinternals.QualcommDownload' @($serial)
        & $downloadDo $download $serial
    }
}

$Nak = New-Frame '03 00 06'
$simpleAnswers = @(
    @{ name = 'ok'; reads = @($Ack) },
    @{ name = 'nak'; reads = @($Nak) },
    @{ name = 'no-answer'; reads = @() },
    @{ name = 'bad-crc'; reads = @((New-Frame '02' -BadCrc)) },
    @{ name = 'answer-without-frame'; reads = @('02') })

foreach ($case in $simpleAnswers) {
    Save-Download -Scenario "download-alive-$($case.name)" -Operation 'download.is_alive' -Reads $case.reads -Do {
        param($download)
        Invoke-Model $download 'IsAlive'
    }
    Save-Download -Scenario "download-reset-$($case.name)" -Operation 'download.reset' -Reads $case.reads -Do {
        param($download)
        [void](Invoke-Model $download 'Reset')
    }
    Save-Download -Scenario "download-shutdown-$($case.name)" -Operation 'download.shutdown' -Reads $case.reads -Do {
        param($download)
        [void](Invoke-Model $download 'Shutdown')
    }
    Save-Download -Scenario "download-start-$($case.name)" -Operation 'download.start_bootloader' -With @{ address = 0x2A000000 } -Reads $case.reads -Do {
        param($download)
        [void](Invoke-Model $download 'StartBootloader' @([uint32]0x2A000000))
    }
}
Save-Download -Scenario 'download-start-address-with-markers' -Operation 'download.start_bootloader' -With @{ address = 0x7E017D00 } -Reads @($Ack) -Do {
    param($download)
    [void](Invoke-Model $download 'StartBootloader' @([uint32]0x7E017D00))
}

$rkhAnswer = Join-Hex '18 01 00' $hash1
foreach ($case in @(
        @{ name = 'ok'; reads = @((New-Frame $rkhAnswer)) },
        @{ name = 'longer-answer'; reads = @((New-Frame (Join-Hex $rkhAnswer 'AA BB CC'))) },
        @{ name = 'hash-with-markers'; reads = @((New-Frame (Join-Hex '18 01 00' ('7E 7D ' * 16)))) },
        @{ name = 'answer-of-0x22-bytes'; reads = @((New-Frame $rkhAnswer.Substring(0, 0x44))) },
        @{ name = 'answer-of-3-bytes'; reads = @((New-Frame '18 01 00')) },
        @{ name = 'not-supported'; reads = @($Nak) },
        @{ name = 'other-status'; reads = @((New-Frame (Join-Hex '18 02 00' $hash1))) },
        @{ name = 'no-answer'; reads = @() },
        @{ name = 'bad-crc'; reads = @((New-Frame $rkhAnswer -BadCrc)) }
    )) {
    Save-Download -Scenario "download-rkh-$($case.name)" -Operation 'download.get_rkh' -Reads $case.reads -Do {
        param($download)
        ConvertTo-Hex (Invoke-Model $download 'GetRKH')
    }
}

# SendToPhoneMemory from a byte array. Data with markers in it makes the frames longer.
$memoryData = New-TestData 0x345 0x21
$markerData = [byte[]](@(0x7E, 0x7D) * 0x90)
foreach ($case in @(
        @{ name = 'four-commands'; address = 0x2A000000; data = $memoryData; offset = 0; length = [uint32]::MaxValue; reads = @($Ack) * 4 },
        @{ name = 'exactly-one-command'; address = 0x2A000000; data = (New-TestData 0x100 2); offset = 0; length = [uint32]::MaxValue; reads = @($Ack) },
        @{ name = 'one-byte'; address = 0x10; data = [byte[]]@(0x5A); offset = 0; length = [uint32]::MaxValue; reads = @($Ack) },
        @{ name = 'markers-in-data'; address = 0x7D7E0000; data = $markerData; offset = 0; length = [uint32]::MaxValue; reads = @($Ack) * 2 },
        @{ name = 'address-wraps'; address = 0xFFFFFF80u; data = $memoryData; offset = 0; length = [uint32]::MaxValue; reads = @($Ack) * 4 },
        @{ name = 'from-offset'; address = 0x2A000000; data = $memoryData; offset = 0x45; length = [uint32]::MaxValue; reads = @($Ack) * 3 },
        @{ name = 'part'; address = 0x2A000000; data = $memoryData; offset = 0x100; length = 0x101; reads = @($Ack) * 2 },
        @{ name = 'length-past-the-end'; address = 0x2A000000; data = $memoryData; offset = 0x300; length = 0x1000; reads = @($Ack) },
        @{ name = 'length-zero'; address = 0x2A000000; data = $memoryData; offset = 0; length = 0; reads = @() },
        @{ name = 'last-byte'; address = 0x2A000000; data = $memoryData; offset = 0x344; length = [uint32]::MaxValue; reads = @($Ack) },
        @{ name = 'offset-at-the-end'; address = 0x2A000000; data = $memoryData; offset = 0x345; length = [uint32]::MaxValue; reads = @() },
        @{ name = 'no-data'; address = 0x2A000000; data = [byte[]]@(); offset = 0; length = [uint32]::MaxValue; reads = @() },
        @{ name = 'second-command-refused'; address = 0x2A000000; data = $memoryData; offset = 0; length = [uint32]::MaxValue; reads = @($Ack, $Nak) },
        @{ name = 'third-command-not-answered'; address = 0x2A000000; data = $memoryData; offset = 0; length = [uint32]::MaxValue; reads = @($Ack, $Ack) },
        @{ name = 'first-answer-bad-crc'; address = 0x2A000000; data = $memoryData; offset = 0; length = [uint32]::MaxValue; reads = @((New-Frame '02' -BadCrc)) }
    )) {
    $with = @{ address = $case.address; data = (ConvertTo-DataArgument $case.data); offset = $case.offset; length = $case.length }
    Save-Download -Scenario "download-memory-$($case.name)" -Operation 'download.send_to_phone_memory' -With $with -Reads $case.reads -Do {
        param($download)
        [void](Invoke-Model $download 'SendToPhoneMemory' @([uint32]$case.address, [byte[]]$case.data, [uint32]$case.offset, [uint32]$case.length))
    }
}

# SendToPhoneMemory from a stream: every command is full length.
foreach ($case in @(
        @{ name = 'four-commands'; address = 0x2A000000; data = $memoryData; position = 0; length = [uint32]::MaxValue; reads = @($Ack) * 4 },
        @{ name = 'exactly-two-commands'; address = 0x80000000u; data = (New-TestData 0x200 2); position = 0; length = [uint32]::MaxValue; reads = @($Ack) * 2 },
        @{ name = 'one-byte'; address = 0x10; data = [byte[]]@(0x5A); position = 0; length = [uint32]::MaxValue; reads = @($Ack) },
        @{ name = 'from-position'; address = 0x2A000000; data = $memoryData; position = 0x45; length = [uint32]::MaxValue; reads = @($Ack) * 3 },
        @{ name = 'part'; address = 0x2A000000; data = $memoryData; position = 0x100; length = 0x101; reads = @($Ack) * 2 },
        @{ name = 'length-past-the-end'; address = 0x2A000000; data = $memoryData; position = 0x300; length = 0x1000; reads = @($Ack) },
        @{ name = 'at-the-end'; address = 0x2A000000; data = $memoryData; position = 0x345; length = [uint32]::MaxValue; reads = @() },
        @{ name = 'address-wraps'; address = 0xFFFFFF80u; data = $memoryData; position = 0; length = [uint32]::MaxValue; reads = @($Ack) * 4 },
        @{ name = 'second-command-refused'; address = 0x2A000000; data = $memoryData; position = 0; length = [uint32]::MaxValue; reads = @($Ack, $Nak) }
    )) {
    $with = @{ address = $case.address; data = (ConvertTo-DataArgument $case.data); position = $case.position; length = $case.length }
    Save-Download -Scenario "download-stream-$($case.name)" -Operation 'download.send_stream_to_phone_memory' -With $with -Reads $case.reads -Do {
        param($download)
        $stream = [IO.MemoryStream]::new([byte[]]$case.data)
        $stream.Position = $case.position
        [void](Invoke-Model $download 'SendToPhoneMemory' @([uint32]$case.address, $stream, [uint32]$case.length))
        [ordered]@{ position = $stream.Position }
    }
}

# What the application does with a phone in emergency download mode: ask for the root
# key hash, pick the loaders that are signed for it, send the first one and start it.
foreach ($folder in @('RM-820', 'RM-885')) {
    [string]$loaderDirectory = Find-RealFile $EmergencyFiles $folder
    $hexFile = if ($loaderDirectory) { Get-ChildItem -LiteralPath $loaderDirectory -Filter '*.hex' | Select-Object -First 1 }
    if (-not $hexFile) {
        Write-Warning "The scenario with the loader of $folder is left out: the file is not there"
        continue
    }
    [byte[]]$loaderBinary = Invoke-Static 'WPinternals.QualcommLoaders' 'ParseAsHexFile' @($hexFile.FullName)
    $loaderPartition = New-Model 'WPinternals.QualcommPartition' @($loaderBinary, [uint32]0)
    [byte[]]$loaderHash = Get-Member2 $loaderPartition 'RootKeyHash'
    $commands = [int][Math]::Ceiling($loaderBinary.Length / 0x100)
    $loaderReads = @((New-Frame (Join-Hex '18 01 00' (ConvertTo-Hex $loaderHash))), $Ack) + (@($Ack) * $commands) + @($Ack)
    Save-Download -Scenario "flow-send-loader-$($folder.ToLowerInvariant())" -Operation 'flow.send_loader' -With @{ directory = $loaderDirectory; address = 0x2A000000 } -Reads $loaderReads -Do {
        param($download)
        [byte[]]$hash = Invoke-Model $download 'GetRKH'
        $loaders = Invoke-Static 'WPinternals.QualcommLoaders' 'GetPossibleLoadersForRootKeyHash' @($loaderDirectory, $hash)
        $alive = Invoke-Model $download 'IsAlive'
        [byte[]]$binary = Get-Member2 $loaders[0] 'Binary'
        [void](Invoke-Model $download 'SendToPhoneMemory' @([uint32]0x2A000000, [byte[]]$binary, [uint32]0, [uint32]::MaxValue))
        [void](Invoke-Model $download 'StartBootloader' @([uint32]0x2A000000))
        [ordered]@{ rkh = (ConvertTo-Hex $hash); loaders = $loaders.Count; alive = $alive; size = $binary.Length }
    }
}

# ---------------------------------------------------------------------------
# The streaming download protocol of a flash loader
# ---------------------------------------------------------------------------

function Save-Flasher {
    param(
        [Parameter(Mandatory)][string]$Scenario,
        [Parameter(Mandatory)][string]$Operation,
        [Collections.IDictionary]$With = @{},
        [object[]]$Reads = @(),
        [bool]$Encode = $false,
        [Parameter(Mandatory)][scriptblock]$Do
    )
    $flasherDo = $Do
    Save-Serial -Scenario $Scenario -Operation $Operation -With $With -Reads $Reads -Encode $Encode -Do {
        param($serial)
        $flasher = New-Model 'WPinternals.QualcommFlasher' @($serial)
        & $flasherDo $flasher $serial
    }
}

$helloAnswer = New-Frame (Join-Hex '02' (ConvertTo-TextHex 'QCOM fast download protocol targ') '03 02 00 04 00 00 00 00 00 08 00 00')
$flasherCommands = @(
    @{ name = 'hello'; operation = 'flasher.hello'; method = 'Hello'; arguments = @(); with = @{}; good = $helloAnswer; other = (New-Frame '0D 05') },
    @{ name = 'security-mode'; operation = 'flasher.set_security_mode'; method = 'SetSecurityMode'; arguments = @([byte]0); with = @{ mode = 0 }; good = (New-Frame '18 00'); other = (New-Frame '0D 05') },
    @{ name = 'security-mode-1'; operation = 'flasher.set_security_mode'; method = 'SetSecurityMode'; arguments = @([byte]1); with = @{ mode = 1 }; good = (New-Frame '18'); other = (New-Frame '17 01') },
    @{ name = 'open-partition'; operation = 'flasher.open_partition'; method = 'OpenPartition'; arguments = @([byte]0x21); with = @{ id = 0x21 }; good = (New-Frame '1C 00'); other = (New-Frame '0D 05') },
    @{ name = 'open-partition-7e'; operation = 'flasher.open_partition'; method = 'OpenPartition'; arguments = @([byte]0x7E); with = @{ id = 0x7E }; good = (New-Frame '1C 01'); other = (New-Frame '1B 7E') },
    @{ name = 'close-partition'; operation = 'flasher.close_partition'; method = 'ClosePartition'; arguments = @(); with = @{}; good = (New-Frame '16'); other = (New-Frame '0D 05') },
    @{ name = 'reboot'; operation = 'flasher.reboot'; method = 'Reboot'; arguments = @(); with = @{}; good = (New-Frame '0C'); other = (New-Frame '0D 05') })
foreach ($command in $flasherCommands) {
    foreach ($case in @(
            @{ name = 'ok'; encode = $false; reads = @($command.good) },
            @{ name = 'ok-framed-command'; encode = $true; reads = @($command.good) },
            @{ name = 'other-answer'; encode = $false; reads = @($command.other) },
            @{ name = 'no-answer'; encode = $false; reads = @() },
            @{ name = 'bad-crc'; encode = $false; reads = @(($command.good -replace '7E$', '00 7E')) }
        )) {
        Save-Flasher -Scenario "flasher-$($command.name)-$($case.name)" -Operation $command.operation -With $command.with -Reads $case.reads -Encode $case.encode -Do {
            param($flasher)
            [void](Invoke-Model $flasher $command.method $command.arguments)
        }
    }
}

# The answers of a loader to the writes of a Flash call: 08 and the position of each write.
function Get-FlashAnswers([uint32]$Start, [long]$Length) {
    $answers = @()
    for ($done = 0; $done -lt $Length; $done += 0x400) {
        $position = [uint32](([long]$Start + $done) -band 0xFFFFFFFFL)
        $answers += New-Frame (Join-Hex '08' (ConvertTo-Hex32 $position))
    }
    $answers
}

$progressType = Get-ModelType 'WPinternals.HelperClasses.ProgressUpdater'
function New-Progress([uint64]$Total) {
    $callback = [Action[int, Nullable[TimeSpan]]] { param($percentage, $remaining) }
    New-Model 'WPinternals.HelperClasses.ProgressUpdater' @([uint64]$Total, $callback)
}

$flashData = New-TestData 0x41FF 0x61
foreach ($case in @(
        @{ name = 'gpt-like-the-application'; start = 0x200; data = (New-TestData 0x4200 0x61); offset = 0; length = 0x41FF; reads = (Get-FlashAnswers 0x200 0x41FF) },
        @{ name = 'one-sector'; start = 0; data = (New-TestData 0x200 0x62); offset = 0; length = 0x200; reads = (Get-FlashAnswers 0 0x200) },
        @{ name = 'exactly-two-commands'; start = 0x100000; data = (New-TestData 0x800 0x63); offset = 0; length = [uint32]::MaxValue; reads = (Get-FlashAnswers 0x100000 0x800) },
        @{ name = 'one-byte'; start = 0x7E7D7E7D; data = [byte[]]@(0x7E); offset = 0; length = [uint32]::MaxValue; reads = (Get-FlashAnswers 0x7E7D7E7D 1) },
        @{ name = 'from-offset'; start = 0x400; data = $flashData; offset = 0x3000; length = [uint32]::MaxValue; reads = (Get-FlashAnswers 0x400 0x11FF) },
        @{ name = 'part'; start = 0x400; data = $flashData; offset = 0x123; length = 0x801; reads = (Get-FlashAnswers 0x400 0x801) },
        @{ name = 'length-past-the-end'; start = 0x400; data = $flashData; offset = 0x4000; length = 0x1000; reads = (Get-FlashAnswers 0x400 0x1FF) },
        @{ name = 'length-zero'; start = 0x400; data = $flashData; offset = 0; length = 0; reads = @() },
        @{ name = 'position-wraps'; start = 0xFFFFFC00u; data = (New-TestData 0xA00 0x64); offset = 0; length = [uint32]::MaxValue; reads = (Get-FlashAnswers 0xFFFFFC00u 0xA00) },
        @{ name = 'offset-at-the-end'; start = 0; data = $flashData; offset = 0x41FF; length = [uint32]::MaxValue; reads = @() },
        @{ name = 'no-data'; start = 0; data = [byte[]]@(); offset = 0; length = [uint32]::MaxValue; reads = @() },
        @{ name = 'answer-with-other-position'; start = 0x400; data = $flashData; offset = 0; length = 0xC00; reads = @((New-Frame '08 00 04 00 00'), (New-Frame '08 00 04 00 00'), (New-Frame '08 00 0C 00 00')) },
        @{ name = 'answer-is-an-error'; start = 0x400; data = $flashData; offset = 0; length = 0xC00; reads = @((New-Frame '08 00 04 00 00'), (New-Frame '0E 57 72 69 74 65 20 66 61 69 6C 65 64')) },
        @{ name = 'answer-without-position'; start = 0x400; data = $flashData; offset = 0; length = 0xC00; reads = @((New-Frame '08')) },
        @{ name = 'no-answer-to-second-write'; start = 0x400; data = $flashData; offset = 0; length = 0xC00; reads = @((New-Frame '08 00 04 00 00')) },
        @{ name = 'framed-commands'; encode = $true; start = 0x200; data = $flashData; offset = 0; length = 0x900; reads = (Get-FlashAnswers 0x200 0x900) }
    )) {
    $encode = [bool]$case['encode']
    $with = @{ start = $case.start; data = (ConvertTo-DataArgument $case.data); offset = $case.offset; length = $case.length }
    Save-Flasher -Scenario "flasher-flash-$($case.name)" -Operation 'flasher.flash' -With $with -Reads $case.reads -Encode $encode -Do {
        param($flasher)
        $progress = New-Progress 0x100000
        $signature = [type[]]@([uint32], [byte[]], $progressType, [uint32], [uint32])
        try {
            [void](Invoke-Model $flasher 'Flash' @([uint32]$case.start, [byte[]]$case.data, $progress, [uint32]$case.offset, [uint32]$case.length) -Signature $signature)
        } finally {
            $script:lastSectors = [uint64](Get-Member2 $progress 'Progress')
        }
        [ordered]@{ sectors = $script:lastSectors }
    }
}

foreach ($case in @(
        @{ name = 'gpt-like-the-application'; start = 0x200; data = (New-TestData 0x4200 0x61); position = 0; length = 0x41FF; reads = (Get-FlashAnswers 0x200 0x41FF) },
        @{ name = 'everything'; start = 0x100000; data = (New-TestData 0x9FF 0x63); position = 0; length = [uint32]::MaxValue; reads = (Get-FlashAnswers 0x100000 0x9FF) },
        @{ name = 'from-position'; start = 0x400; data = $flashData; position = 0x3000; length = [uint32]::MaxValue; reads = (Get-FlashAnswers 0x400 0x11FF) },
        @{ name = 'part'; start = 0x400; data = $flashData; position = 0x123; length = 0x801; reads = (Get-FlashAnswers 0x400 0x801) },
        @{ name = 'length-past-the-end'; start = 0x400; data = $flashData; position = 0x4000; length = 0x1000; reads = (Get-FlashAnswers 0x400 0x1FF) },
        @{ name = 'at-the-end'; start = 0x400; data = $flashData; position = 0x41FF; length = [uint32]::MaxValue; reads = @() },
        @{ name = 'length-zero'; start = 0x400; data = $flashData; position = 0; length = 0; reads = @() },
        @{ name = 'second-write-refused'; start = 0x400; data = $flashData; position = 0; length = 0xC00; reads = @((New-Frame '08 00 04 00 00'), (New-Frame '0D 05')) }
    )) {
    $with = @{ start = $case.start; data = (ConvertTo-DataArgument $case.data); position = $case.position; length = $case.length }
    Save-Flasher -Scenario "flasher-stream-$($case.name)" -Operation 'flasher.flash_stream' -With $with -Reads $case.reads -Do {
        param($flasher)
        $progress = New-Progress 0x100000
        $stream = [IO.MemoryStream]::new([byte[]]$case.data)
        $stream.Position = $case.position
        $signature = [type[]]@([uint32], [IO.Stream], $progressType, [uint32])
        try {
            [void](Invoke-Model $flasher 'Flash' @([uint32]$case.start, $stream, $progress, [uint32]$case.length) -Signature $signature)
        } finally {
            $script:lastSectors = [uint64](Get-Member2 $progress 'Progress')
        }
        [ordered]@{ sectors = $script:lastSectors; position = $stream.Position }
    }
}

foreach ($bytes in @(0, 1, 0x1FF, 0x200, 0x201, 0x400, 0x41FF, 0xFFFFFFFFu, 0x100000000, [uint64]::MaxValue)) {
    $text = ([uint64]$bytes).ToString()
    Save-Flasher -Scenario "flasher-sector-count-$text" -Operation 'flasher.sector_count' -With @{ bytes = $text } -Do {
        param($flasher)
        (Invoke-Model $flasher 'GetSectorCount' @([uint64]$bytes)).ToString()
    }
}

# What the application does with a flash loader: hello, security mode, open the eMMC,
# write the parts of the boot chain, close, restart. Commands go without frames.
$bootSector = New-TestData 0x200 0x71
$partitionTable = New-TestData 0x4200 0x72
$bootLoader = New-TestData 0x1234 0x73
$sessionParts = @(
    @{ start = 0; data = $bootSector; length = 0x200 },
    @{ start = 0x200; data = $partitionTable; length = 0x41FF },
    @{ start = 0x680000; data = $bootLoader; length = [uint32]::MaxValue })
$sessionReads = @($helloAnswer, (New-Frame '18 00'), (New-Frame '1C 00')) +
    (Get-FlashAnswers 0 0x200) + (Get-FlashAnswers 0x200 0x41FF) + (Get-FlashAnswers 0x680000 0x1234) +
    @((New-Frame '16'), (New-Frame '0C'))
$sessionWith = @{ parts = @($sessionParts | ForEach-Object { [ordered]@{ start = $_.start; data = (ConvertTo-DataArgument $_.data); length = $_.length } }) }
Save-Flasher -Scenario 'flow-flash-boot-chain' -Operation 'flow.flash' -With $sessionWith -Reads $sessionReads -Do {
    param($flasher)
    $progress = New-Progress 0x100
    $signature = [type[]]@([uint32], [byte[]], $progressType, [uint32], [uint32])
    [void](Invoke-Model $flasher 'Hello')
    [void](Invoke-Model $flasher 'SetSecurityMode' @([byte]0))
    [void](Invoke-Model $flasher 'OpenPartition' @([byte]0x21))
    foreach ($part in $sessionParts) {
        [void](Invoke-Model $flasher 'Flash' @([uint32]$part.start, [byte[]]$part.data, $progress, [uint32]0, [uint32]$part.length) -Signature $signature)
    }
    [void](Invoke-Model $flasher 'ClosePartition')
    [void](Invoke-Model $flasher 'Reboot')
    [ordered]@{ sectors = [uint64](Get-Member2 $progress 'Progress') }
}
