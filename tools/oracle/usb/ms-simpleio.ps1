<#
.SYNOPSIS
    Records how the original code talks Simple IO to the boot loader of a
    Windows phone.

.DESCRIPTION
    A scenario is one call of SimpleIOModel, or a session of several calls on
    one connection. The arguments name the call the way the Rust port names it.

    "garbled" in the arguments of a call marks an answer that is too short.
    The original takes such an answer as if the missing bytes were zeros and
    goes on; the port returns an error. The transfers are compared all the same.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle')
)

. (Join-Path $PSScriptRoot '..\usb-common.ps1')
Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'ms-simpleio'

$Sio = 'WPinternals.Models.SimpleIO.SimpleIOModel'
$OpcodeType = Get-ModelType 'WPinternals.Models.SimpleIO.SioOpcode'

# The original writes the servicing logs to a file. The files go here and are
# removed again.
$LogRoot = [IO.Path]::GetFullPath((Join-Path $Out 'tmp-ms-simpleio-logs'))

Add-Type -TypeDefinition @'
using System;

public sealed class SioStripped
{
    public byte[] Data;
    public bool PaddingIsZero;
}

public static class SioTools
{
    // Test data that both sides can make: byte i is (i * 7 + seed) % 251.
    public static byte[] Pattern(int count, int seed)
    {
        byte[] data = new byte[count];
        for (int i = 0; i < count; i++) { data[i] = (byte)((i * 7L + seed) % 251); }
        return data;
    }

    public static string PatternHex(int count, int seed)
    {
        return Convert.ToHexString(Pattern(count, seed));
    }

    // The original writes its whole buffer to the log file for every read. This
    // takes the bytes that came from the phone out of such a file.
    public static SioStripped Strip(byte[] file, int[] sizes, int bufferSize)
    {
        int total = 0;
        foreach (int size in sizes) { total += size; }
        SioStripped result = new SioStripped { Data = new byte[total], PaddingIsZero = file.Length == (long)sizes.Length * bufferSize };
        int at = 0;
        for (int part = 0; part < sizes.Length; part++)
        {
            int start = part * bufferSize;
            if (start + bufferSize > file.Length) { result.PaddingIsZero = false; break; }
            Buffer.BlockCopy(file, start, result.Data, at, sizes[part]);
            at += sizes[part];
            for (int i = start + sizes[part]; i < start + bufferSize; i++)
            {
                if (file[i] != 0) { result.PaddingIsZero = false; }
            }
        }
        return result;
    }
}
'@

# ----------------------------------------------------------------------
# Helpers. Bytes are hex strings everywhere.
# ----------------------------------------------------------------------

function U32([long]$Value) { ConvertTo-Hex ([BitConverter]::GetBytes([uint32]$Value)) }
function I32([int]$Value) { ConvertTo-Hex ([BitConverter]::GetBytes($Value)) }
function U64([uint64]$Value) { ConvertTo-Hex ([BitConverter]::GetBytes($Value)) }
function Pattern([int]$Count, [int]$Seed = 3) { [SioTools]::PatternHex($Count, $Seed) }

# A length the way BinaryWriter writes it in front of a string.
function LengthPrefix([int]$Length) {
    $bytes = [Collections.Generic.List[byte]]::new()
    $value = $Length
    while ($value -ge 0x80) {
        $bytes.Add([byte](($value -band 0x7F) -bor 0x80))
        $value = $value -shr 7
    }
    $bytes.Add([byte]$value)
    ConvertTo-Hex $bytes.ToArray()
}

# The answer to "who are you": position, id of the kind of device (bytes 0,
# 14 and 15 of it are flags), id of the device, name.
function IdAnswer {
    param([long]$Position = 0, [int]$Fast = 0, [int]$V2 = 0, [int]$Compat = 0, [string]$Name = 'Lumia', [string]$NameHex)
    $guid = [byte[]](0x00, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xAB, 0xAC, 0xAD, 0x00, 0x00)
    $guid[0] = $Fast
    $guid[14] = $V2
    $guid[15] = $Compat
    if (-not $PSBoundParameters.ContainsKey('NameHex')) {
        $utf8 = [Text.Encoding]::UTF8.GetBytes($Name)
        $NameHex = (LengthPrefix $utf8.Length) + [Convert]::ToHexString($utf8)
    }
    (ConvertTo-Hex ([BitConverter]::GetBytes($Position))) + (ConvertTo-Hex $guid) + 'D0D1D2D3D4D5D6D7D8D9DADBDCDDDEDF' + $NameHex
}

# The kinds of phone. A phone that is none of the first three is asked a
# thousand times what it is.
$Fast = IdAnswer -Fast 1 -Name 'Fast phone'
$V2 = IdAnswer -V2 1 -Name 'New phone'
$Compat = IdAnswer -Compat 1 -Name 'Compat phone'
$Plain = IdAnswer -Name 'Plain phone'
$Busy = IdAnswer -Fast 1 -Position 1048576 -Name 'Fast phone'

$Ack = '03'
$Nack = '04'
$Failed = '05400080'   # 0x80004005 as a status

function ConvertFrom-Id($Id) {
    [ordered]@{
        position                   = $Id.Item1
        id                         = $Id.Item2.ToString()
        supports_fast_flash        = $Id.Item3
        supports_compat_fast_flash = $Id.Item4
        client_version             = $Id.Item5
        device_unique_id           = $Id.Item6.ToString()
        friendly_name_utf16        = [Convert]::ToHexString([Text.Encoding]::Unicode.GetBytes($Id.Item7))
    }
}

