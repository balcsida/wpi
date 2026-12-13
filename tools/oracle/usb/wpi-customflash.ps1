<#
.SYNOPSIS
    Records what the custom flash code of the original computes and sends:
    payloads and hashes, the generated FFU of the newer method, the memory
    model and the exploit header of the older method. The tests of the
    wpi-customflash crate compare the port against this.

.DESCRIPTION
    Two kinds of records:

    - Pure computation of the original, called through reflection:
      GetNonOptimizedPayloads, GetOptimizedPayloads, GenerateCatalogFile,
      RoundUpToChunks, ManifestIni.BuildUpManifest, UefiMemorySim,
      IsOlderFlashApp, and the FFU and UEFI classes on the images of the
      repository. "kind" names the call.

    - Whole runs of LumiaV3CustomFlash and LumiaV2CustomFlashInternal
      against a phone that exists only in memory (kind "v3-run" and
      "v2-run"). The phone is a C# class compiled below. It answers every
      command those methods send, switches between the flash and the phone
      info application as the original expects, and after a reboot command
      comes back in flash mode as soon as the original waits for it. It can
      refuse the chunk with the partition table, a payload, or the start of
      the async buffers, so that the search of the older method goes
      through several attempts. The record holds every FFU command the
      original sent (decoded, data as hex or blob) and the other commands in
      the order they were sent.

    The older method needs the path of an FFU image. Most runs use small
    images made here, with a real UEFI partition taken from an image of the
    repository, and written to the sandbox folder of the output. One run uses
    a real image of the repository as it is; it is only read.

    No real device is opened, and nothing is written outside the output
    folder: the settings of the original are redirected to the sandbox.

.PARAMETER Repository
    Folder with real FFU images. It is only read. Default: the repository
    of WPinternals.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle'),
    [string]$Repository = (Join-Path $env:ALLUSERSPROFILE 'WPinternals\Repository')
)

. (Join-Path $PSScriptRoot '..\usb-common.ps1')

$RealSettingsDir = Join-Path $env:ALLUSERSPROFILE 'WPInternals'
Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'wpi-customflash'

$WorkDir = Join-Path $env:ALLUSERSPROFILE 'wpi-customflash'
if (Test-Path -LiteralPath $WorkDir) { Remove-Item -LiteralPath $WorkDir -Recurse -Force }
[void](New-Item -ItemType Directory -Force -Path $WorkDir)

$expanded = [Environment]::ExpandEnvironmentVariables('%ALLUSERSPROFILE%\WPInternals\WPInternals.config')
if ($expanded.StartsWith($RealSettingsDir, [StringComparison]::OrdinalIgnoreCase)) {
    throw "The settings of the original are not redirected: it would write $expanded"
}

$V2Type = 'WPinternals.LumiaV2UnlockBootViewModel'
$V3Type = 'WPinternals.LumiaV3FlashRomViewModel'
$SimType = Get-ModelType 'WPinternals.UefiMemorySim'
$FlashPartType = Get-ModelType 'WPinternals.FlashPart'
$Chunk = 0x20000

# ---------------------------------------------------------------------------
# The phone and the helpers that must run on other threads than this one
# ---------------------------------------------------------------------------

Add-Type -ReferencedAssemblies $script:UsbFake.Location, 'System.Linq.Expressions', 'System.Collections', 'System.Threading', 'System.Threading.Thread', 'System.Linq' -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Linq;
using System.Linq.Expressions;
using System.Reflection;
using System.Text;
using System.Threading;
using MadWizard.WinUSBNet;

namespace WpiCustomFlash
{
    public static class Helpers
    {
        const BindingFlags All = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

        // A delegate of any type that does nothing.
        public static Delegate Noop(Type type)
        {
            MethodInfo invoke = type.GetMethod("Invoke");
            ParameterExpression[] parameters = invoke.GetParameters().Select(p => Expression.Parameter(p.ParameterType)).ToArray();
            Expression body = invoke.ReturnType == typeof(void) ? (Expression)Expression.Empty() : Expression.Default(invoke.ReturnType);
            return Expression.Lambda(type, body, parameters).Compile();
        }

        // Gives a notifier that was made without its constructor the empty
        // event handlers its constructor would have set.
        public static void InitNotifier(object notifier)
        {
            foreach (string name in new[] { "NewDeviceArrived", "DeviceRemoved" })
            {
                FieldInfo field = notifier.GetType().GetField(name, All);
                field.SetValue(notifier, Noop(field.FieldType));
            }
        }

        public static int Subscribers(object notifier, string name)
        {
            Delegate value = (Delegate)notifier.GetType().GetField(name, All).GetValue(notifier);
            return value == null ? 0 : value.GetInvocationList().Length;
        }

        // What the notifier does when a device of an interface arrives.
        public static void Arrive(object notifier, object phoneInterface, string path)
        {
            MethodInfo method = notifier.GetType().GetMethod("InterfaceChanged", All);
            method.Invoke(notifier, new object[] { phoneInterface, path });
        }
    }

    public sealed class Phone : IFakePhone
    {
        public byte FlashProtocolMajor = 2, FlashProtocolMinor = 41, FlashAppMajor = 2, FlashAppMinor = 27;
        public uint WriteBufferSize = 0x60000;
        public uint EmmcSectors = 0x03A3E000;
        public string PlatformId = "Nokia.TEST.P0001";
        public byte[] Security = { 0x03, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x01 };
        public ushort Mask = 0x1F;
        public string Firmware = "02540.00019.14522.26003";
        public string PhoneType = "RM-1045";
        public string ProductCode = "059V7G0";
        public byte[] GptAnswer;

        // Failures the phone makes, each counted down as it happens.
        public int FailGptSends = 0;
        public int NoAnswerStartAsync = 0;
        public int FailPayloadV2Number = -1;
        public int FailFfuIndex = -1;
        public bool FailFfuNoAnswer = false;
        public ushort FailCode = 0x1003;

        public object Notifier;
        public object FlashInterface;
        public string Path;

        readonly object _lock = new object();
        readonly Queue<byte[]> _answers = new Queue<byte[]>();
        char _mode = 'F';
        int _ffuCount = 0;
        int _payloadV2Count = 0;
        bool _afterHeader = false;

        static byte[] Ascii(string text) { return Encoding.ASCII.GetBytes(text); }

        static byte[] Answer(string signature, int length, ushort code)
        {
            byte[] answer = new byte[length];
            Ascii(signature).CopyTo(answer, 0);
            answer[6] = (byte)(code >> 8);
            answer[7] = (byte)code;
            return answer;
        }

        static void Block(List<byte> answer, byte id, byte[] payload)
        {
            answer.Add(id);
            answer.Add((byte)(payload.Length >> 8));
            answer.Add((byte)payload.Length);
            answer.AddRange(payload);
        }

