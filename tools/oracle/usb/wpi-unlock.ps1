<#
.SYNOPSIS
    Records whole conversations of the custom flash of the original with a
    phone in memory, for the paths the records of wpi-customflash do not
    cover: the dispatcher LumiaV2CustomFlash with its fall back from the
    newer to the older method, the restart before the older method and the
    one after the crash that keeps the flashing status, the wait for the
    restart after the older method, the partition table of a phone with a
    secure boot loader (through the boot manager), the plain sector writes
    of LumiaFlashParts for flash applications of protocol 1, and the search
    for a flashing profile.

.DESCRIPTION
    The phone is the one of wpi-customflash.ps1 with a boot manager added.
    Unlike there, the phone leaves and comes back in two steps when it
    restarts: the notifier of the original first gets the removal as the USB
    notification would bring it (LumiaNotifier_Removal), then the phone
    arrives in flash mode (InterfaceChanged, as in wpi-customflash, so the
    notifier does not ask it for its application). The phone leaves as soon
    as the original waits for it (or after 2 s), and comes back only when
    the original waits for it within 3 s.

    A record holds, as in wpi-customflash, the names of the commands the
    original sent, the FFU commands and protocol 1 writes by their hash (the
    headers in full, for the time in them), how the call ended and the
    flashing profile that was stored. tests/unlock_oracle.rs of wpi-unlock
    runs the same calls on a port of this phone and compares.

    The older method needs an FFU image. The runs use a small image made
    here with the UEFI partition of a real image of the repository, which is
    only read; the image is stored in the records.

    No real device is opened, and nothing is written outside the output
    folder: the settings of the original are redirected to the sandbox.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle'),
    [string]$Repository = (Join-Path $env:ALLUSERSPROFILE 'WPinternals\Repository')
)

. (Join-Path $PSScriptRoot '..\usb-common.ps1')

$RealSettingsDir = Join-Path $env:ALLUSERSPROFILE 'WPInternals'
Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'wpi-unlock'

$expanded = [Environment]::ExpandEnvironmentVariables('%ALLUSERSPROFILE%\WPInternals\WPInternals.config')
if ($expanded.StartsWith($RealSettingsDir, [StringComparison]::OrdinalIgnoreCase)) {
    throw "The settings of the original are not redirected: it would write $expanded"
}

$V2Type = 'WPinternals.LumiaV2UnlockBootViewModel'
$BootloaderType = 'WPinternals.LumiaUnlockBootloaderViewModel'
$FlashPartType = Get-ModelType 'WPinternals.FlashPart'
$Chunk = 0x20000

Add-Type -ReferencedAssemblies $script:UsbFake.Location, 'System.Linq.Expressions', 'System.Collections', 'System.Threading', 'System.Threading.Thread', 'System.Linq' -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Linq;
using System.Linq.Expressions;
using System.Reflection;
using System.Text;
using System.Threading;
using MadWizard.WinUSBNet;

namespace WpiUnlock
{
    public static class Helpers
    {
        const BindingFlags All = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

        static readonly Guid FlashGuid = new Guid("9e3bd5f7-9690-4fcc-8810-3e2650cd6ecc");
        static USBNotifier sender;

        public static Delegate Noop(Type type)
        {
            MethodInfo invoke = type.GetMethod("Invoke");
            ParameterExpression[] parameters = invoke.GetParameters().Select(p => Expression.Parameter(p.ParameterType)).ToArray();
            Expression body = invoke.ReturnType == typeof(void) ? (Expression)Expression.Empty() : Expression.Default(invoke.ReturnType);
            return Expression.Lambda(type, body, parameters).Compile();
        }

        // What ExitFailure got in a run: "message|sub message" each.
        public static readonly List<string> Failures = new List<string>();

        public static void Failed(string message, string subMessage)
        {
            lock (Failures) Failures.Add(message + "|" + subMessage);
        }

        // An ExitFailure that keeps what it gets in Failures.
        public static Delegate FailureRecorder(Type type)
        {
            MethodInfo invoke = type.GetMethod("Invoke");
            ParameterExpression[] parameters = invoke.GetParameters().Select(p => Expression.Parameter(p.ParameterType)).ToArray();
            Expression body = Expression.Call(typeof(Helpers).GetMethod("Failed"), parameters[0], parameters[1]);
            return Expression.Lambda(type, body, parameters).Compile();
        }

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