# Makes one call of the original and returns its result as JSON data.
function Invoke-SioCall($Model, [Collections.IDictionary]$Step, [string]$Path) {
    switch ($Step['call']) {
        'execute_raw' {
            $request = ConvertFrom-Hex $Step['request']
            if ($Step.Contains('length')) { $answer = Invoke-Model $Model 'ExecuteRawMethod' @($request, [int]$Step['length']) }
            else { $answer = Invoke-Model $Model 'ExecuteRawMethod' @(, $request) }
            if ($null -eq $answer) { return $null }
            return [ordered]@{ hex = [Convert]::ToHexString($answer) }
        }
        'send_raw' {
            $request = ConvertFrom-Hex $Step['request']
            if ($Step.Contains('length')) { [void](Invoke-Model $Model 'ExecuteRawVoidMethod' @($request, [int]$Step['length'])) }
            else { [void](Invoke-Model $Model 'ExecuteRawVoidMethod' @(, $request)) }
            return $null
        }
        'id' { return ConvertFrom-Id (Invoke-Model $Model 'GetId') }
        'id_v2' { return ConvertFrom-Id (Invoke-Model $Model 'GetIdV2') }
        'continue_boot' { return Invoke-Model $Model 'ContinueBoot' }
        'end_transfer' { return Invoke-Model $Model 'EndTransfer' }
        'flash_data_file' {
            [void](Invoke-Model $Model 'FlashDataFile' @($Step['path']))
            return $null
        }
        'reboot' {
            [void](Invoke-Model $Model 'Reboot')
            return $null
        }
        'enter_mass_storage' { return Invoke-Model $Model 'EnterMassStorage' }
        'read_disk_info' {
            $arguments = [object[]]@(0, [uint32]0, [uint64]0)
            [void](Invoke-Model $Model 'ReadDiskInfo' $arguments)
            return [ordered]@{ transfer_size = $arguments[0]; block_size = $arguments[1]; last_block = $arguments[2] }
        }
        'read_disk' {
            # The original reads into a part of a buffer. The bytes around the part have to stay.
            $offset = [int]$Step['buffer_offset']
            $count = [int]$Step['count']
            $buffer = [byte[]]::new($offset + $count + 3)
            [Array]::Fill($buffer, [byte]0xEE)
            [void](Invoke-Model $Model 'ReadDataToBuffer' @([uint64]$Step['disk_offset'], $buffer, $offset, $count, [int]$Step['transfer_size']))
            $data = [byte[]]::new($count)
            [Array]::Copy($buffer, $offset, $data, 0, $count)
            $intact = $true
            for ($i = 0; $i -lt $buffer.Length; $i++) {
                if (($i -lt $offset -or $i -ge $offset + $count) -and $buffer[$i] -ne 0xEE) { $intact = $false }
            }
            return [ordered]@{ length = $count; sha256 = (Get-Sha256 $data); surroundings_intact = $intact }
        }
        'write_disk' {
            $offset = [int]$Step['buffer_offset']
            $count = [int]$Step['count']
            $buffer = [byte[]]::new($offset + $count + 3)
            [Array]::Fill($buffer, [byte]0xEE)
            [Array]::Copy([SioTools]::Pattern($count, [int]$Step['seed']), 0, $buffer, $offset, $count)
            return Invoke-Model $Model 'WriteDataFromBuffer' @([uint64]$Step['disk_offset'], $buffer, $offset, $count, [int]$Step['transfer_size'])
        }
        'clear_id_override' { return Invoke-Model $Model 'ClearIdOverride' }
        'serial_number' {
            $serial = Invoke-Model $Model 'GetSerialNumber'
            if ($null -eq $serial) { return $null }
            return $serial.ToString()
        }
        'set_boot_mode' { return Invoke-Model $Model 'SetBootMode' @([uint32]$Step['mode'], [string]$Step['profile']) }
        'device_version' {
            # The original prints the version and returns nothing.
            $writer = [IO.StringWriter]::new()
            $console = [Console]::Out
            [Console]::SetOut($writer)
            try { [void](Invoke-Model $Model 'GetDeviceVersion') } finally { [Console]::SetOut($console) }
            return [ordered]@{ hex = $writer.ToString().Trim() }
        }
        'is_command_available' {
            return Invoke-Model $Model 'QueryForCommandAvailable' @([Enum]::ToObject($OpcodeType, [int]$Step['command']))
        }
        'servicing_logs' {
            $folder = [IO.Path]::Combine($LogRoot, [Guid]::NewGuid().ToString('N'))
            try {
                $file = [string](Invoke-Model $Model 'GetServicingLogs' @(, $folder))
                $content = [IO.File]::ReadAllBytes($file)
                $sizes = [int[]]@(foreach ($event in [MadWizard.WinUSBNet.FakeUsb]::Transcript($Path)) {
                        if ($event.Op -eq 'read' -and $event.Max -eq 262144) { $event.Data.Length }
                    })
                $stripped = [SioTools]::Strip($content, $sizes, 262144)
                return [ordered]@{
                    length          = $stripped.Data.Length
                    sha256          = (Get-Sha256 $stripped.Data)
                    file_length     = $content.Length
                    padding_is_zero = $stripped.PaddingIsZero
                    file_is_a_cab   = $file.EndsWith('.cab')
                }
            } finally {
                if (Test-Path -LiteralPath $folder) { Remove-Item -LiteralPath $folder -Recurse -Force }
            }
        }
        'device_unlock_id' {
            $arguments = [object[]]@($null, $null, $null)
            [void](Invoke-Model $Model 'QueryDeviceUnlockId' $arguments)
            return [ordered]@{
                unlock_id   = [Convert]::ToHexString($arguments[0])
                oem_id      = [Convert]::ToHexString($arguments[1])
                platform_id = [Convert]::ToHexString($arguments[2])
            }
        }
        'relock_device_unlock_id' {
            [void](Invoke-Model $Model 'RelockDeviceUnlockId')
            return $null
        }
        'unlock_token_files' {
            $files = Invoke-Model $Model 'QueryUnlockTokenFiles'
            return [ordered]@{ files = [long[]]$files }
        }
        'write_unlock_token_file' {
            $data = [SioTools]::Pattern([int]$Step['size'], [int]$Step['seed'])
            [void](Invoke-Model $Model 'WriteUnlockTokenFile' @([uint32]$Step['id'], $data))
            return $null
        }
        'bitlocker_state' { return Invoke-Model $Model 'QueryBitlockerState' }
        default { throw "No such call: $($Step['call'])" }
    }
}

function Sio([string]$Call, [Collections.IDictionary]$With = @{}, [switch]$Garbled) {
    $step = [ordered]@{ call = $Call }
    foreach ($key in $With.Keys) { $step[$key] = $With[$key] }
    if ($Garbled) { $step.garbled = $true }
    $step
}

# One call on a fresh connection.
function Add-Sio([string]$Name, [Collections.IDictionary]$Step, [object[]]$Reads = @()) {
    $path = Register-FakePhone -Reads $Reads
    Save-UsbScenario -Name $Name -Call $Step['call'] -Arguments $Step -Path $path -Body {
        $model = New-Model $Sio @($path)
        try { Invoke-SioCall $model $Step $path } finally { $model.Dispose() }
    }
}

# Several calls on one connection. The outcome of every step is recorded, and
# the pipes that the original picked and used.
function Add-SioSession([string]$Name, [object[]]$Steps, [object[]]$Reads = @(), [byte[]]$Pipes) {
    if ($Pipes) { $path = Register-FakePhone -Reads $Reads -Pipes $Pipes }
    else { $path = Register-FakePhone -Reads $Reads; $Pipes = [byte[]](0x81, 0x01) }
    $arguments = [ordered]@{ steps = $Steps; pipes = [int[]]$Pipes }
    Save-UsbScenario -Name $Name -Call 'session' -Arguments $arguments -Path $path -Body {
        $model = New-Model $Sio @($path)
        try {
            $outcomes = foreach ($step in $Steps) {
                try {
                    [ordered]@{ result = (Invoke-SioCall $model $step $path); error = $null; message = $null }
                } catch {
                    $exception = Get-RootException $_
                    [ordered]@{ result = $null; error = $exception.GetType().FullName; message = $exception.Message }
                }
            }
            $transcript = [MadWizard.WinUSBNet.FakeUsb]::Transcript($path)
            [ordered]@{
                steps = @($outcomes)
                pipes = [ordered]@{
                    input      = [int](Get-Member2 $model 'InputPipe').Address
                    output     = [int](Get-Member2 $model 'OutputPipe').Address
                    written_to = [int[]]@($transcript | Where-Object Op -EQ 'write' | ForEach-Object { [int]$_.Pipe } | Sort-Object -Unique)
                    read_from  = [int[]]@($transcript | Where-Object Op -In 'read', 'timeout' | ForEach-Object { [int]$_.Pipe } | Sort-Object -Unique)
                }
            }
        } finally {
            $model.Dispose()
        }
    }
}

# Only the opening of the device: the control transfer and the choice of the pipes.
function Add-SioOpen([string]$Name, [byte[]]$Pipes) {
    if ($Pipes) { $path = Register-FakePhone -Pipes $Pipes }
    else { $path = Register-FakePhone; $Pipes = [byte[]](0x81, 0x01) }
    Save-UsbScenario -Name $Name -Call 'open' -Arguments ([ordered]@{ pipes = [int[]]$Pipes }) -Path $path -Body {
        $model = New-Model $Sio @($path)
        try {
            [ordered]@{
                input  = [int](Get-Member2 $model 'InputPipe').Address
                output = [int](Get-Member2 $model 'OutputPipe').Address
            }
        } finally {
            $model.Dispose()
        }
    }
}