        static byte[] Be32(uint value) { return new[] { (byte)(value >> 24), (byte)(value >> 16), (byte)(value >> 8), (byte)value }; }

        byte[] InfoAnswer()
        {
            List<byte> answer = new List<byte>(Ascii("NOKV"));
            answer.Add(0);
            if (_mode == 'P')
            {
                answer.AddRange(new byte[] { 3, 2, 0, 2, 0, 0 });
                return answer.ToArray();
            }
            answer.AddRange(new byte[] { 2, FlashProtocolMajor, FlashProtocolMinor, FlashAppMajor, FlashAppMinor, 7 });
            Block(answer, 0x01, Be32(0x240000));
            Block(answer, 0x02, Be32(WriteBufferSize));
            Block(answer, 0x03, Be32(EmmcSectors));
            Block(answer, 0x05, Ascii(PlatformId));
            Block(answer, 0x0F, Security);
            Block(answer, 0x10, new byte[] { 1, (byte)(Mask >> 8), (byte)Mask });
            Block(answer, 0x1F, new byte[] { 1 });
            return answer.ToArray();
        }

        static byte[] ParamAnswer(byte[] value)
        {
            byte[] answer = new byte[0x11 + value.Length];
            Ascii("NOKXFR").CopyTo(answer, 0);
            answer[0x10] = (byte)value.Length;
            value.CopyTo(answer, 0x11);
            return answer;
        }

        static byte[] VariableAnswer(string value)
        {
            byte[] text = Ascii(value);
            byte[] answer = new byte[8 + text.Length];
            Ascii("NOKXPH").CopyTo(answer, 0);
            answer[6] = (byte)(text.Length >> 8);
            answer[7] = (byte)text.Length;
            text.CopyTo(answer, 8);
            return answer;
        }

        byte[] FfuAnswer(byte[] data)
        {
            int index = _ffuCount++;
            uint subblock = data.Length >= 0x10 ? (uint)((data[0x0C] << 24) | (data[0x0D] << 16) | (data[0x0E] << 8) | data[0x0F]) : 0;
            bool header = subblock == 0x0B || subblock == 0x21;
            bool gptSend = subblock == 0x0C && _afterHeader;
            _afterHeader = header;

            if (index == FailFfuIndex)
            {
                return FailFfuNoAnswer ? null : Answer("NOKXFS", 8, FailCode);
            }
            if (gptSend && FailGptSends > 0)
            {
                FailGptSends--;
                return Answer("NOKXFS", 8, FailCode);
            }
            if (subblock == 0x1B && _payloadV2Count++ == FailPayloadV2Number)
            {
                return Answer("NOKXFS", 8, FailCode);
            }
            return Answer("NOKXFS", 8, 0);
        }

        void Reboot()
        {
            _mode = 'F';
            _afterHeader = false;
            object notifier = Notifier;
            Thread thread = new Thread(() =>
            {
                // Come back as soon as the original waits for the phone to
                // leave or to arrive, as a phone that restarts would.
                for (int i = 0; i < 6000; i++)
                {
                    if (Helpers.Subscribers(notifier, "NewDeviceArrived") > 1 || Helpers.Subscribers(notifier, "DeviceRemoved") > 1)
                    {
                        Helpers.Arrive(notifier, FlashInterface, Path);
                        return;
                    }
                    Thread.Sleep(10);
                }
            });
            thread.IsBackground = true;
            thread.Start();
        }

        public void Write(byte pipe, byte[] data)
        {
            lock (_lock)
            {
                string text = Encoding.ASCII.GetString(data, 0, Math.Min(data.Length, 16));
                byte[] answer;
                if (text.StartsWith("NOKXFS")) answer = FfuAnswer(data);
                else if (text.StartsWith("NOKXFR"))
                {
                    string param = text.Substring(7).TrimEnd('\0');
                    answer = param == "FVER" ? ParamAnswer(Ascii(Firmware))
                        : param == "RRKH" ? ParamAnswer(Enumerable.Range(0, 32).Select(i => (byte)(0xA0 + i)).ToArray())
                        : ParamAnswer(new byte[0]);
                }
                else if (text.StartsWith("NOKXPH"))
                {
                    string name = text.Substring(6).TrimEnd('\0');
                    answer = VariableAnswer(name == "TYPE" ? PhoneType : name == "CTR" ? ProductCode : name == "IMEI" ? "004401234567890" : "");
                }
                else if (text.StartsWith("NOKXCB"))
                {
                    _mode = text[6];
                    answer = Answer("NOKXCB", 8, 0);
                }
                else if (text.StartsWith("NOKXFFS"))
                {
                    if (NoAnswerStartAsync > 0) { NoAnswerStartAsync--; answer = null; }
                    else answer = Answer("NOKXFF", 8, 0);
                }
                else if (text.StartsWith("NOKXFF")) answer = Answer("NOKXFF", 8, 0);
                else if (text.StartsWith("NOKXFB")) answer = Answer("NOKXFB", 8, 0);
                else if (text.StartsWith("NOKV")) answer = InfoAnswer();
                else if (text.StartsWith("NOKT")) answer = GptAnswer;
                else if (text.StartsWith("NOKD")) answer = Answer("NOKD", 8, 0);
                else if (text == "NOKR") { Reboot(); return; }
                else answer = Ascii("NOKU");
                _answers.Enqueue(answer);
            }
        }

        public byte[] Read(byte pipe, int maxLength)
        {
            lock (_lock)
            {
                return _answers.Count > 0 ? _answers.Dequeue() : null;
            }
        }

        public void Control(byte requestType, byte request, int value, int index, byte[] data) { }
    }
}
'@

$NoopSetStatus = [WpiCustomFlash.Helpers]::Noop((Get-ModelType 'WPinternals.HelperClasses.SetWorkingStatus'))
$NoopUpdateStatus = [WpiCustomFlash.Helpers]::Noop((Get-ModelType 'WPinternals.HelperClasses.UpdateWorkingStatus'))
$InterfacesType = Get-ModelType 'WPinternals.PhoneInterfaces'
$FlashInterface = [Enum]::Parse($InterfacesType, 'Lumia_Flash')

# ---------------------------------------------------------------------------
# Bytes
# ---------------------------------------------------------------------------

function New-Bytes([int]$Length, [int]$Seed) {
    $bytes = [byte[]]::new($Length)
    [Random]::new($Seed).NextBytes($bytes)
    , $bytes
}