        static void Notify(object notifier, string handler, USBEventType type, string path)
        {
            if (sender == null) sender = new USBNotifier(FlashGuid);
            ConstructorInfo constructor = typeof(USBEvent).GetConstructors(All).First();
            object e = constructor.Invoke(new object[] { type, FlashGuid, path });
            notifier.GetType().GetMethod(handler, All).Invoke(notifier, new object[] { sender, e });
        }

        // What the notifier does when the phone arrives in flash mode. As in
        // the wpi-customflash suite, the question which application runs is
        // skipped: the phone is known to come back in flash mode.
        public static void Arrive(object notifier, object phoneInterface, string path)
        {
            MethodInfo method = notifier.GetType().GetMethod("InterfaceChanged", All);
            method.Invoke(notifier, new object[] { phoneInterface, path });
        }

        // What the notifier does when the USB notification of a phone that
        // leaves comes.
        public static void Remove(object notifier, string path)
        {
            Notify(notifier, "LumiaNotifier_Removal", USBEventType.DeviceRemoval, path);
        }

        public static bool WaitFor(Func<bool> condition, int milliseconds)
        {
            for (int waited = 0; waited < milliseconds; waited += 10)
            {
                if (condition()) return true;
                Thread.Sleep(10);
            }
            return condition();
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

        public int FailGptSends = 0;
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
            if (_mode == 'B')
            {
                answer.AddRange(new byte[] { 1, 2, 0, 2, 0, 0 });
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
            return Answer("NOKXFS", 8, 0);
        }

        // The phone leaves once the original waits for it (or after 2 s), and
        // comes back in flash mode if the original waits for it within 3 s.
        void Reboot()
        {
            _mode = 'F';
            _afterHeader = false;
            _answers.Clear();
            object notifier = Notifier;
            object flash = FlashInterface;
            string path = Path;
            Thread thread = new Thread(() =>
            {
                Helpers.WaitFor(() => Helpers.Subscribers(notifier, "DeviceRemoved") > 1 || Helpers.Subscribers(notifier, "NewDeviceArrived") > 1, 2000);
                Helpers.Remove(notifier, path);
                if (Helpers.WaitFor(() => Helpers.Subscribers(notifier, "NewDeviceArrived") > 1, 3000))
                {
                    Helpers.Arrive(notifier, flash, path);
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
                else if (text.StartsWith("NOKXFF")) answer = Answer("NOKXFF", 8, 0);
                else if (text.StartsWith("NOKXFB")) answer = Answer("NOKXFB", 8, 0);
                else if (text.StartsWith("NOKV")) answer = InfoAnswer();
                else if (text.StartsWith("NOKT")) answer = GptAnswer;
                else if (text.StartsWith("NOKD")) answer = Answer("NOKD", 8, 0);
                else if (text.StartsWith("NOKS")) { _mode = 'F'; answer = Answer("NOKS", 8, 0); }
                else if (text.StartsWith("NOKF")) answer = Answer("NOKF", 8, 0);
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

$NoopSetStatus = [WpiUnlock.Helpers]::Noop((Get-ModelType 'WPinternals.HelperClasses.SetWorkingStatus'))
$NoopUpdateStatus = [WpiUnlock.Helpers]::Noop((Get-ModelType 'WPinternals.HelperClasses.UpdateWorkingStatus'))

# ---------------------------------------------------------------------------
# Bytes, partition tables and images
# ---------------------------------------------------------------------------

function New-Bytes([int]$Length, [int]$Seed) {
    $bytes = [byte[]]::new($Length)
    [Random]::new($Seed).NextBytes($bytes)
    , $bytes
}

function Set-U32([byte[]]$Buffer, [int]$Offset, [long]$Value) { [BitConverter]::GetBytes([uint32]$Value).CopyTo($Buffer, $Offset) }
function Set-U64([byte[]]$Buffer, [int]$Offset, [long]$Value) { [BitConverter]::GetBytes([uint64]$Value).CopyTo($Buffer, $Offset) }
function Set-Ascii([byte[]]$Buffer, [int]$Offset, [string]$Text) { [Text.Encoding]::ASCII.GetBytes($Text).CopyTo($Buffer, $Offset) }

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

function New-DiskStart([object[]]$Partitions) {
    $start = [byte[]]::new(0x4400)
    $start[0] = 0x33
    $start[0x1FE] = 0x55
    $start[0x1FF] = 0xAA
    (New-GptSectors $Partitions).CopyTo($start, 0x200)
    , $start
}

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

$UefiPartition = $null
if (Test-Path -LiteralPath $Repository) {
    foreach ($file in @(Get-ChildItem -LiteralPath $Repository -Recurse -Filter '*.ffu' | Sort-Object Name)) {
        $ffu = New-Model 'WPinternals.FFU' @([string]$file.FullName) -Signature @([string])
        $UefiPartition = Invoke-Model $ffu 'GetPartition' @('UEFI')
        if ($null -ne $UefiPartition) { break }
    }
}
if ($null -eq $UefiPartition) { throw "The repository $Repository holds no FFU image; the runs of the older method need the UEFI partition of one." }

# The synthetic image of wpi-customflash.ps1: chunks of 128 KiB, the partition
# table, then the UEFI partition, with room for 4000 hashes.
function New-SyntheticFfu {
    $uefiChunks = [int][Math]::Ceiling($UefiPartition.Length / $Chunk)
    $uefiFirst = 0x100
    $uefiLast = $uefiFirst + $uefiChunks * ($Chunk / 0x200) - 1
    $file = [IO.MemoryStream]::new()
    $security = [byte[]]::new($Chunk)
    Set-U32 $security 0x00 0x20
    Set-Ascii $security 0x04 'SignedImage '
    Set-U32 $security 0x10 ($Chunk / 1024)
    Set-U32 $security 0x14 0x800C
    Set-U32 $security 0x18 ($Chunk - 0x20 - 0x40 - 4000 * 0x20)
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
    $store[4] = 1
    $store[8] = 2
    Set-Ascii $store 0x0C 'Nokia.TEST.P0001'
    Set-U32 $store 0xCC $Chunk
    Set-U32 $store 0xD0 2
    Set-U32 $store 0xD4 0x20
    Set-U32 $store 0xEC 1
    Set-U32 $store 0xF0 2
    $at = 0xF8
    foreach ($descriptor in @(@(1, 1, 0, 0), @(1, $uefiChunks, 0, 1))) { foreach ($value in $descriptor) { Set-U32 $store $at $value; $at += 4 } }
    $file.Write($store, 0, $Chunk)
    $table = [byte[]]::new($Chunk)
    (New-DiskStart @(@{ name = 'UEFI'; first = $uefiFirst; last = $uefiLast })).CopyTo($table, 0)
    $file.Write($table, 0, $Chunk)
    $uefiData = [byte[]]::new($uefiChunks * $Chunk)
    $UefiPartition.CopyTo($uefiData, 0)
    $file.Write($uefiData, 0, $uefiData.Length)
    , $file.ToArray()
}

$SandboxDir = Join-Path $env:ALLUSERSPROFILE 'wpi-unlock'
[void](New-Item -ItemType Directory -Force -Path $SandboxDir)
$FfuBytes = New-SyntheticFfu
$FfuPath = [string](Join-Path $SandboxDir 'reference.ffu')
[IO.File]::WriteAllBytes($FfuPath, $FfuBytes)

# Parts: random chunks of 128 KiB.
function New-Parts([object[]]$Specs) {
    $list = [Activator]::CreateInstance([Collections.Generic.List`1].MakeGenericType($FlashPartType))
    $records = [Collections.ArrayList]::new()
    foreach ($spec in $Specs) {
        $bytes = New-Bytes $spec.length $spec.seed
        $part = [Activator]::CreateInstance($FlashPartType, $true)
        Set-Member2 $part 'StartSector' ([uint32]$spec.start)
        Set-Member2 $part 'Stream' ([IO.MemoryStream]::new($bytes, $false))
        $list.Add($part)
        [void]$records.Add([ordered]@{ start_sector = [uint32]$spec.start; data = (ConvertTo-Payload $bytes) })
    }
    @{ list = $list; records = $records }
}

# ---------------------------------------------------------------------------
# Runs
# ---------------------------------------------------------------------------

$InterfacesType = Get-ModelType 'WPinternals.PhoneInterfaces'
$FlashInterface = [Enum]::Parse($InterfacesType, 'Lumia_Flash')
$ConfigType = 'WPinternals.Config.WPinternalsConfig'
$AppConfig = (Get-ModelType 'WPinternals.App').GetField('Config', $script:UsbAll)

function Get-BeU32([byte[]]$Buffer, [int]$Offset) { ([uint32]$Buffer[$Offset] -shl 24) -bor ([uint32]$Buffer[$Offset + 1] -shl 16) -bor ([uint32]$Buffer[$Offset + 2] -shl 8) -bor [uint32]$Buffer[$Offset + 3] }

# The commands the original sent, in order: the first 7 characters of each
# write, and for FFU commands (NOKXFS) the kind, the progress and the hash of
# the whole command. Long writes of protocol 1 (NOKF) are named only.
function Get-Commands([string]$Path) {
    $names = [Collections.ArrayList]::new()
    $ffu = [Collections.ArrayList]::new()
    foreach ($event in [MadWizard.WinUSBNet.FakeUsb]::Transcript($Path)) {
        if ($event.Op -ne 'write') { continue }
        $data = [byte[]]$event.Data
        $name = [Text.Encoding]::ASCII.GetString($data, 0, [Math]::Min(7, $data.Length)).TrimEnd([char]0)
        if ($name -like 'NOKXFS*') { $name = 'NOKXFS' }
        if ($name -like 'NOKF*') { $name = 'NOKF' }
        [void]$names.Add($name)
        if ($name -eq 'NOKXFS' -or $name -eq 'NOKF') {
            $subblock = if ($data.Length -ge 0x10) { Get-BeU32 $data 0x0C } else { 0 }
            $command = [ordered]@{ name = $name; subblock = $subblock; progress = [int]$data[8]; len = $data.Length; sha256 = (Get-Sha256 $data) }
            # A header of the newer method holds the time of the run; the test needs it to build the same one.
            if ($name -eq 'NOKXFS' -and ($subblock -eq 0x0B -or $subblock -eq 0x21)) { $command.data = ConvertTo-Payload $data }
            [void]$ffu.Add($command)
        }
    }
    @{ names = $names; ffu = $ffu }
}

function New-Phone($Settings = @{}, [object[]]$Partitions = $PhonePartitions) {
    $phone = [WpiUnlock.Phone]::new()
    foreach ($key in $Settings.Keys) { $phone.$key = $Settings[$key] }
    $phone.GptAnswer = New-GptAnswer (New-DiskStart $Partitions)
    $path = Register-FakePhone -Phone $phone
    $notifier = [Runtime.CompilerServices.RuntimeHelpers]::GetUninitializedObject((Get-ModelType 'WPinternals.PhoneNotifierViewModel'))
    [WpiUnlock.Helpers]::InitNotifier($notifier)
    $phone.Notifier = $notifier
    $phone.FlashInterface = $FlashInterface
    $phone.Path = $path
    [WpiUnlock.Helpers]::Arrive($notifier, $FlashInterface, $path)
    @{ phone = $phone; notifier = $notifier; path = $path }
}

function New-Config($Profile = $null, $Phone = $null) {
    $config = New-Model $ConfigType
    $AppConfig.SetValue($null, $config)
    if ($Profile) {
        Invoke-Model $config 'SetProfile' @($Phone.PhoneType, $Phone.PlatformId, $Phone.ProductCode, $Phone.Firmware, $null,
            [uint32]$Profile.fill, [uint32]$Profile.header, [bool]$Profile.assume, [bool]$Profile.async) | Out-Null
    }
    $config
}

function Wait-Original($Task, [int]$Seconds = 300) {
    try {
        if (-not $Task.Wait([TimeSpan]::FromSeconds($Seconds))) { throw "The original did not finish within $Seconds s" }
    } catch [AggregateException] {
        throw $_.Exception.InnerException
    }
}

# Runs one call of the original and writes what it sent, how it ended and the
# flashing profile it stored.
function Invoke-Run([string]$Name, [string]$Call, $RunArgs, $Run, $Config, [scriptblock]$Body) {
    $failure = $null
    $result = $null
    try { $result = & $Body } catch {
        $exception = Get-RootException $_
        $failure = [ordered]@{ type = $exception.GetType().FullName; message = $exception.Message }
    }
    # Let a phone that restarts at the end leave, so that its last commands are in the record.
    Start-Sleep -Milliseconds 2500
    $commands = Get-Commands $Run.path
    $profile = $null
    if ($Config) {
        # The stored list, not GetProfile: that one also finds the profiles that come with the app.
        $list = Get-Member2 $Config 'FlashProfiles'
        if ($list.Count -gt 0) {
            $stored = $list[$list.Count - 1]
            $profile = [ordered]@{
                fill = [uint32](Get-Member2 $stored 'FillSize'); header = [uint32](Get-Member2 $stored 'HeaderSize')
                assume = [bool](Get-Member2 $stored 'AssumeImageHeaderFallsInGap'); async = [bool](Get-Member2 $stored 'AllocateAsyncBuffersOnPhone')
            }
        }
    }
    $record = [ordered]@{
        kind = 'wpi-unlock'; name = $Name; call = $Call; args = $RunArgs
        error = $failure; result = $result; commands = $commands.names; ffu_commands = $commands.ffu; profile = $profile
    }
    Save-OracleRecord -Name $Name -Data $record
    $state = if ($failure) { "throws $($failure.type): $($failure.message)" } else { 'ok' }
    Write-Host ("    {0} commands, {1}" -f $commands.names.Count, $state)
}

$FfuRecord = ConvertTo-Payload $FfuBytes

# --- The dispatcher --------------------------------------------------------

function Invoke-Dispatch([string]$Name, $PhoneSettings, [object[]]$Parts, [bool]$DoResetFirst = $true, [bool]$Clear = $true, $Profile = $null) {
    $run = New-Phone $PhoneSettings
    $config = New-Config $Profile $run.phone
    $made = New-Parts $Parts
    $runArgs = [ordered]@{ phone = $PhoneSettings; ffu = $FfuRecord; parts = $made.records; do_reset_first = $DoResetFirst; clear_flashing_status_at_end = $Clear; profile = $Profile }
    Invoke-Run $Name 'custom_flash' $runArgs $run $config {
        Wait-Original (Invoke-Static $V2Type 'LumiaV2CustomFlash' @(
                $run.notifier, $FfuPath, $false, $false, $made.list, $DoResetFirst, $Clear, $true, $true, $false,
                $null, $null, $null, $null, $null)) | Out-Null
        $null
    }
    $AppConfig.SetValue($null, $null)
}

$TwoChunks = @(@{ start = 0x800; length = 2 * $Chunk; seed = 71 })
$Profile = @{ fill = 0x800; header = 0x21000; assume = $false; async = $true }
Invoke-Dispatch 'dispatch-newer' @{} @(@{ start = 0x400; length = 3 * $Chunk; seed = 72 })
Invoke-Dispatch 'dispatch-fallback' @{ FailFfuIndex = 0; FailFfuNoAnswer = $true } $TwoChunks -Profile $Profile
Invoke-Dispatch 'dispatch-keep-status' @{ FlashProtocolMinor = 34 } $TwoChunks -Clear $false -Profile $Profile
Invoke-Dispatch 'dispatch-older-no-reset' @{ FlashProtocolMinor = 34 } $TwoChunks -DoResetFirst $false -Profile $Profile
Invoke-Dispatch 'dispatch-search' @{ FlashProtocolMinor = 34; FailGptSends = 2 } $TwoChunks

# --- The partition table of a phone with a secure boot loader -------------

$settings = @{ Security = [byte[]](3, 1, 1, 1, 0, 0, 0, 1) }
$run = New-Phone $settings
Invoke-Run 'gpt-chunk-secure' 'gpt_chunk' ([ordered]@{ phone = $settings; size = $Chunk }) $run $null {
    $task = Invoke-Static $BootloaderType 'GetGptChunkFromFlashOrBootMgr' @($run.notifier, [uint32]$Chunk)
    Wait-Original $task 60
    Get-Sha256 $task.Result
}

# --- Flash applications of protocol 1 -------------------------------------

$settings = @{ FlashProtocolMajor = 1; FlashProtocolMinor = 9 }
$run = New-Phone $settings
$made = New-Parts @(@{ start = 0x1000; length = 0x300000; seed = 73 }, @{ start = 0x9000; length = 0x4000; seed = 74 })
Invoke-Run 'flash-parts-v1' 'flash_parts' ([ordered]@{ phone = $settings; parts = $made.records }) $run $null {
    Wait-Original (Invoke-Static $BootloaderType 'LumiaFlashParts' @(
            $run.notifier, $null, $false, $false, $made.list, $true, $true, $true, $true, $false,
            $NoopSetStatus, $NoopUpdateStatus, $null, $null, $null))
    $null
}

# --- The search for a flashing profile --------------------------------------

$settings = @{ FlashProtocolMinor = 34 }
$run = New-Phone $settings
$config = New-Config $Profile $run.phone
Invoke-Run 'find-profile-present' 'find_flashing_profile' ([ordered]@{ phone = $settings; do_reset_first = $true; ffu = $null; profile = $Profile }) $run $config {
    Wait-Original (Invoke-Static $V2Type 'LumiaV2FindFlashingProfile' @($run.notifier, $null, $true, $false, $null, $null, $null, $null))
    $null
}
$AppConfig.SetValue($null, $null)

$settings = @{ FlashProtocolMinor = 34; FailGptSends = 1 }
$run = New-Phone $settings
$config = New-Config
Invoke-Run 'find-profile-no-restart' 'find_flashing_profile' ([ordered]@{ phone = $settings; do_reset_first = $false; ffu = $FfuRecord; profile = $null }) $run $config {
    Wait-Original (Invoke-Static $V2Type 'LumiaV2FindFlashingProfile' @($run.notifier, $FfuPath, $false, $false, $null, $null, $null, $null))
    $null
}
$AppConfig.SetValue($null, $null)

# --- Custom ROMs: LumiaV2FlashArchive and LumiaV2FlashPartitions ------------
#
# Both read the partition table, change it where the images need it, and
# write it with the images through LumiaV2CustomFlash, on a phone of the
# newer method. The runs keep away from what takes new GUIDs (the
# IS_UNLOCKED marker, a Partitions.xml that names partitions) and from the
# NV variables, so that every byte written is known beforehand. The record
# holds what ExitFailure got as the result: both return through it when
# they refuse.

Add-Type -AssemblyName System.IO.Compression
$ExitFailureType = Get-ModelType 'WPinternals.HelperClasses.ExitFailure'

# The original keeps the phones on which the newer method failed in a static
# set for as long as the process runs; dispatch-fallback put the phone of the
# suite there. Each run here starts without it, as the port does.
$NewerFailedFor = (Get-ModelType $V2Type).GetField('NewerFlashMethodFailedFor', $script:UsbAll).GetValue($null)
function Reset-NewerMethod { $NewerFailedFor.Clear() }

# A ZIP archive of images (random bytes) that are stored, not compressed.
function New-RomArchive([object[]]$Entries) {
    $stream = [IO.MemoryStream]::new()
    $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create, $true)
    foreach ($spec in $Entries) {
        $entry = $zip.CreateEntry($spec.name, [IO.Compression.CompressionLevel]::NoCompression)
        [byte[]]$bytes = New-Bytes $spec.length $spec.seed
        $writer = $entry.Open()
        $writer.Write($bytes, 0, $bytes.Length)
        $writer.Dispose()
    }
    $zip.Dispose()
    , $stream.ToArray()
}

function Get-Failures {
    $failures = [Collections.ArrayList]::new()
    foreach ($failure in [WpiUnlock.Helpers]::Failures) { [void]$failures.Add($failure) }
    , $failures
}

function ConvertTo-PartitionRecord([object[]]$Partitions) {
    , @($Partitions | ForEach-Object { [ordered]@{ name = $_.name; first = $_.first; last = $_.last } })
}

function Invoke-Archive([string]$Name, [object[]]$Entries, [object[]]$Partitions = $PhonePartitions) {
    [byte[]]$archive = New-RomArchive $Entries
    $path = [string](Join-Path $SandboxDir "$Name.zip")
    [IO.File]::WriteAllBytes($path, $archive)
    $run = New-Phone @{} $Partitions
    $config = New-Config
    [WpiUnlock.Helpers]::Failures.Clear()
    Reset-NewerMethod
    $runArgs = [ordered]@{ phone = @{}; partitions = (ConvertTo-PartitionRecord $Partitions); archive = (ConvertTo-Payload $archive) }
    Invoke-Run $Name 'flash_archive' $runArgs $run $config {
        Wait-Original (Invoke-Static $V2Type 'LumiaV2FlashArchive' @(
                $run.notifier, $path, $null, $null, $null, [WpiUnlock.Helpers]::FailureRecorder($ExitFailureType)))
        Get-Failures
    }
    $AppConfig.SetValue($null, $null)
}

$OsPartitions = @(
    @{ name = 'DPP'; first = 0x1000; last = 0x4FFF },
    @{ name = 'PLAT'; first = 0x5000; last = 0x50FF },
    @{ name = 'UEFI_BS_NV'; first = 0x5100; last = 0x51FF },
    @{ name = 'UEFI'; first = 0x6000; last = 0x6FFF },
    @{ name = 'EFIESP'; first = 0x8000; last = 0x80FF },
    @{ name = 'MainOS'; first = 0x10000; last = 0x100FF },
    @{ name = 'Data'; first = 0x10100; last = 0x03A3DFDE }
)

# PLAT keeps its length, UEFI shrinks to its image.
Invoke-Archive 'flash-archive-resize' @(
    @{ name = 'PLAT.bin'; length = $Chunk; seed = 81 },
    @{ name = 'UEFI.img'; length = 2 * $Chunk; seed = 82 },
    @{ name = 'NOTAPARTITION.bin'; length = 0x200; seed = 83 })
# Data, at the end of the disk, moves behind the other partitions with the length of its image.
Invoke-Archive 'flash-archive-data-moves' @(@{ name = 'Data.bin'; length = $Chunk; seed = 84 })
# MainOS and Data, both at the end, move one after the other.
Invoke-Archive 'flash-archive-os-moves' @(
    @{ name = 'MainOS.bin'; length = 2 * $Chunk; seed = 85 },
    @{ name = 'Data.bin'; length = $Chunk; seed = 86 }) $OsPartitions
# Refused: PLAT does not fit before UEFI_BS_NV.
Invoke-Archive 'flash-archive-too-big' @(@{ name = 'PLAT.bin'; length = 2 * $Chunk; seed = 87 })
# Refused: no image is for a partition of the phone.
Invoke-Archive 'flash-archive-nothing' @(@{ name = 'Unknown.bin'; length = $Chunk; seed = 88 })

function Invoke-Partitions([string]$Name, [hashtable]$Images) {
    $run = New-Phone @{} $OsPartitions
    $config = New-Config
    [WpiUnlock.Helpers]::Failures.Clear()
    Reset-NewerMethod
    $paths = @{}
    $runArgs = [ordered]@{ phone = @{}; partitions = (ConvertTo-PartitionRecord $OsPartitions) }
    foreach ($key in @('efiesp', 'main_os', 'data')) {
        $paths[$key] = $null
        if ($Images.ContainsKey($key)) {
            [byte[]]$bytes = New-Bytes $Images[$key].length $Images[$key].seed
            $paths[$key] = [string](Join-Path $SandboxDir "$Name-$key.bin")
            [IO.File]::WriteAllBytes($paths[$key], $bytes)
            $runArgs[$key] = ConvertTo-Payload $bytes
        }
    }
    Invoke-Run $Name 'flash_partitions' $runArgs $run $config {
        Wait-Original (Invoke-Static $V2Type 'LumiaV2FlashPartitions' @(
                $run.notifier, $paths.efiesp, $paths.main_os, $paths.data, $null, $null, $null,
                [WpiUnlock.Helpers]::FailureRecorder($ExitFailureType)))
        Get-Failures
    }
    $AppConfig.SetValue($null, $null)
}

# MainOS grows; Data moves behind it.
Invoke-Partitions 'flash-partitions-os-grows' @{ main_os = @{ length = 2 * $Chunk; seed = 91 }; data = @{ length = $Chunk; seed = 92 } }
# EFIESP alone, locked as the phone is: the partition table stays.
Invoke-Partitions 'flash-partitions-efiesp' @{ efiesp = @{ length = $Chunk; seed = 93 } }
# Refused: MainOS alone may not grow.
Invoke-Partitions 'flash-partitions-main-os-too-big' @{ main_os = @{ length = 2 * $Chunk; seed = 94 } }