# ----------------------------------------------------------------------
# Opening the device
# ----------------------------------------------------------------------

Add-SioOpen 'open'
Add-SioOpen 'open-out-pipe-first' ([byte[]](0x01, 0x81))
# Of several pipes of one direction the original takes the last one.
Add-SioOpen 'open-four-pipes' ([byte[]](0x81, 0x01, 0x82, 0x02))
Add-SioOpen 'open-four-pipes-in-other-order' ([byte[]](0x02, 0x83, 0x01, 0x81))
Add-SioOpen 'open-two-in-one-out' ([byte[]](0x81, 0x82, 0x01))
Add-SioOpen 'open-one-in-two-out' ([byte[]](0x01, 0x81, 0x03))
Add-SioOpen 'open-only-in-pipes' ([byte[]](0x81, 0x82))
Add-SioOpen 'open-only-an-out-pipe' ([byte[]](0x01))
Add-SioSession 'open-four-pipes-and-talk' @((Sio 'id'), (Sio 'continue_boot'), (Sio 'reboot')) @($Fast, $Ack) -Pipes ([byte[]](0x81, 0x01, 0x82, 0x02))
Add-SioSession 'open-two-pipes-and-talk' @((Sio 'id'), (Sio 'continue_boot')) @($Fast, $Ack)

# ----------------------------------------------------------------------
# Raw requests
# ----------------------------------------------------------------------

Add-Sio 'raw' (Sio 'execute_raw' @{ request = '16' }) @('0100000002000000')
Add-Sio 'raw-long-request' (Sio 'execute_raw' @{ request = (Pattern 600) }) @((Pattern 20 9))
Add-Sio 'raw-part-of-a-request' (Sio 'execute_raw' @{ request = 'AABBCCDD'; length = 2 }) @('01')
Add-Sio 'raw-none-of-a-request' (Sio 'execute_raw' @{ request = 'AABBCCDD'; length = 0 }) @('01')
Add-Sio 'raw-empty-request' (Sio 'execute_raw' @{ request = '' }) @('AA')
Add-Sio 'raw-empty-answer' (Sio 'execute_raw' @{ request = '16' }) @('')
Add-Sio 'raw-no-answer' (Sio 'execute_raw' @{ request = '0A' })
Add-Sio 'raw-answer-fills-the-buffer' (Sio 'execute_raw' @{ request = '16' }) @((Pattern 0xF000))
Add-SioSession 'raw-answer-longer-than-the-buffer' @((Sio 'execute_raw' @{ request = '16' }), (Sio 'execute_raw' @{ request = '16' }), (Sio 'execute_raw' @{ request = '16' })) @((Pattern (0xF000 + 10)), '77')
Add-Sio 'send-raw' (Sio 'send_raw' @{ request = '0A' })
Add-Sio 'send-raw-long' (Sio 'send_raw' @{ request = (Pattern 1024) })
Add-Sio 'send-raw-part' (Sio 'send_raw' @{ request = 'AABBCCDD'; length = 3 })
Add-Sio 'send-raw-empty' (Sio 'send_raw' @{ request = '' })
Add-Sio 'send-raw-leaves-the-answer-unread' (Sio 'send_raw' @{ request = '01' }) @($Fast)

# ----------------------------------------------------------------------
# What the phone is
# ----------------------------------------------------------------------

Add-Sio 'id-fast-phone' (Sio 'id') @($Fast)
Add-Sio 'id-new-phone' (Sio 'id') @($V2)
Add-Sio 'id-compat-phone' (Sio 'id') @($Compat)
Add-Sio 'id-plain-phone' (Sio 'id') @($Plain)
Add-Sio 'id-fast-and-compat' (Sio 'id') @((IdAnswer -Fast 1 -Compat 1))
Add-Sio 'id-fast-flag-high' (Sio 'id') @((IdAnswer -Fast 255))
Add-Sio 'id-compat-flag-two' (Sio 'id') @((IdAnswer -Compat 2))
Add-Sio 'id-compat-flag-high' (Sio 'id') @((IdAnswer -Compat 255))
Add-Sio 'id-version-flag-two' (Sio 'id') @((IdAnswer -V2 2))
Add-Sio 'id-version-flag-high' (Sio 'id') @((IdAnswer -V2 255))
Add-Sio 'id-all-flags' (Sio 'id') @((IdAnswer -Fast 1 -V2 1 -Compat 1))
Add-Sio 'id-position' (Sio 'id') @((IdAnswer -Position 0x123456789))
Add-Sio 'id-position-negative' (Sio 'id') @((IdAnswer -Position (-1)))
Add-Sio 'id-position-lowest' (Sio 'id') @((IdAnswer -Position ([long]::MinValue)))
Add-Sio 'id-bytes-after-the-name' (Sio 'id') @(($Fast + 'FFFF00'))

# The name: its length in front, seven bits to a byte, and UTF-8.
$accented = 'Lumia ' + [char]0xE9 + [char]0x20AC + [char]::ConvertFromUtf32(0x1F600)
Add-Sio 'id-name-empty' (Sio 'id') @((IdAnswer -Name ''))
Add-Sio 'id-name-one-character' (Sio 'id') @((IdAnswer -Name 'X'))
Add-Sio 'id-name-of-127-bytes' (Sio 'id') @((IdAnswer -Name ('n' * 127)))
Add-Sio 'id-name-of-128-bytes' (Sio 'id') @((IdAnswer -Name ('n' * 128)))
Add-Sio 'id-name-of-300-bytes' (Sio 'id') @((IdAnswer -Name ('abc' * 100)))
Add-Sio 'id-name-of-20000-bytes' (Sio 'id') @((IdAnswer -Name ('0123456789' * 2000)))
Add-Sio 'id-name-outside-ascii' (Sio 'id') @((IdAnswer -Name $accented))
Add-Sio 'id-name-with-nul-and-line-break' (Sio 'id') @((IdAnswer -NameHex '0541004200420A'))
Add-Sio 'id-name-character-across-128-bytes' (Sio 'id') @((IdAnswer -Name (('x' * 127) + [char]0xE9 + 'y')))
Add-Sio 'id-name-four-byte-character-across-128-bytes' (Sio 'id') @((IdAnswer -Name (('x' * 126) + [char]::ConvertFromUtf32(0x1F600) + 'y')))
Add-Sio 'id-name-length-written-long' (Sio 'id') @((IdAnswer -NameHex '818080800061'))
$NotUtf8 = [ordered]@{
    'lone-byte'               = '61FF62'
    'lone-continuation'       = '618062'
    'two-byte-start-alone'    = '61C328'
    'three-byte-start-short'  = '61E28228'
    'four-byte-start-short'   = '61F09F9828'
    'surrogate'               = '61EDA08062'
    'overlong'                = '61C08062'
    'above-the-last-code'     = '61F490808062'
    'five-byte-form'          = '61F888808080'
    'cut-off-two-bytes'       = '6162C3'
    'cut-off-three-bytes'     = '6162E282'
    'cut-off-four-bytes'      = '6162F09F98'
    'cut-off-that-cannot-be'  = '6162EDA0'
    'only-a-cut-off'          = 'E2'
}
foreach ($case in $NotUtf8.GetEnumerator()) {
    Add-Sio "id-name-not-utf8-$($case.Key)" (Sio 'id') @((IdAnswer -NameHex ((LengthPrefix ($case.Value.Length / 2)) + $case.Value)))
}
# The original decodes a name of more than 128 bytes piece by piece, and in
# another way than a shorter one.
$LongNotUtf8 = [ordered]@{
    '128-bytes-cut-off'               = ('78' * 126) + 'E282'
    '129-bytes-cut-off'               = ('78' * 127) + 'E282'
    '130-bytes-cut-off-across-pieces' = ('78' * 127) + 'E282' + '79'
    '200-bytes-cut-off'               = ('78' * 197) + 'F09F98'
    '200-bytes-cut-off-one-byte'      = ('78' * 199) + 'C3'
    '256-bytes-cut-off'               = ('78' * 254) + 'E282'
    '258-bytes-cut-off'               = ('78' * 256) + 'E282'
    '200-bytes-broken-in-the-middle'  = ('78' * 100) + 'FF' + ('79' * 97) + 'C328'
    '200-bytes-broken-at-128'         = ('78' * 127) + 'E228' + ('79' * 71)
    '200-bytes-cut-off-that-cannot-be' = ('78' * 198) + 'EDA0'
    '200-bytes-ends-with-lone-byte'   = ('78' * 199) + 'FF'
}
foreach ($case in $LongNotUtf8.GetEnumerator()) {
    Add-Sio "id-name-not-utf8-of-$($case.Key)" (Sio 'id') @((IdAnswer -NameHex ((LengthPrefix ($case.Value.Length / 2)) + $case.Value)))
}
# Two names one after the other: what the first one leaves behind.
Add-SioSession 'id-name-cut-off-and-then-another-name' @((Sio 'id'), (Sio 'id'), (Sio 'id'), (Sio 'id')) @(
    (IdAnswer -NameHex ((LengthPrefix 200) + ('78' * 198) + 'E282')), (IdAnswer -Name 'After'),
    (IdAnswer -NameHex ((LengthPrefix 3) + '78E282')), (IdAnswer -NameHex ((LengthPrefix 200) + 'AC' + ('79' * 199))))