function Set-U32([byte[]]$Buffer, [int]$Offset, [long]$Value) { [BitConverter]::GetBytes([uint32]$Value).CopyTo($Buffer, $Offset) }
function Set-U64([byte[]]$Buffer, [int]$Offset, [long]$Value) { [BitConverter]::GetBytes([uint64]$Value).CopyTo($Buffer, $Offset) }
function Set-Ascii([byte[]]$Buffer, [int]$Offset, [string]$Text) { [Text.Encoding]::ASCII.GetBytes($Text).CopyTo($Buffer, $Offset) }
function Get-BeU32([byte[]]$Buffer, [int]$Offset) { ([uint32]$Buffer[$Offset] -shl 24) -bor ([uint32]$Buffer[$Offset + 1] -shl 16) -bor ([uint32]$Buffer[$Offset + 2] -shl 8) -bor [uint32]$Buffer[$Offset + 3] }

# Bytes for a record: hex when short, else a blob.
function Get-Slice([byte[]]$Bytes, [int]$Offset, [long]$Length) {
    $slice = [byte[]]::new($Length)
    [Array]::Copy($Bytes, $Offset, $slice, 0, $Length)
    , $slice
}

function ConvertTo-Data([byte[]]$Bytes) {
    if ($null -eq $Bytes) { return $null }
    $payload = ConvertTo-Payload $Bytes
    if ($payload.Contains('blob')) { return [ordered]@{ blob = $payload.blob; len = $payload.len } }
    [ordered]@{ hex = $payload.hex }
}

# Data for a part: random chunks, with some chunks repeated or zero.
#   $Layout: one letter per chunk: r = random, z = zeros, a / b = a fixed random chunk
function New-PartData([string]$Layout, [int]$ChunkSize, [int]$Tail, [int]$Seed) {
    $data = [IO.MemoryStream]::new()
    $fixed = @{ a = (New-Bytes $ChunkSize 7001); b = (New-Bytes $ChunkSize 7002) }
    $i = 0
    foreach ($letter in $Layout.ToCharArray()) {
        $chunk = switch ($letter) {
            'r' { New-Bytes $ChunkSize ($Seed + $i) }
            'z' { , [byte[]]::new($ChunkSize) }
            default { , $fixed["$letter"] }
        }
        $data.Write($chunk, 0, $chunk.Length)
        $i++
    }
    if ($Tail -gt 0) { $tailBytes = New-Bytes $Tail ($Seed + 999); $data.Write($tailBytes, 0, $Tail) }
    , $data.ToArray()
}