Add-Sio 'id-name-shorter-than-its-length' (Sio 'id') @((IdAnswer -NameHex '0A4C756D6961'))
Add-Sio 'id-name-missing-after-its-length' (Sio 'id') @((IdAnswer -NameHex '05'))
Add-Sio 'id-name-length-missing' (Sio 'id') @((IdAnswer -NameHex ''))
Add-Sio 'id-name-length-cut-off' (Sio 'id') @((IdAnswer -NameHex '80'))
Add-Sio 'id-name-length-of-five-bytes-too-large' (Sio 'id') @((IdAnswer -NameHex '808080801061'))
Add-Sio 'id-name-length-negative' (Sio 'id') @((IdAnswer -NameHex 'FFFFFFFF0F61'))
Add-Sio 'id-name-length-huge' (Sio 'id') @((IdAnswer -NameHex 'FFFFFFFF0761'))
foreach ($length in 0, 1, 7, 8, 20, 23, 24, 39) {
    Add-Sio "id-cut-off-after-$length-bytes" (Sio 'id') @($Fast.Substring(0, $length * 2))
}
Add-Sio 'id-no-answer' (Sio 'id')

# Asking until the phone says something that settles it.
Add-Sio 'id-v2-fast-phone' (Sio 'id_v2') @($Fast)
Add-Sio 'id-v2-new-phone' (Sio 'id_v2') @($V2)
Add-Sio 'id-v2-compat-phone' (Sio 'id_v2') @($Compat)
Add-Sio 'id-v2-settles-with-the-third-answer' (Sio 'id_v2') @($Plain, $Plain, $Fast)
Add-Sio 'id-v2-settles-with-the-thousandth-answer' (Sio 'id_v2') (@($Plain) * 999 + @($V2))
Add-Sio 'id-v2-never-settles' (Sio 'id_v2') (@($Plain) * 1000)
Add-Sio 'id-v2-no-answer' (Sio 'id_v2')
Add-Sio 'id-v2-no-second-answer' (Sio 'id_v2') @($Plain)
Add-Sio 'id-v2-second-answer-cut-off' (Sio 'id_v2') @($Plain, $Plain.Substring(0, 30))
Add-SioSession 'id-v2-is-kept' @((Sio 'id_v2'), (Sio 'id_v2'), (Sio 'id'), (Sio 'id_v2')) @($Compat, $Fast)
Add-SioSession 'id-v2-failure-is-not-kept' @((Sio 'id_v2'), (Sio 'id_v2'), (Sio 'id_v2')) @($null, $V2)

# ----------------------------------------------------------------------
# Commands that the phone acknowledges
# ----------------------------------------------------------------------

$Answers = [ordered]@{
    'acknowledged'   = '03'
    'refused'        = '04'
    'error'          = '06'
    'zero'           = '00'
    'long-answer'    = '0300000000'
    'refused-long'   = '0403'
}
foreach ($command in 'continue_boot', 'enter_mass_storage', 'clear_id_override') {
    $name = $command -replace '_', '-'
    foreach ($answer in $Answers.GetEnumerator()) {
        Add-Sio "$name-$($answer.Key)" (Sio $command) @($answer.Value, $Fast)
    }
    Add-Sio "$name-empty-answer" (Sio $command) @('')
    Add-Sio "$name-no-answer" (Sio $command)
}
Add-Sio 'clear-id-override-then-asks-three-times' (Sio 'clear_id_override') @($Ack, $Plain, $Plain, $V2)
Add-Sio 'clear-id-override-then-no-id' (Sio 'clear_id_override') @($Ack)
Add-Sio 'clear-id-override-then-id-cut-off' (Sio 'clear_id_override') @($Ack, $Fast.Substring(0, 60))
Add-SioSession 'clear-id-override-replaces-the-kept-id' @((Sio 'id_v2'), (Sio 'clear_id_override'), (Sio 'id_v2')) @($Compat, $Ack, $Fast)
Add-SioSession 'clear-id-override-refused-keeps-the-id' @((Sio 'id_v2'), (Sio 'clear_id_override'), (Sio 'id_v2')) @($Compat, $Nack)

# ----------------------------------------------------------------------
# Ending a transfer
# ----------------------------------------------------------------------