# A list of FlashPart of the original, and the description of it for the record.
function New-Parts([object[]]$Specs, [int]$ChunkSize) {
    $list = [Activator]::CreateInstance([Collections.Generic.List`1].MakeGenericType($FlashPartType))
    $records = [Collections.ArrayList]::new()
    $index = 0
    foreach ($spec in $Specs) {
        $bytes = New-PartData $spec.layout $ChunkSize $spec.tail (1000 * ($index + 1) + $spec.seed)
        $part = [Activator]::CreateInstance($FlashPartType, $true)
        Set-Member2 $part 'StartSector' ([uint32]$spec.start)
        Set-Member2 $part 'Stream' ([IO.MemoryStream]::new($bytes, $false))
        if ($spec["text"]) { Set-Member2 $part "ProgressText" $spec["text"] }
        $list.Add($part)
        [void]$records.Add([ordered]@{ start_sector = [uint32]$spec.start; data = (ConvertTo-Data $bytes); progress_text = $spec["text"] })
        $index++
    }
    @{ list = $list; records = $records }
}

function ConvertTo-PayloadRecord($Payload) {
    [ordered]@{
        chunk_count = [uint32](Get-Member2 $Payload 'ChunkCount')
        chunk_hashes = @((Get-Member2 $Payload 'ChunkHashes') | ForEach-Object { ConvertTo-Hex $_ })
        target_locations = @((Get-Member2 $Payload 'TargetLocations') | ForEach-Object { [uint32]$_ })
        stream_indexes = @((Get-Member2 $Payload 'StreamIndexes') | ForEach-Object { [uint32]$_ })
        stream_locations = @((Get-Member2 $Payload 'StreamLocations') | ForEach-Object { [int64]$_ })
        security_header_size = [uint32](Invoke-Model $Payload 'GetSecurityHeaderSize')
        store_header_size = [uint32](Invoke-Model $Payload 'GetStoreHeaderSize')
    }
}

# ---------------------------------------------------------------------------
# Payloads
# ---------------------------------------------------------------------------

$PayloadCases = [ordered]@{
    'small-chunks' = @{ chunk = 0x4000; parts = @(
            @{ start = 0x20; layout = 'rrr'; tail = 0x2000; seed = 1 },
            @{ start = 0x100; layout = 'arazb'; tail = 0; seed = 2; text = 'Second part' },
            @{ start = 0x800040; layout = 'zz'; tail = 0; seed = 3 }
        )
    }
    'large-chunks' = @{ chunk = 0x20000; parts = @(
            @{ start = 0x100; layout = 'rar'; tail = 0x1FFFF; seed = 4 },
            @{ start = 0x0; layout = 'a'; tail = 0; seed = 5 }
        )
    }
    'only-a-tail' = @{ chunk = 0x4000; parts = @(@{ start = 0x40; layout = ''; tail = 0x3FFF; seed = 6 }) }
    'no-parts' = @{ chunk = 0x4000; parts = @() }
}

foreach ($name in $PayloadCases.Keys) {
    $case = $PayloadCases[$name]
    foreach ($method in 'GetNonOptimizedPayloads', 'GetOptimizedPayloads') {
        $parts = New-Parts $case.parts $case.chunk
        $result = Invoke-Recorded {
            $payloads = Invoke-Static $V2Type $method @($parts.list, [int]$case.chunk, [uint32]8, $NoopSetStatus, $NoopUpdateStatus)
            , @($payloads | ForEach-Object { ConvertTo-PayloadRecord $_ })
        }
        Save-OracleRecord -Name "payloads-$name-$method" -Data ([ordered]@{
                kind = 'payloads'; method = $method; chunk_size = $case.chunk; parts = $parts.records; result = $result
            })
    }
}

# ---------------------------------------------------------------------------
# Catalog, padding, manifest
# ---------------------------------------------------------------------------

$CatalogInputs = [ordered]@{
    'empty' = [byte[]]::new(0)
    'abc' = [Text.Encoding]::ASCII.GetBytes('abc')
    'hashes' = (New-Bytes 0x60 11)
    'large' = (New-Bytes 0x30000 12)
}
foreach ($name in $CatalogInputs.Keys) {
    $data = $CatalogInputs[$name]
    $catalog = Invoke-Static $V3Type 'GenerateCatalogFile' @(, $data)
    Save-OracleRecord -Name "catalog-$name" -Data ([ordered]@{ kind = 'catalog'; input = (ConvertTo-Data $data); catalog = (ConvertTo-Hex $catalog) })
}

foreach ($chunkSize in 0x4000, 0x20000) {
    foreach ($length in 0, 1, 0x3FFF, 0x4000, 0x4001, 0x1FFFF, 0x20000, 0x20001, 0x5432) {
        $stream = [IO.MemoryStream]::new()
        $bytes = New-Bytes $length $length
        $stream.Write($bytes, 0, $bytes.Length)
        [void](Invoke-Static $V3Type 'RoundUpToChunks' @($stream, [uint32]$chunkSize))
        $padded = $stream.ToArray()
        Save-OracleRecord -Name ("pad-{0:X}-{1:X}" -f $chunkSize, $length) -Data ([ordered]@{
                kind = 'pad'; chunk_size = $chunkSize; input = (ConvertTo-Data $bytes); output_len = $padded.Length; output_sha256 = (Get-Sha256 $padded)
            })
    }
}

$ManifestCases = [ordered]@{
    'custom-flash' = @{ AntiTheftVersion = '1.1'; OSVersion = '10.0.11111.0'; Description = "Update on: 2026-12-13 10:11:12Z::`r`n"; Version = '2.0'; DevicePlatformId0 = 'Nokia.MSM8974.P6180'; SectorSize = 512; MinSectorCount = 0x03A3E000 }
    'empty-values' = @{ AntiTheftVersion = ''; OSVersion = $null; Description = "x"; Version = ''; DevicePlatformId0 = $null; SectorSize = 4096; MinSectorCount = 0 }
    'non-ascii' = @{ AntiTheftVersion = '1.1'; OSVersion = "10.0`u{00e9}"; Description = ''; Version = '2.0'; DevicePlatformId0 = 'P'; SectorSize = 512; MinSectorCount = 4294967295 }
}
foreach ($name in $ManifestCases.Keys) {
    $case = $ManifestCases[$name]
    $fullFlash = New-Model "$V3Type+FullFlash"
    foreach ($field in 'AntiTheftVersion', 'OSVersion', 'Description', 'Version', 'DevicePlatformId0') { Set-Member2 $fullFlash $field $case[$field] }
    $store = New-Model "$V3Type+Store"
    Set-Member2 $store 'SectorSize' ([uint32]$case.SectorSize)
    Set-Member2 $store 'MinSectorCount' ([uint32]$case.MinSectorCount)
    $manifest = Invoke-Static "$V3Type+ManifestIni" 'BuildUpManifest' @($fullFlash, $store)
    $fields = [ordered]@{}
    foreach ($field in 'AntiTheftVersion', 'OSVersion', 'Description', 'Version', 'DevicePlatformId0') { $fields[$field] = $case[$field] }
    Save-OracleRecord -Name "manifest-$name" -Data ([ordered]@{
            kind = 'manifest'; fields = $fields; sector_size = $case.SectorSize; min_sector_count = [uint32]$case.MinSectorCount
            manifest = $manifest; ascii = (ConvertTo-Hex ([Text.Encoding]::ASCII.GetBytes($manifest)))
        })
}

# ---------------------------------------------------------------------------
# The memory model
# ---------------------------------------------------------------------------

function Get-SimField([string]$Name) { $SimType.GetField($Name, $script:UsbAll).GetValue($null) }

function ConvertTo-AllocationRecord($Allocation) {
    $record = [ordered]@{}
    foreach ($field in 'TotalStart', 'TotalEnd', 'ContentStart', 'ContentEnd', 'HeadStart', 'HeadEnd', 'TailStart', 'TailEnd') {
        $record[$field] = [uint32](Get-Member2 $Allocation $field)
    }
    $record
}

function Get-SimState([object[]]$Known) {
    $buffer = Get-SimField 'Buffer'
    $allocations = [Collections.ArrayList]::new()
    foreach ($allocation in (Get-SimField 'Allocations')) {
        $id = -1
        for ($i = 0; $i -lt $Known.Count; $i++) { if ([object]::ReferenceEquals($Known[$i], $allocation)) { $id = $i } }
        [void]$allocations.Add([ordered]@{ id = $id; fields = (ConvertTo-AllocationRecord $allocation) })
    }
    $ranges = [Collections.ArrayList]::new()
    foreach ($range in (Get-SimField 'FreeMemRanges')) {
        [void]$ranges.Add([ordered]@{ start = [uint32](Get-Member2 $range 'Start'); end = [uint32](Get-Member2 $range 'End') })
    }
    [ordered]@{
        buffer_len = if ($null -eq $buffer) { 0 } else { $buffer.Length }
        buffer_sha256 = if ($null -eq $buffer) { $null } else { Get-Sha256 $buffer }
        allocations = $allocations
        free_ranges = $ranges
    }
}

# A sequence of operations on the model. "pool" and "pages" allocate and
# give the allocation the number of the operation; "free" frees the
# allocation of operation "of"; "copy" writes bytes into an allocation.
$SimSequences = [ordered]@{
    'pools-and-pages' = @(
        @{ op = 'pool'; size = 0x2000 }, @{ op = 'pool'; size = 0xFE8 }, @{ op = 'pool'; size = 0x1000 },
        @{ op = 'pool'; size = 0x80000 }, @{ op = 'pages'; size = 0x3000 }, @{ op = 'pool'; size = 0x3E8 },
        @{ op = 'pool'; size = 0xFE7 }, @{ op = 'pages'; size = 0x1001 }, @{ op = 'pool'; size = 0x12345 },
        @{ op = 'copy'; of = 0; at = 0x10; seed = 21; len = 0x40 }, @{ op = 'copy'; of = 8; at = 0; seed = 22; len = 0x2000 }
    )
    'free-in-every-place' = @(
        @{ op = 'pool'; size = 0x3000 }, @{ op = 'pool'; size = 0x5000 }, @{ op = 'pool'; size = 0x2000 },
        @{ op = 'pool'; size = 0x4000 }, @{ op = 'pool'; size = 0x1000 },
        @{ op = 'free'; of = 1 }, @{ op = 'free'; of = 2 }, @{ op = 'pool'; size = 0x1800 },
        @{ op = 'free'; of = 4 }, @{ op = 'free'; of = 3 }, @{ op = 'pool'; size = 0x6000 }, @{ op = 'free'; of = 1 },
        @{ op = 'pages'; size = 0x2000 }, @{ op = 'free'; of = 0 }, @{ op = 'free'; of = 7 }, @{ op = 'free'; of = 10 }
    )
    'free-the-only-one' = @(
        @{ op = 'pool'; size = 0x2000 }, @{ op = 'free'; of = 0 }, @{ op = 'free'; of = 0 },
        @{ op = 'pool'; size = 0x1000 }, @{ op = 'pool'; size = 0x1000 }, @{ op = 'free'; of = 3 }, @{ op = 'pool'; size = 0x800 }
    )
    'headers-like-the-exploit' = @(
        @{ op = 'pool'; size = 0x80000 }, @{ op = 'pool'; size = 0x20000 }, @{ op = 'pool'; size = 0x40000 },
        @{ op = 'pool'; size = 0x120000 }, @{ op = 'copy'; of = 2; at = 0xD0; seed = 31; len = 8 }
    )
}

foreach ($name in $SimSequences.Keys) {
    [void]$SimType.GetMethod('Reset', $script:UsbAll).Invoke($null, @())
    $known = [Collections.ArrayList]::new()
    $steps = [Collections.ArrayList]::new()
    foreach ($step in $SimSequences[$name]) {
        $copyBytes = if ($step.op -eq 'copy') { New-Bytes $step.len $step.seed } else { $null }
        $outcome = Invoke-Recorded {
            switch ($step.op) {
                'pool' { $a = Invoke-Static 'WPinternals.UefiMemorySim' 'AllocatePool' @([uint32]$step.size); ConvertTo-AllocationRecord $a; $script:last = $a }
                'pages' { $a = Invoke-Static 'WPinternals.UefiMemorySim' 'AllocatePages' @([uint32]$step.size); ConvertTo-AllocationRecord $a; $script:last = $a }
                'free' { [void](Invoke-Static 'WPinternals.UefiMemorySim' 'FreePool' @($known[$step.of])); $null }
                'copy' {
                    [void](Invoke-Model $known[$step.of] 'CopyToThisAllocation' @($copyBytes, [uint32]0, [uint32]$copyBytes.Length, [uint32]$step.at))
                    $null
                }
            }
        }
        if ($step.op -in 'pool', 'pages') {
            [void]$known.Add($(if ($outcome.ok) { $script:last } else { $null }))
        } else {
            [void]$known.Add($null)
        }
        $script:last = $null
        $record = [ordered]@{}
        foreach ($key in ($step.Keys | Sort-Object)) { $record[$key] = $step[$key] }
        if ($copyBytes) { $record.bytes = ConvertTo-Hex $copyBytes }
        $record.outcome = $outcome
        $record.state = Get-SimState $known
        [void]$steps.Add($record)
    }
    Save-OracleRecord -Name "memory-$name" -Data ([ordered]@{ kind = 'memory'; steps = $steps })
}

$rounded = foreach ($size in 0, 1, 0xFE8, 0x1000, 0x1234, 4294967280) {
    [ordered]@{ size = [uint32]$size; result = [uint32](Invoke-Static 'WPinternals.UefiMemorySim' 'RoundUpToPages' @([uint32]$size)) }
}
Save-OracleRecord -Name 'memory-round-up-to-pages' -Data ([ordered]@{ kind = 'round-up-to-pages'; cases = @($rounded) })

# ---------------------------------------------------------------------------
# IsOlderFlashApp
# ---------------------------------------------------------------------------

$older = foreach ($version in @(@(1, 0), @(1, 99), @(2, 0), @(2, 34), @(2, 40), @(2, 41), @(2, 42), @(3, 0))) {
    $info = New-Model 'WPinternals.Models.UEFIApps.Flash.LumiaFlashAppPhoneInfo'
    Set-Member2 $info 'FlashAppProtocolVersionMajor' ([byte]$version[0])
    Set-Member2 $info 'FlashAppProtocolVersionMinor' ([byte]$version[1])
    [ordered]@{ major = $version[0]; minor = $version[1]; older = [bool](Invoke-Static $V2Type 'IsOlderFlashApp' @($info)) }
}
Save-OracleRecord -Name 'older-flash-app' -Data ([ordered]@{ kind = 'older-flash-app'; cases = @($older) })

# ---------------------------------------------------------------------------
# Reference images
# ---------------------------------------------------------------------------

function Get-PartitionRange($Gpt, [string]$Name) {
    $partition = Invoke-Model $Gpt 'GetPartition' @($Name)
    if ($null -eq $partition) { return $null }
    [ordered]@{ first = [uint64](Get-Member2 $partition 'FirstSector'); last = [uint64](Get-Member2 $partition 'LastSector') }
}

# What the older method takes from an image, and what it computes from it.
function Get-ReferenceRecord($Ffu) {
    $chunkSize = [int](Get-Member2 $Ffu 'ChunkSize')
    $uefiBytes = Invoke-Model $Ffu 'GetPartition' @('UEFI')
    $uefi = New-Model 'WPinternals.UEFI' @(, [byte[]]$uefiBytes)
    $bootMgrName = (Get-Member2 $uefi 'EFIs') | ForEach-Object { Get-Member2 $_ 'Name' } |
        Where-Object { $_ -and $_.Contains('BootMgrApp') } | Select-Object -First 1
    $bootMgrSize = (Invoke-Model $uefi 'GetFile' @([string]$bootMgrName) -Signature @([string])).Length
    $gpt = Get-Member2 $Ffu 'GPT'
    $rounding = foreach ($size in 0, 1, ($chunkSize - 1), $chunkSize, ($chunkSize + 1), 0x17FFF, 0x18000, 0x123456, [uint32]::MaxValue) {
        [ordered]@{
            size = [uint32]$size
            up = [uint32](Invoke-Model $Ffu 'RoundUpToChunks' @([uint32]$size))
            down = [uint32](Invoke-Model $Ffu 'RoundDownToChunks' @([uint32]$size))
        }
    }
    [ordered]@{
        chunk_size = $chunkSize
        security_header = (ConvertTo-Data (Get-Member2 $Ffu 'SecurityHeader'))
        image_header = (ConvertTo-Data (Get-Member2 $Ffu 'ImageHeader'))
        store_header = (ConvertTo-Data (Get-Member2 $Ffu 'StoreHeader'))
        header_size = [uint64](Get-Member2 $Ffu 'HeaderSize')
        total_chunk_count = [uint64](Get-Member2 $Ffu 'TotalChunkCount')
        total_size = [uint64](Get-Member2 $Ffu 'TotalSize')
        uefi = (ConvertTo-Data $uefiBytes)
        boot_manager_name = [string]$bootMgrName
        boot_manager_size = $bootMgrSize
        uefi_bs_nv = (Get-PartitionRange $gpt 'UEFI_BS_NV')
        plat = (Get-PartitionRange $gpt 'PLAT')
        rounding = @($rounding)
    }
}

$RealFfus = @()
if (Test-Path -LiteralPath $Repository) {
    $RealFfus = @(Get-ChildItem -LiteralPath $Repository -Recurse -Filter '*.ffu' | Sort-Object Name)
}
$UefiPartition = $null
foreach ($file in $RealFfus) {
    $ffu = New-Model 'WPinternals.FFU' @([string]$file.FullName) -Signature @([string])
    $record = Get-ReferenceRecord $ffu
    $record.kind = 'reference'
    $record.path = $file.FullName
    Save-OracleRecord -Name "reference-$($file.BaseName.Substring(0, [Math]::Min(24, $file.BaseName.Length)))" -Data $record
    if ($null -eq $UefiPartition) { $UefiPartition = Invoke-Model $ffu 'GetPartition' @('UEFI') }
}
if ($null -eq $UefiPartition) { throw "The repository $Repository holds no FFU image; the runs of the older method need the UEFI partition of one." }

# ---------------------------------------------------------------------------
# Images and partition tables for the runs
# ---------------------------------------------------------------------------

# The 0x21 sectors of a partition table from its header on.
function New-GptSectors([object[]]$Partitions) {
    $sectors = [byte[]]::new(0x4200)
    Set-Ascii $sectors 0 'EFI PART'
    Set-U32 $sectors 0x08 0x10000
    Set-U32 $sectors 0x0C 0x5C
    Set-U64 $sectors 0x18 1
    Set-U64 $sectors 0x20 0x03A3DFFF
    Set-U64 $sectors 0x28 0x22
    Set-U64 $sectors 0x30 0x03A3DFDE
    Set-U64 $sectors 0x48 2
    Set-U32 $sectors 0x50 0x80
    Set-U32 $sectors 0x54 0x80
    $index = 0
    foreach ($partition in $Partitions) {
        $entry = 0x200 + $index * 0x80
        for ($i = 0; $i -lt 16; $i++) {
            $sectors[$entry + $i] = 0xA0 + $index
            $sectors[$entry + 0x10 + $i] = 0x10 + $index
        }
        Set-U64 $sectors ($entry + 0x20) $partition.first
        Set-U64 $sectors ($entry + 0x28) $partition.last
        [Text.Encoding]::Unicode.GetBytes([string]$partition.name).CopyTo($sectors, $entry + 0x38)
        $index++
    }
    , $sectors
}

# The first 0x4400 bytes of the disk: the sector with the MBR, then the table.
function New-DiskStart([object[]]$Partitions) {
    $start = [byte[]]::new(0x4400)
    $start[0] = 0x33
    $start[0x1FE] = 0x55
    $start[0x1FF] = 0xAA
    (New-GptSectors $Partitions).CopyTo($start, 0x200)
    , $start
}

# The answer to NOKT: a header of 8 bytes, then the start of the disk.
function New-GptAnswer([byte[]]$DiskStart) {
    $answer = [byte[]]::new(8 + $DiskStart.Length)
    Set-Ascii $answer 0 'NOKT'
    $DiskStart.CopyTo($answer, 8)
    , $answer
}

$PhonePartitions = @(
    @{ name = 'DPP'; first = 0x1000; last = 0x4FFF },
    @{ name = 'PLAT'; first = 0x5000; last = 0x50FF },
    @{ name = 'UEFI_BS_NV'; first = 0x5100; last = 0x51FF },
    @{ name = 'UEFI'; first = 0x6000; last = 0x6FFF },
    @{ name = 'Data'; first = 0x100000; last = 0x03A3DFDE }
)
$PhoneWithoutPlat = @($PhonePartitions | Where-Object name -NE 'PLAT')

# A complete FFU of chunks of 128 KiB: the partition table, then the UEFI
# partition of a real image. $HashRoom is the number of hashes for which the
# security header has room after the hashes of the image and store headers.
function New-SyntheticFfu([int]$HashRoom) {
    $uefiChunks = [int][Math]::Ceiling($UefiPartition.Length / $Chunk)
    $uefiFirst = 0x100
    $uefiLast = $uefiFirst + $uefiChunks * ($Chunk / 0x200) - 1
    $file = [IO.MemoryStream]::new()

    $catalogSize = $Chunk - 0x20 - 0x40 - $HashRoom * 0x20
    $security = [byte[]]::new($Chunk)
    Set-U32 $security 0x00 0x20
    Set-Ascii $security 0x04 'SignedImage '
    Set-U32 $security 0x10 ($Chunk / 1024)
    Set-U32 $security 0x14 0x800C
    Set-U32 $security 0x18 $catalogSize
    # The hash table the header claims: two hashes. The full flash puts new
    # hashes after it; the room left is what limits the payloads of a phase.
    Set-U32 $security 0x1C 0x80
    (New-Bytes ($Chunk - 0x20) 4321).CopyTo($security, 0x20)
    $file.Write($security, 0, $Chunk)

    $manifest = [Text.Encoding]::ASCII.GetBytes("[FullFlash]`r`nDescription = Test image`r`n")
    $image = [byte[]]::new($Chunk)
    Set-U32 $image 0x00 0x18
    Set-Ascii $image 0x04 'ImageFlash  '
    Set-U32 $image 0x10 $manifest.Length
    Set-U32 $image 0x14 ($Chunk / 1024)
    $manifest.CopyTo($image, 0x18)
    $file.Write($image, 0, $Chunk)

    $store = [byte[]]::new($Chunk)
    Set-U32 $store 0x00 0
    $store[4] = 1
    $store[8] = 2
    Set-Ascii $store 0x0C 'Nokia.TEST.P0001'
    Set-U32 $store 0xCC $Chunk
    Set-U32 $store 0xD0 2
    Set-U32 $store 0xD4 0x20
    Set-U32 $store 0xEC 1
    Set-U32 $store 0xF0 2
    $descriptors = @(@(1, 1, 0, 0), @(1, $uefiChunks, 0, 1))
    $at = 0xF8
    foreach ($descriptor in $descriptors) { foreach ($value in $descriptor) { Set-U32 $store $at $value; $at += 4 } }
    $file.Write($store, 0, $Chunk)

    $table = [byte[]]::new($Chunk)
    (New-DiskStart @(@{ name = 'UEFI'; first = $uefiFirst; last = $uefiLast })).CopyTo($table, 0)
    $file.Write($table, 0, $Chunk)
    $uefiData = [byte[]]::new($uefiChunks * $Chunk)
    $UefiPartition.CopyTo($uefiData, 0)
    $file.Write($uefiData, 0, $uefiData.Length)
    , $file.ToArray()
}

$script:FfuCounter = 0
function New-SyntheticFfuFile([int]$HashRoom) {
    $script:FfuCounter++
    $path = Join-Path $WorkDir "synthetic-$($script:FfuCounter).ffu"
    [IO.File]::WriteAllBytes($path, (New-SyntheticFfu $HashRoom))
    $path
}

# ---------------------------------------------------------------------------
# Runs against the phone in memory
# ---------------------------------------------------------------------------

# Every write of the run: the FFU commands decoded, the others by name.
function Get-Commands([string]$Path) {
    $ffu = [Collections.ArrayList]::new()
    $others = [Collections.ArrayList]::new()
    foreach ($event in [MadWizard.WinUSBNet.FakeUsb]::Transcript($Path)) {
        if ($event.Op -ne 'write') { continue }
        $data = [byte[]]$event.Data
        $name = [Text.Encoding]::ASCII.GetString($data, 0, [Math]::Min(7, $data.Length)).TrimEnd([char]0)
        if ($name -notlike 'NOKXFS*') {
            [void]$others.Add($name)
            continue
        }
        [void]$others.Add('NOKXFS')
        $subblock = Get-BeU32 $data 0x0C
        $command = [ordered]@{ protocol = ([int]$data[6] -shl 8) -bor $data[7]; progress = [int]$data[8] }
        switch ($subblock) {
            0x0B {
                $command.kind = 'header_v1'; $command.options = [int]$data[0x1C]
                $length = Get-BeU32 $data 0x18
                $command.data = ConvertTo-Data (Get-Slice $data 0x20 $length)
            }
            0x21 {
                $command.kind = 'header_v2'; $command.options = [int]$data[0x1C]
                $command.total = Get-BeU32 $data 0x18
                $command.offset = Get-BeU32 $data 0x1D
                $length = Get-BeU32 $data 0x21
                $command.data = ConvertTo-Data (Get-Slice $data 0x3C $length)
            }
            0x0C {
                $command.kind = 'payload_v1'; $command.options = [int]$data[0x18]
                $length = Get-BeU32 $data 0x14
                $command.data = ConvertTo-Data (Get-Slice $data 0x1C $length)
            }
            0x1B {
                $command.kind = 'payload_v2'; $command.options = [int]$data[0x18]
                $length = Get-BeU32 $data 0x14
                $command.data = if ($length -eq 0) { [ordered]@{ hex = '' } } else { ConvertTo-Data (Get-Slice $data 0x20 $length) }
            }
            default { $command.kind = "unknown-$subblock" }
        }
        [void]$ffu.Add($command)
    }
    @{ ffu = $ffu; others = $others }
}

# A phone, a notifier that has it in flash mode, and the device path.
function New-Phone($Settings, [object[]]$Partitions = $PhonePartitions) {
    $phone = [WpiCustomFlash.Phone]::new()
    foreach ($key in $Settings.Keys) { $phone.$key = $Settings[$key] }
    $diskStart = New-DiskStart $Partitions
    $phone.GptAnswer = New-GptAnswer $diskStart
    $path = Register-FakePhone -Phone $phone
    $notifier = [Runtime.CompilerServices.RuntimeHelpers]::GetUninitializedObject((Get-ModelType 'WPinternals.PhoneNotifierViewModel'))
    [WpiCustomFlash.Helpers]::InitNotifier($notifier)
    $phone.Notifier = $notifier
    $phone.FlashInterface = $FlashInterface
    $phone.Path = $path
    [WpiCustomFlash.Helpers]::Arrive($notifier, $FlashInterface, $path)
    @{ phone = $phone; notifier = $notifier; path = $path; disk_start = $diskStart }
}

function Get-PhoneRecord($Phone) {
    [ordered]@{
        platform_id = $Phone.PlatformId; write_buffer_size = $Phone.WriteBufferSize; emmc_size_in_sectors = $Phone.EmmcSectors
        flash_app_protocol_version_major = $Phone.FlashProtocolMajor; flash_app_protocol_version_minor = $Phone.FlashProtocolMinor
        secure_ffu_supported_protocol_mask = $Phone.Mask; security = (ConvertTo-Hex $Phone.Security)
    }
}

# Runs a task of the original to its end, or gives up after a while.
function Wait-Original($Task, [int]$Seconds = 300) {
    try {
        if (-not $Task.Wait([TimeSpan]::FromSeconds($Seconds))) { throw "The original did not finish within $Seconds s" }
    } catch [AggregateException] {
        throw $_.Exception.InnerException
    }
}

function Get-Failure($Outcome) {
    if ($Outcome.ok) { return $null }
    $Outcome.error
}

function Invoke-Run([string]$Name, [string]$Kind, $RunArgs, $Run, [scriptblock]$Body) {
    $failure = $null
    try { & $Body } catch {
        $exception = Get-RootException $_
        $failure = [ordered]@{ type = $exception.GetType().FullName; message = $exception.Message }
        $sub = $exception.GetType().GetProperty('SubMessage')
        if ($sub) { $failure.sub_message = $sub.GetValue($exception) }
    }
    $commands = Get-Commands $Run.path
    $record = [ordered]@{
        kind = $Kind; name = $Name; args = $RunArgs; phone = (Get-PhoneRecord $Run.phone)
        disk_start = (ConvertTo-Data $Run.disk_start)
        error = $failure; ffu_commands = $commands.ffu; commands = $commands.others
    }
    Save-OracleRecord -Name $Name -Data $record
    $state = if ($failure) { "throws $($failure.type): $($failure.message)" } else { 'ok' }
    Write-Host ("    {0} FFU commands, {1}" -f $commands.ffu.Count, $state)
}

# --- The newer method ------------------------------------------------------

function Invoke-V3Run([string]$Name, $PhoneSettings, [object[]]$Parts, [bool]$CheckSectorAlignment = $true, [object[]]$Partitions = $PhonePartitions) {
    $run = New-Phone $PhoneSettings $Partitions
    $made = New-Parts $Parts $Chunk
    $plat = ($Partitions | Where-Object name -EQ 'PLAT' | Select-Object -First 1)
    $runArgs = [ordered]@{
        parts = $made.records; check_sector_alignment = $CheckSectorAlignment
        plat_last_sector = if ($plat) { [uint64]$plat.last } else { $null }
        uefi_secure_boot_enabled = ($PhoneSettings["Security"] -and $PhoneSettings["Security"][6] -eq 1)
    }
    Invoke-Run $Name 'v3-run' $runArgs $run {
        Wait-Original (Invoke-Static $V3Type 'LumiaV3CustomFlash' @($run.notifier, $made.list, $CheckSectorAlignment, $null, $null, $null, $null))
    }
}

$V3Parts = @(@{ start = 0x400; layout = 'rrarrzrrrr'; tail = 0; seed = 51; text = 'Flashing the first part' })
Invoke-V3Run 'v3-run-bulk' @{ WriteBufferSize = 0x100000 } $V3Parts
Invoke-V3Run 'v3-run-one-and-a-half' @{ WriteBufferSize = 0x30000 } @(
    @{ start = 0x2000; layout = 'rrr'; tail = 0; seed = 52 },
    @{ start = 0x100; layout = 'rr'; tail = 0; seed = 53; text = 'Second' }
) -Partitions $PhoneWithoutPlat
Invoke-V3Run 'v3-run-two-and-a-half' @{ WriteBufferSize = 0x50000; PlatformId = 'Nokia.MSM8994.P6211.1.2' } @(
    @{ start = 0x5000; layout = 'rrrrrrr'; tail = 0x100; seed = 54 }
) -CheckSectorAlignment $false
Invoke-V3Run 'v3-run-no-parts' @{ WriteBufferSize = 0x100000 } @()
Invoke-V3Run 'v3-run-header-not-answered' @{ FailFfuIndex = 0; FailFfuNoAnswer = $true } $V3Parts
Invoke-V3Run 'v3-run-header-refused' @{ FailFfuIndex = 0 } $V3Parts
Invoke-V3Run 'v3-run-payload-refused' @{ WriteBufferSize = 0x40000; FailFfuIndex = 2 } $V3Parts
Invoke-V3Run 'v3-run-secure-boot' @{ Security = [byte[]](3, 1, 1, 1, 1, 0, 1, 1) } $V3Parts
Invoke-V3Run 'v3-run-protocol-1' @{ FlashProtocolMajor = 1; FlashProtocolMinor = 9 } $V3Parts
Invoke-V3Run 'v3-run-no-sync-v2' @{ Mask = 0x1B } $V3Parts
Invoke-V3Run 'v3-run-misaligned-start' @{} @(@{ start = 0x401; layout = 'r'; tail = 0; seed = 55 })
Invoke-V3Run 'v3-run-misaligned-length' @{} @(@{ start = 0x400; layout = 'r'; tail = 0x200; seed = 56 })

# --- The older method ------------------------------------------------------

$ConfigType = 'WPinternals.Config.WPinternalsConfig'
$AppConfig = (Get-ModelType 'WPinternals.App').GetField('Config', $script:UsbAll)

function Invoke-V2Run {
    param(
        [string]$Name, $PhoneSettings = @{}, [object[]]$Parts, [string]$Ffu,
        [bool]$PerformFullFlashFirst = $false, [bool]$SkipWrite = $false, [bool]$ClearFlashingStatusAtEnd = $true,
        [bool]$CheckSectorAlignment = $true, [bool]$ShowProgress = $true, [bool]$Experimental = $false, $FlashProfile = $null
    )
    $config = New-Model $ConfigType
    $AppConfig.SetValue($null, $config)
    $run = New-Phone $PhoneSettings
    if ($FlashProfile) {
        Invoke-Model $config 'SetProfile' @($run.phone.PhoneType, $run.phone.PlatformId, $run.phone.ProductCode, $run.phone.Firmware, $null,
            [uint32]$FlashProfile.fill, [uint32]$FlashProfile.header, [bool]$FlashProfile.assume, [bool]$FlashProfile.async) | Out-Null
    }
    $made = $null
    $partRecords = $null
    if ($null -ne $Parts) {
        $made = New-Parts $Parts $Chunk
        $partRecords = $made.records
    }
    $ffuModel = New-Model 'WPinternals.FFU' @([string]$Ffu) -Signature @([string])
    $reference = Get-ReferenceRecord $ffuModel
    $reference.ffu_file = if ($PerformFullFlashFirst) { ConvertTo-Data ([IO.File]::ReadAllBytes($Ffu)) } else { $null }
    $runArgs = [ordered]@{
        parts = $partRecords
        reference = $reference
        perform_full_flash_first = $PerformFullFlashFirst; skip_write = $SkipWrite; clear_flashing_status_at_end = $ClearFlashingStatusAtEnd
        check_sector_alignment = $CheckSectorAlignment; show_progress = $ShowProgress; experimental = $Experimental
        profile = $FlashProfile
        fail_gpt_sends = $run.phone.FailGptSends; no_answer_start_async = $run.phone.NoAnswerStartAsync
        fail_payload_v2_number = $run.phone.FailPayloadV2Number
    }
    Invoke-Run $Name 'v2-run' $runArgs $run {
        $list = $null
        if ($made) { $list = $made.list }
        Wait-Original (Invoke-Static $V2Type 'LumiaV2CustomFlashInternal' @(
                $run.notifier, $Ffu, $PerformFullFlashFirst, $SkipWrite, $list, $false, $ClearFlashingStatusAtEnd,
                $CheckSectorAlignment, $ShowProgress, $Experimental, $null, $null, $null, $null, $null))
    }
    $AppConfig.SetValue($null, $null)
}

$Roomy = New-SyntheticFfuFile 4000
$Cramped = New-SyntheticFfuFile 4
$V2Parts = @(
    @{ start = 0x800; layout = 'rrrrr'; tail = 0; seed = 61; text = 'First' },
    @{ start = 0x5000; layout = 'arr'; tail = 0; seed = 62 }
)

Invoke-V2Run 'v2-run-roomy' -Parts $V2Parts -Ffu $Roomy
Invoke-V2Run 'v2-run-phases' -Parts $V2Parts -Ffu $Cramped -SkipWrite $true
Invoke-V2Run 'v2-run-phases-keep-status' -Parts $V2Parts -Ffu $Cramped -ClearFlashingStatusAtEnd $false -PhoneSettings @{ WriteBufferSize = 0x100000 }
Invoke-V2Run 'v2-run-older-flash-app' -Parts $V2Parts -Ffu $Roomy -PhoneSettings @{ FlashProtocolMinor = 34 } -ShowProgress $false
Invoke-V2Run 'v2-run-search' -Parts $V2Parts -Ffu $Roomy -PhoneSettings @{ FailGptSends = 4 }
Invoke-V2Run 'v2-run-profile-fails' -Parts $V2Parts -Ffu $Roomy -PhoneSettings @{ FailGptSends = 1 } -FlashProfile @{ fill = 0x60000; header = 0x2A000; assume = $false; async = $false }
Invoke-V2Run 'v2-run-profile-works' -Parts $V2Parts -Ffu $Roomy -FlashProfile @{ fill = 0x800; header = 0x21000; assume = $false; async = $true }
Invoke-V2Run 'v2-run-init-retry' -Parts $V2Parts -Ffu $Roomy -PhoneSettings @{ NoAnswerStartAsync = 2 }
Invoke-V2Run 'v2-run-experimental' -Parts $V2Parts -Ffu $Roomy -PhoneSettings @{ FailGptSends = 1 } -Experimental $true
Invoke-V2Run 'v2-run-abort' -Parts $V2Parts -Ffu $Roomy -PhoneSettings @{ FailPayloadV2Number = 1 }
Invoke-V2Run 'v2-run-full-flash' -Parts $V2Parts -Ffu $Cramped -PerformFullFlashFirst $true -PhoneSettings @{ WriteBufferSize = 0x50000 }
Invoke-V2Run 'v2-run-no-parts' -Parts $null -Ffu $Roomy
Invoke-V2Run 'v2-run-misaligned' -Parts @(@{ start = 0x801; layout = 'r'; tail = 0; seed = 63 }) -Ffu $Roomy
if ($RealFfus.Count -gt 0) {
    Invoke-V2Run 'v2-run-real-image' -Parts $V2Parts -Ffu $RealFfus[0].FullName
}

Write-Host "  The work files are in $WorkDir"