$LogLine = '05' + [Convert]::ToHexString([Text.Encoding]::ASCII.GetBytes('flashing stopped'))
Add-Sio 'end-transfer-none-going-on' (Sio 'end_transfer') @($Fast)
Add-Sio 'end-transfer-error-and-back-at-the-start' (Sio 'end_transfer') @($Busy, '06', $Fast)
Add-Sio 'end-transfer-log-lines-first' (Sio 'end_transfer') @($Busy, $LogLine, $LogLine, '05', '0600000001', $Fast)
Add-Sio 'end-transfer-error-and-still-busy' (Sio 'end_transfer') @($Busy, '06', $Busy)
Add-Sio 'end-transfer-acknowledged' (Sio 'end_transfer') @($Busy, '03')
Add-Sio 'end-transfer-other-answer' (Sio 'end_transfer') @($Busy, '00FF')
Add-Sio 'end-transfer-empty-answer' (Sio 'end_transfer') @($Busy, '')
# An empty transfer after a log line leaves the log byte in the buffer of the original.
Add-Sio 'end-transfer-empty-after-log-line' (Sio 'end_transfer') @($Busy, $LogLine, '', '', '06', $Fast)
Add-Sio 'end-transfer-empty-after-error' (Sio 'end_transfer') @($Busy, $LogLine, '06', $Fast)
Add-Sio 'end-transfer-log-fills-the-buffer' (Sio 'end_transfer') @($Busy, ('05' * 16376), '06', $Fast)
Add-Sio 'end-transfer-log-longer-than-the-buffer' (Sio 'end_transfer') @($Busy, ('05' * 20000), '06', $Fast)
Add-Sio 'end-transfer-no-answer-after-skip' (Sio 'end_transfer') @($Busy)
Add-Sio 'end-transfer-silence-after-log-line' (Sio 'end_transfer') @($Busy, $LogLine)
Add-Sio 'end-transfer-no-id' (Sio 'end_transfer')
Add-Sio 'end-transfer-no-id-after-error' (Sio 'end_transfer') @($Busy, '06')
Add-Sio 'end-transfer-new-phone-asked-three-times' (Sio 'end_transfer') @($Plain, $Plain, (IdAnswer -V2 1 -Position 512), '06', $Plain, $V2)
Add-SioSession 'end-transfer-does-not-trust-the-kept-id' @((Sio 'id_v2'), (Sio 'end_transfer'), (Sio 'id_v2')) @($Fast, $Busy, '06', (IdAnswer -Fast 1 -Name 'Fast phone again'))
Add-SioSession 'end-transfer-keeps-the-busy-id' @((Sio 'end_transfer'), (Sio 'id_v2')) @($Busy, '03')

# ----------------------------------------------------------------------
# Commands without an answer
# ----------------------------------------------------------------------

Add-Sio 'flash-data-file' (Sio 'flash_data_file' @{ path = 'C:\Data\image.bin' })
Add-Sio 'reboot' (Sio 'reboot')
Add-Sio 'reboot-leaves-an-answer-unread' (Sio 'reboot') @($Ack)

# ----------------------------------------------------------------------
# The disk
# ----------------------------------------------------------------------

$DiskInfo = (U32 0x100000) + (U32 512) + (U64 61071359)
Add-Sio 'disk-info' (Sio 'read_disk_info') @($DiskInfo)
Add-Sio 'disk-info-of-4k-blocks' (Sio 'read_disk_info') @(((U32 0x4000) + (U32 4096) + (U64 7634943)))
Add-Sio 'disk-info-zeros' (Sio 'read_disk_info') @(('00' * 16))
Add-Sio 'disk-info-highest-values' (Sio 'read_disk_info') @(('FFFFFF7F' + ('FF' * 12)))
# The original takes the transfer size as a signed number.
Add-Sio 'disk-info-transfer-size-with-the-high-bit' (Sio 'read_disk_info') @(((U32 2147483648) + (U32 512) + (U64 100)))
Add-Sio 'disk-info-long-answer' (Sio 'read_disk_info') @(($DiskInfo + 'AABBCCDD'))
Add-Sio 'disk-info-short-answer' (Sio 'read_disk_info' -Garbled) @($DiskInfo.Substring(0, 16))
Add-Sio 'disk-info-one-byte-short' (Sio 'read_disk_info' -Garbled) @($DiskInfo.Substring(0, 30))
Add-Sio 'disk-info-empty-answer' (Sio 'read_disk_info' -Garbled) @('')
Add-Sio 'disk-info-no-answer' (Sio 'read_disk_info')

function ReadDisk([long]$Count, [int]$TransferSize, [uint64]$DiskOffset = 0x200, [int]$BufferOffset = 0, [switch]$Garbled) {
    Sio 'read_disk' @{ disk_offset = $DiskOffset; count = $Count; transfer_size = $TransferSize; buffer_offset = $BufferOffset } -Garbled:$Garbled
}

# The data of a disk as the phone sends it: one transfer for each part.
function Parts([int]$Count, [int]$TransferSize, [int]$Seed = 3) {
    $data = Pattern $Count $Seed
    for ($at = 0; $at -lt $Count; $at += $TransferSize) {
        $data.Substring($at * 2, [Math]::Min($TransferSize, $Count - $at) * 2)
    }
}

Add-Sio 'read-disk-three-parts' (ReadDisk 2500 1024) @(Parts 2500 1024)
Add-Sio 'read-disk-one-full-part' (ReadDisk 1024 1024) @(Parts 1024 1024)
Add-Sio 'read-disk-two-full-parts' (ReadDisk 2048 1024) @(Parts 2048 1024)
Add-Sio 'read-disk-less-than-a-part' (ReadDisk 100 1024) @(Parts 100 1024)
Add-Sio 'read-disk-one-byte' (ReadDisk 1 1024) @(Parts 1 1024)
Add-Sio 'read-disk-nothing' (ReadDisk 0 1024)
Add-Sio 'read-disk-parts-of-one-packet' (ReadDisk 1536 512) @(Parts 1536 512)
Add-Sio 'read-disk-parts-of-one-byte' (ReadDisk 5 1) @(Parts 5 1)
Add-Sio 'read-disk-odd-transfer-size' (ReadDisk 2500 1000) @(Parts 2500 1000)
Add-Sio 'read-disk-a-part-more-and-a-byte' (ReadDisk 1025 1024) @(Parts 1025 1024)
Add-Sio 'read-disk-large-parts' (ReadDisk 40000 16384) @(Parts 40000 16384)
Add-Sio 'read-disk-far-into-the-disk' (ReadDisk 512 0x100000 -DiskOffset 0x747BFFE00) @(Parts 512 512)
Add-Sio 'read-disk-highest-offset' (ReadDisk 512 0x100000 -DiskOffset ([uint64]::MaxValue)) @(Parts 512 512)
Add-Sio 'read-disk-into-the-middle-of-a-buffer' (ReadDisk 2500 1024 -BufferOffset 700) @(Parts 2500 1024)
# The phone sends all of it as one transfer; the reads take it apart.
Add-Sio 'read-disk-data-in-one-transfer' (ReadDisk 2500 1024) @((Pattern 2500))
Add-Sio 'read-disk-short-middle-part' (ReadDisk 2500 1024 -Garbled) @((Pattern 1024), (Pattern 1000 5), (Pattern 452 9))
Add-Sio 'read-disk-short-last-part' (ReadDisk 2500 1024 -Garbled) @((Pattern 1024), (Pattern 1024 5), (Pattern 100 9))
Add-Sio 'read-disk-empty-part' (ReadDisk 2500 1024 -Garbled) @((Pattern 1024), '', (Pattern 452 9))
Add-Sio 'read-disk-short-only-part' (ReadDisk 100 1024 -Garbled) @((Pattern 99))
Add-Sio 'read-disk-short-part-and-then-silence' (ReadDisk 2500 1024 -Garbled) @((Pattern 1000))
Add-Sio 'read-disk-no-data' (ReadDisk 2500 1024)
Add-Sio 'read-disk-data-stops' (ReadDisk 2500 1024) @((Pattern 1024), (Pattern 1024 5))

function WriteDisk([long]$Count, [int]$TransferSize, [uint64]$DiskOffset = 0x200, [int]$BufferOffset = 0, [int]$Seed = 3, [switch]$Garbled) {
    Sio 'write_disk' @{ disk_offset = $DiskOffset; count = $Count; transfer_size = $TransferSize; buffer_offset = $BufferOffset; seed = $Seed } -Garbled:$Garbled
}

# A part that is full packets (a multiple of 512 bytes) is followed by an empty transfer.
Add-Sio 'write-disk-three-parts' (WriteDisk 2500 1024) @((U64 2500))
Add-Sio 'write-disk-ends-with-a-full-packet' (WriteDisk 1536 1024) @((U64 1536))
Add-Sio 'write-disk-one-full-part' (WriteDisk 1024 1024) @((U64 1024))
Add-Sio 'write-disk-two-full-parts' (WriteDisk 2048 1024) @((U64 2048))
Add-Sio 'write-disk-less-than-a-packet' (WriteDisk 100 1024) @((U64 100))
Add-Sio 'write-disk-one-packet' (WriteDisk 512 1024) @((U64 512))
Add-Sio 'write-disk-a-byte-less-than-a-packet' (WriteDisk 511 1024) @((U64 511))
Add-Sio 'write-disk-a-byte-more-than-a-packet' (WriteDisk 513 1024) @((U64 513))
Add-Sio 'write-disk-one-byte' (WriteDisk 1 1024) @((U64 1))
Add-Sio 'write-disk-nothing' (WriteDisk 0 1024) @((U64 0))
Add-Sio 'write-disk-parts-of-one-packet' (WriteDisk 1536 512) @((U64 1536))
Add-Sio 'write-disk-odd-transfer-size' (WriteDisk 2512 1000) @((U64 2512))
Add-Sio 'write-disk-parts-of-one-byte' (WriteDisk 3 1) @((U64 3))
Add-Sio 'write-disk-large-parts' (WriteDisk 40000 16384 -Seed 11) @((U64 40000))
Add-Sio 'write-disk-far-into-the-disk' (WriteDisk 512 0x100000 -DiskOffset 0x747BFFE00) @((U64 512))
Add-Sio 'write-disk-from-the-middle-of-a-buffer' (WriteDisk 2500 1024 -BufferOffset 700) @((U64 2500))
Add-Sio 'write-disk-fewer-bytes-confirmed' (WriteDisk 2500 1024) @((U64 2499))
Add-Sio 'write-disk-more-bytes-confirmed' (WriteDisk 2500 1024) @((U64 0x100000000))
Add-Sio 'write-disk-nothing-confirmed' (WriteDisk 2500 1024) @((U64 0))
Add-Sio 'write-disk-long-answer' (WriteDisk 100 1024) @(((U64 100) + 'AABB'))
Add-Sio 'write-disk-short-answer' (WriteDisk 100 1024 -Garbled) @((U32 100))
Add-Sio 'write-disk-empty-answer' (WriteDisk 100 1024 -Garbled) @('')
Add-Sio 'write-disk-no-answer' (WriteDisk 100 1024)

Add-SioSession 'disk-read-and-written' @(
    (Sio 'read_disk_info'), (ReadDisk 1024 0x100000 -DiskOffset 0), (WriteDisk 1024 0x100000 -DiskOffset 0 -Seed 21), (ReadDisk 1024 0x100000 -DiskOffset 0)
) @($DiskInfo, (Pattern 1024), (U64 1024), (Pattern 1024 21))

# ----------------------------------------------------------------------
# Serial number, boot mode, version
# ----------------------------------------------------------------------

Add-Sio 'serial-number' (Sio 'serial_number') @('000102030405060708090A0B0C0D0E0F')
Add-Sio 'serial-number-zeros' (Sio 'serial_number') @(('00' * 16))
Add-Sio 'serial-number-short' (Sio 'serial_number') @(('11' * 15))
Add-Sio 'serial-number-long' (Sio 'serial_number') @(('11' * 17))
Add-Sio 'serial-number-empty-answer' (Sio 'serial_number') @('')
Add-Sio 'serial-number-no-answer' (Sio 'serial_number')

function BootMode([long]$Mode, [string]$ProfileName, [switch]$Garbled) { Sio 'set_boot_mode' @{ mode = $Mode; profile = $ProfileName } -Garbled:$Garbled }
Add-Sio 'boot-mode' (BootMode 1 'Default') @((U32 0))
Add-Sio 'boot-mode-refused' (BootMode 2 'Default') @('15000080')
Add-Sio 'boot-mode-without-profile' (BootMode 0 '') @((U32 0))
Add-Sio 'boot-mode-highest' (BootMode 4294967295 'x') @((U32 0))
Add-Sio 'boot-mode-profile-of-63-units' (BootMode 1 ('p' * 63)) @((U32 0))
Add-Sio 'boot-mode-profile-of-64-units' (BootMode 1 ('p' * 64)) @((U32 0))
Add-Sio 'boot-mode-profile-of-200-units' (BootMode 1 ('p' * 200)) @((U32 0))
Add-Sio 'boot-mode-profile-outside-ascii' (BootMode 1 $accented) @((U32 0))
Add-Sio 'boot-mode-profile-of-pairs-fits' (BootMode 1 (([char]::ConvertFromUtf32(0x1F600) * 31) + 'a')) @((U32 0))
Add-Sio 'boot-mode-profile-of-pairs-too-long' (BootMode 1 ([char]::ConvertFromUtf32(0x1F600) * 32)) @((U32 0))
Add-Sio 'boot-mode-long-answer' (BootMode 1 'Default') @('0100000002000000')
Add-Sio 'boot-mode-short-answer' (BootMode 1 'Default' -Garbled) @('0100')
Add-Sio 'boot-mode-empty-answer' (BootMode 1 'Default' -Garbled) @('')
Add-Sio 'boot-mode-no-answer' (BootMode 1 'Default')

Add-Sio 'device-version' (Sio 'device_version') @('0100000002000000')
Add-Sio 'device-version-long' (Sio 'device_version') @((Pattern 300))
Add-Sio 'device-version-empty-answer' (Sio 'device_version') @('')
Add-Sio 'device-version-no-answer' (Sio 'device_version')

# ----------------------------------------------------------------------
# Which commands the phone knows
# ----------------------------------------------------------------------

function Available([int]$Command) { Sio 'is_command_available' @{ command = $Command } }

# A phone of the first version is not asked: it knows the commands below 20,
# and the others when it knows the fast transfer.
foreach ($command in 1, 19, 20, 23, 24, 29) {
    Add-Sio "command-$command-on-a-compat-phone" (Available $command) @($Compat)
    Add-Sio "command-$command-on-a-fast-phone" (Available $command) @($Fast)
}
Add-Sio 'command-19-on-a-plain-phone' (Available 19) (@($Plain) * 1000)
Add-Sio 'command-24-on-a-plain-phone' (Available 24) (@($Plain) * 1000)
# A newer phone is asked, also for the old commands.
foreach ($command in 1, 10, 19, 20, 24, 25, 26, 27, 28, 29) {
    Add-Sio "command-$command-known-to-a-new-phone" (Available $command) @($V2, '01')
    Add-Sio "command-$command-unknown-to-a-new-phone" (Available $command) @($V2, '00')
}
Add-Sio 'command-new-and-fast-phone-is-asked' (Available 24) @((IdAnswer -Fast 1 -V2 1), '00')
Add-Sio 'command-answer-of-another-number' (Available 24) @($V2, 'FF')
Add-Sio 'command-answer-long' (Available 24) @($V2, '0001')
Add-Sio 'command-answer-empty' (Available 24) @($V2, '')
Add-Sio 'command-no-answer' (Available 24) @($V2)
Add-Sio 'command-no-id' (Available 24)
Add-SioSession 'commands-are-asked-for-every-time' @((Available 24), (Available 24), (Available 25), (Sio 'id_v2')) @($V2, '01', '01', '00')

# ----------------------------------------------------------------------
# Servicing logs
# ----------------------------------------------------------------------

function Logs([switch]$Garbled) { Sio 'servicing_logs' -Garbled:$Garbled }

Add-Sio 'logs' (Logs) @($Fast, (I32 1000), (Pattern 1000))
Add-Sio 'logs-of-one-byte' (Logs) @($Fast, (I32 1), '5A')
Add-Sio 'logs-fill-the-buffer' (Logs) @($Fast, (I32 262144), (Pattern 262144))
Add-Sio 'logs-fill-the-buffer-and-a-byte' (Logs) @($Fast, (I32 262145), (Pattern 262145))
Add-Sio 'logs-of-three-buffers' (Logs) @($Fast, (I32 600000), (Pattern 600000 17))
Add-Sio 'logs-in-transfers-of-16-kib' (Logs) (@($Fast, (I32 65536)) + @(Parts 65536 16384))
Add-Sio 'logs-in-uneven-transfers' (Logs) @($Fast, (I32 5000), (Pattern 1), (Pattern 4096 5), (Pattern 903 9))
Add-Sio 'logs-with-an-empty-transfer-between' (Logs) @($Fast, (I32 1000), (Pattern 600), '', (Pattern 400 5))
# Logs of no bytes: the original reads once all the same.
Add-Sio 'logs-of-no-bytes' (Logs) @($Fast, (I32 0), '')
Add-Sio 'logs-of-no-bytes-and-no-transfer' (Logs) @($Fast, (I32 0))
Add-Sio 'logs-stop-early' (Logs) @($Fast, (I32 1000), (Pattern 600))
Add-Sio 'logs-do-not-come' (Logs) @($Fast, (I32 1000))
Add-Sio 'logs-no-length' (Logs) @($Fast)
# More bytes than announced: the original would read on for ever.
Add-Sio 'logs-longer-than-announced' (Logs -Garbled) @($Fast, (I32 100), (Pattern 150))
Add-Sio 'logs-of-no-bytes-but-bytes-come' (Logs -Garbled) @($Fast, (I32 0), (Pattern 10))
Add-Sio 'logs-negative-length' (Logs -Garbled) @($Fast, (I32 (-1)), (Pattern 10))
Add-Sio 'logs-short-length' (Logs -Garbled) @($Fast, 'E803', (Pattern 1000))
Add-Sio 'logs-empty-length' (Logs -Garbled) @($Fast, '', '')
Add-Sio 'logs-long-length' (Logs) @($Fast, ((I32 4) + '01020304'))
Add-Sio 'logs-on-a-compat-phone' (Logs) @($Compat)
Add-Sio 'logs-known-to-a-new-phone' (Logs) @($V2, '01', (I32 1000), (Pattern 1000))
Add-Sio 'logs-unknown-to-a-new-phone' (Logs) @($V2, '00')
Add-Sio 'logs-no-id' (Logs)

# ----------------------------------------------------------------------
# Unlocking the boot loader
# ----------------------------------------------------------------------

$UnlockId = Pattern 32 40
$OemId = Pattern 16 80
$PlatformId = Pattern 16 120
$UnlockAnswer = (U32 0) + (U32 64) + $UnlockId + $OemId + $PlatformId

Add-Sio 'unlock-id' (Sio 'device_unlock_id') @($Fast, $UnlockAnswer)
Add-Sio 'unlock-id-in-pieces' (Sio 'device_unlock_id') @($Fast, (U32 0), (U32 64), $UnlockId, $OemId, $PlatformId)
Add-Sio 'unlock-id-in-two-transfers' (Sio 'device_unlock_id') @($Fast, ((U32 0) + (U32 64)), ($UnlockId + $OemId + $PlatformId))
Add-Sio 'unlock-id-bytes-after-it' (Sio 'device_unlock_id') @($Fast, ($UnlockAnswer + 'AABB'))
Add-Sio 'unlock-id-on-a-new-phone' (Sio 'device_unlock_id') @($V2, '01', $UnlockAnswer)
Add-Sio 'unlock-id-failed' (Sio 'device_unlock_id') @($Fast, ($Failed + ('00' * 68)))
Add-Sio 'unlock-id-failed-with-one' (Sio 'device_unlock_id') @($Fast, ((U32 1) + (U32 64) + $UnlockId + $OemId + $PlatformId))
Add-Sio 'unlock-id-failed-and-nothing-more' (Sio 'device_unlock_id') @($Fast, $Failed)
Add-Sio 'unlock-id-short-status' (Sio 'device_unlock_id' -Garbled) @($Fast, '0000', (U32 64), $UnlockId, $OemId, $PlatformId)
Add-Sio 'unlock-id-short-unlock-id' (Sio 'device_unlock_id' -Garbled) @($Fast, (U32 0), (U32 64), $UnlockId.Substring(2), $OemId, $PlatformId)
Add-Sio 'unlock-id-short-oem-id' (Sio 'device_unlock_id' -Garbled) @($Fast, (U32 0), (U32 64), $UnlockId, '', $PlatformId)
Add-Sio 'unlock-id-short-platform-id' (Sio 'device_unlock_id' -Garbled) @($Fast, $UnlockAnswer.Substring(0, 142))
Add-Sio 'unlock-id-stops-after-the-status' (Sio 'device_unlock_id') @($Fast, (U32 0))
Add-Sio 'unlock-id-stops-before-the-platform-id' (Sio 'device_unlock_id') @($Fast, $UnlockAnswer.Substring(0, 112))
Add-Sio 'unlock-id-no-answer' (Sio 'device_unlock_id') @($Fast)
Add-Sio 'unlock-id-on-a-compat-phone' (Sio 'device_unlock_id') @($Compat)
Add-Sio 'unlock-id-unknown-to-a-new-phone' (Sio 'device_unlock_id') @($V2, '00')

Add-Sio 'relock' (Sio 'relock_device_unlock_id') @($Fast, (U32 0))
Add-Sio 'relock-on-a-new-phone' (Sio 'relock_device_unlock_id') @($V2, '01', (U32 0))
Add-Sio 'relock-failed' (Sio 'relock_device_unlock_id') @($Fast, $Failed)
Add-Sio 'relock-failed-with-one' (Sio 'relock_device_unlock_id') @($Fast, (U32 1))
Add-Sio 'relock-long-answer' (Sio 'relock_device_unlock_id') @($Fast, ((U32 0) + 'AABB'))
Add-Sio 'relock-short-answer' (Sio 'relock_device_unlock_id' -Garbled) @($Fast, '000000')
Add-Sio 'relock-empty-answer' (Sio 'relock_device_unlock_id' -Garbled) @($Fast, '')
Add-Sio 'relock-no-answer' (Sio 'relock_device_unlock_id') @($Fast)
Add-Sio 'relock-on-a-compat-phone' (Sio 'relock_device_unlock_id') @($Compat)

$Bitmap = '85020000000000000000000000000080'
Add-Sio 'token-files' (Sio 'unlock_token_files') @($Fast, ((U32 0) + (U32 16) + $Bitmap))
Add-Sio 'token-files-none' (Sio 'unlock_token_files') @($Fast, ('00' * 24))
Add-Sio 'token-files-all' (Sio 'unlock_token_files') @($Fast, ((U32 0) + (U32 16) + ('FF' * 16)))
Add-Sio 'token-files-first-and-last' (Sio 'unlock_token_files') @($Fast, ((U32 0) + (U32 16) + '01' + ('00' * 14) + '80'))
Add-Sio 'token-files-in-pieces' (Sio 'unlock_token_files') @($Fast, (U32 0), (U32 16), $Bitmap)
Add-Sio 'token-files-on-a-new-phone' (Sio 'unlock_token_files') @($V2, '01', ((U32 0) + (U32 16) + $Bitmap))
Add-Sio 'token-files-failed' (Sio 'unlock_token_files') @($Fast, ($Failed + (U32 16) + $Bitmap))
Add-Sio 'token-files-failed-and-nothing-more' (Sio 'unlock_token_files') @($Fast, $Failed)
Add-Sio 'token-files-short-status' (Sio 'unlock_token_files' -Garbled) @($Fast, '00', (U32 16), $Bitmap)
Add-Sio 'token-files-short-bitmap' (Sio 'unlock_token_files' -Garbled) @($Fast, (U32 0), (U32 16), $Bitmap.Substring(0, 30))
Add-Sio 'token-files-empty-bitmap' (Sio 'unlock_token_files' -Garbled) @($Fast, (U32 0), (U32 16), '')
Add-Sio 'token-files-stops-after-the-status' (Sio 'unlock_token_files') @($Fast, (U32 0))
Add-Sio 'token-files-no-answer' (Sio 'unlock_token_files') @($Fast)
Add-Sio 'token-files-on-a-compat-phone' (Sio 'unlock_token_files') @($Compat)

function WriteToken([long]$Id, [int]$Size, [int]$Seed = 3, [switch]$Garbled) { Sio 'write_unlock_token_file' @{ id = $Id; size = $Size; seed = $Seed } -Garbled:$Garbled }
Add-Sio 'write-token-file' (WriteToken 1 300) @($Fast, (U32 0))
Add-Sio 'write-token-file-on-a-new-phone' (WriteToken 1 300) @($V2, '01', (U32 0))
Add-Sio 'write-token-file-of-no-bytes' (WriteToken 0 0) @($Fast, (U32 0))
Add-Sio 'write-token-file-of-one-packet' (WriteToken 2 512) @($Fast, (U32 0))
Add-Sio 'write-token-file-highest-number' (WriteToken 127 16) @($Fast, (U32 0))
Add-Sio 'write-token-file-number-too-high' (WriteToken 128 16) @($Fast, (U32 0))
Add-Sio 'write-token-file-number-far-too-high' (WriteToken 4294967295 16) @($Fast, (U32 0))
Add-Sio 'write-token-file-of-one-mib' (WriteToken 5 1048576 -Seed 29) @($Fast, (U32 0))
Add-Sio 'write-token-file-too-large' (WriteToken 5 1048577) @($Fast, (U32 0))
Add-Sio 'write-token-file-refused' (WriteToken 1 300) @($Fast, $Failed)
Add-Sio 'write-token-file-long-answer' (WriteToken 1 300) @($Fast, ((U32 0) + 'AA'))
Add-Sio 'write-token-file-short-answer' (WriteToken 1 300 -Garbled) @($Fast, '0000')
Add-Sio 'write-token-file-no-answer' (WriteToken 1 300) @($Fast)
Add-Sio 'write-token-file-on-a-compat-phone' (WriteToken 1 300) @($Compat)
Add-Sio 'write-token-file-unknown-to-a-new-phone' (WriteToken 1 300) @($V2, '00')

Add-Sio 'bitlocker-on' (Sio 'bitlocker_state') @($Fast, ((U32 0) + '01'))
Add-Sio 'bitlocker-off' (Sio 'bitlocker_state') @($Fast, ((U32 0) + '00'))
Add-Sio 'bitlocker-in-pieces' (Sio 'bitlocker_state') @($Fast, (U32 0), '01')
Add-Sio 'bitlocker-flag-of-another-number' (Sio 'bitlocker_state') @($Fast, ((U32 0) + '80'))
Add-Sio 'bitlocker-bytes-after-it' (Sio 'bitlocker_state') @($Fast, ((U32 0) + '0000'))
Add-Sio 'bitlocker-on-a-new-phone' (Sio 'bitlocker_state') @($V2, '01', ((U32 0) + '01'))
Add-Sio 'bitlocker-failed' (Sio 'bitlocker_state') @($Fast, ($Failed + '01'))
Add-Sio 'bitlocker-failed-and-nothing-more' (Sio 'bitlocker_state') @($Fast, $Failed)
Add-Sio 'bitlocker-short-status' (Sio 'bitlocker_state' -Garbled) @($Fast, '000000', '01')
Add-Sio 'bitlocker-empty-flag' (Sio 'bitlocker_state' -Garbled) @($Fast, (U32 0), '')
Add-Sio 'bitlocker-stops-after-the-status' (Sio 'bitlocker_state') @($Fast, (U32 0))
Add-Sio 'bitlocker-no-answer' (Sio 'bitlocker_state') @($Fast)
Add-Sio 'bitlocker-on-a-compat-phone' (Sio 'bitlocker_state') @($Compat)
Add-Sio 'bitlocker-unknown-to-a-new-phone' (Sio 'bitlocker_state') @($V2, '00')

# ----------------------------------------------------------------------
# Several calls on one connection
# ----------------------------------------------------------------------

# What the application does: it shows the name, and lets the phone boot on or
# puts it into mass storage mode.
Add-SioSession 'app-name-and-continue-boot' @((Sio 'id_v2'), (Sio 'continue_boot')) @((IdAnswer -Fast 1 -Name 'Lumia950XL'), $Ack)
Add-SioSession 'app-name-and-mass-storage' @((Sio 'id_v2'), (Sio 'enter_mass_storage')) @((IdAnswer -V2 1 -Name 'Lumia950'), $Ack)
Add-SioSession 'app-plain-phone-name' @((Sio 'id_v2'), (Sio 'continue_boot')) (@($Plain) * 1000 + @($Ack))

# Unlocking on a newer phone: the id is asked for once, and every command is
# asked for before it is sent.
Add-SioSession 'unlock-on-a-new-phone' @(
    (Sio 'id_v2'), (Sio 'serial_number'), (Sio 'bitlocker_state'), (Sio 'device_unlock_id'), (Sio 'unlock_token_files'),
    (WriteToken 3 64), (Sio 'unlock_token_files'), (Sio 'relock_device_unlock_id'), (Sio 'reboot')
) @(
    $V2, '000102030405060708090A0B0C0D0E0F', '01', ((U32 0) + '00'), '01', $UnlockAnswer, '01', ('00' * 24),
    '01', (U32 0), '01', ((U32 0) + (U32 16) + '08' + ('00' * 15)), '01', (U32 0)
)
# The same on a phone of the first version with the fast transfer: no questions.
Add-SioSession 'unlock-on-a-fast-phone' @(
    (Sio 'bitlocker_state'), (Sio 'device_unlock_id'), (WriteToken 3 64), (Sio 'unlock_token_files'), (Sio 'relock_device_unlock_id')
) @($Fast, ((U32 0) + '00'), $UnlockAnswer, (U32 0), ((U32 0) + (U32 16) + '08' + ('00' * 15)), (U32 0))
# A failure in the middle does not end the conversation.
Add-SioSession 'failures-between-commands' @(
    (Sio 'device_unlock_id'), (Sio 'relock_device_unlock_id'), (Sio 'serial_number'), (Sio 'bitlocker_state'), (Sio 'continue_boot')
) @($Fast, $null, $Failed, ('11' * 15), ((U32 0) + '01'), $Nack)

if (Test-Path -LiteralPath $LogRoot) { Remove-Item -LiteralPath $LogRoot -Recurse -Force }
