<#
.SYNOPSIS
    Records how the original code talks to the UEFI applications of a Lumia
    (boot manager, flash application, phone info application).

.DESCRIPTION
    A scenario is a list of steps on one model object of the original, so that
    what the original remembers between calls is part of the record. The "call"
    of a scenario names the model class:

        uefi       NokiaUEFIModel             (what the three have in common)
        bootmgr    LumiaBootManagerAppModel
        flash      LumiaFlashAppModel
        phoneinfo  LumiaPhoneInfoAppModel
        progress   ProgressUpdater            (no phone involved)

    "args.steps" holds the steps: an "op" and its arguments. Data of more than
    4096 bytes is a blob. The result is a list with one outcome for every step:

        ok                 whether the original returned
        value              what it returned
        error              type, message and sub_message of what it threw
        last_op            the last thing that happened on the bus in this step
        written            the number of bytes that were written to the phone in this step
        comm_failed        LastCommunicationFailed of the model after the step
        interface_changed  the interfaces that the model announced in this step

    The original swallows many failures. "last_op" tells a failure after a
    read that timed out from one after an answer that made no sense.

    A step with "port_differs" is one that the port does differently on purpose;
    the text says what the original does there. The tests do not repeat such a
    step on the wire.

    Images are written to the sandbox folder of the output, never next to real
    firmware. Three scenarios use the partition table and the headers of an FFU image from
    the repository of the tool when there is one; no payload of it is sent.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle')
)

. (Join-Path $PSScriptRoot '..\usb-common.ps1')
Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'lumia-flashapp'

$Models = @{
    uefi      = 'WPinternals.Models.Lumia.UEFI.NokiaUEFIModel'
    bootmgr   = 'WPinternals.Models.UEFIApps.BootMgr.LumiaBootManagerAppModel'
    flash     = 'WPinternals.Models.UEFIApps.Flash.LumiaFlashAppModel'
    phoneinfo = 'WPinternals.Models.UEFIApps.PhoneInfo.LumiaPhoneInfoAppModel'
}
$GptType = Get-ModelType 'WPinternals.GPT'
$UpdaterType = Get-ModelType 'WPinternals.HelperClasses.ProgressUpdater'
$LogType = Get-ModelType 'WPinternals.HelperClasses.LogType'
$CallbackType = [Action[int, Nullable[TimeSpan]]]

# Files that the original wants as a path go here.
$WorkDir = Join-Path $env:ALLUSERSPROFILE 'lumia-flashapp'
[void](New-Item -ItemType Directory -Force -Path $WorkDir)
$LogPath = Join-Path $env:ALLUSERSPROFILE 'WPInternals\WPInternals.log'

# ---------------------------------------------------------------------------
# Bytes
# ---------------------------------------------------------------------------

function Hx([string]$Text) { ConvertTo-Hex ([Text.Encoding]::ASCII.GetBytes($Text)) }
function U8([int]$Value) { '{0:X2}' -f $Value }
function Be16([int]$Value) { '{0:X4}' -f $Value }
function Be32([long]$Value) { '{0:X8}' -f $Value }

# Bytes without a pattern that repeats, the same on every run.
function New-Bytes([int]$Length, [int]$Seed) {
    $bytes = [byte[]]::new($Length)
    [Random]::new($Seed).NextBytes($bytes)
    , $bytes
}

function Set-U32([byte[]]$Buffer, [int]$Offset, [long]$Value) { [BitConverter]::GetBytes([uint32]$Value).CopyTo($Buffer, $Offset) }
function Set-U64([byte[]]$Buffer, [int]$Offset, [long]$Value) { [BitConverter]::GetBytes([uint64]$Value).CopyTo($Buffer, $Offset) }
function Set-Ascii([byte[]]$Buffer, [int]$Offset, [string]$Text) { [Text.Encoding]::ASCII.GetBytes($Text).CopyTo($Buffer, $Offset) }

# ---------------------------------------------------------------------------
# Answers of the phone, as hex strings
# ---------------------------------------------------------------------------

$NOKU = Hx 'NOKU'

# An answer of eight bytes without an error code.
function Ok([string]$Signature) { (Hx $Signature).PadRight(16, '0') }

# An answer of eight bytes with an error code in bytes 6 and 7.
function Code([string]$Signature, [int]$Code) { (Hx $Signature).PadRight(12, '0').Substring(0, 12) + (Be16 $Code) }

function Block([int]$Id, [string]$Payload) { (U8 $Id) + (Be16 ($Payload.Length / 2)) + $Payload }

# The answer to NOKV: application, protocol version, application version, blocks.
function Info-Answer([int]$App, [int[]]$Versions, [string[]]$Blocks = @()) {
    (Hx 'NOKV') + '00' + (U8 $App) + (($Versions | ForEach-Object { U8 $_ }) -join '') + (U8 $Blocks.Count) + ($Blocks -join '')
}

$LockedSecurity = '0301010100000101'    # secure boot, secure FFU, no JTAG, no RDC, not authenticated
$UnlockedSecurity = '0301010101000101'  # the same with an RDC
$OpenSecurity = '0300000000000000'      # an engineering phone

function Flash-Info {
    param(
        [int]$Mask = 0x1F, [long]$WriteBuffer = 0x100000, [int]$Mmos = 1, [string]$Security = $UnlockedSecurity,
        [int[]]$Versions = @(2, 0, 2, 27), [int]$App = 2
    )
    Info-Answer $App $Versions @(
        (Block 0x01 (Be32 0x240000)),
        (Block 0x02 (Be32 $WriteBuffer)),
        (Block 0x03 (Be32 0x03A3E000)),
        (Block 0x04 (Be32 0x00ECE000)),
        (Block 0x05 ((Hx 'Nokia.MSM8226.P6036') + '00000020')),
        (Block 0x0D '0001'),
        (Block 0x0F $Security),
        (Block 0x10 ('01' + (Be16 $Mask))),
        (Block 0x1F (U8 $Mmos)),
        (Block 0x20 '01DEADBEEF'),
        (Block 0x77 'CAFE')
    )
}

# The answer to NOKXFR: the length of the value is at 0x10, the value follows.
function Param-Answer([string]$Value) { (Hx 'NOKXFR') + ('00' * 10) + (U8 ($Value.Length / 2)) + $Value }

# Security status (parameter SS) of a phone with an unlocked or a locked boot loader.
$SsUnlocked = Param-Answer '0001010001000101'
$SsLocked = Param-Answer '0001010000000101'
$SsAuthenticated = Param-Answer '0101010100010101'
$SsNoSecureFfu = Param-Answer '0000000000000000'

# The 0x21 sectors of a partition table from its header on. The checksums are
# left at zero: the original does not check them when it reads a table.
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

# The answer to NOKT: a header of 8 bytes, the sector with the MBR, the table.
function Gpt-Answer([byte[]]$Sectors, [int]$Code = 0, [int]$Tail = 0) {
    $answer = [byte[]]::new(0x208 + $Sectors.Length + $Tail)
    Set-Ascii $answer 0 'NOKT'
    $answer[6] = ($Code -shr 8) -band 0xFF
    $answer[7] = $Code -band 0xFF
    $answer[8] = 0x33
    $answer[0x206] = 0x55
    $answer[0x207] = 0xAA
    $Sectors.CopyTo($answer, 0x208)
    ConvertTo-Hex $answer
}

$Partitions = @(
    @{ name = 'DPP'; first = 0x800; last = 0x47FF },
    @{ name = 'MODEM_FSG'; first = 0x4800; last = 0x53FF },
    @{ name = 'SSD'; first = 0x5400; last = 0x540F },
    @{ name = 'SBL1'; first = 0x6000; last = 0x60FF },
    @{ name = 'UEFI'; first = 0x8000; last = 0xAFFF },
    @{ name = 'TINY'; first = 0xB000; last = 0xB000 },
    @{ name = 'Data'; first = 0x100000; last = 0x03A3DFDE }
)
$GptSectors = New-GptSectors $Partitions
$GptAnswer = Gpt-Answer $GptSectors

# A small but complete FFU image with chunks of 16 KiB: three chunks of
# headers, two chunks with the partition table and $DataChunks chunks of data.
function New-SyntheticFfu([int]$DataChunks) {
    $chunk = 0x4000
    $file = [IO.MemoryStream]::new()
    $writePadded = {
        param([byte[]]$Data)
        $file.Write($Data, 0, $Data.Length)
        $rest = $Data.Length % $chunk
        if ($rest -ne 0) { $file.Write([byte[]]::new($chunk - $rest), 0, $chunk - $rest) }
    }

    $payloadChunks = 2 + $DataChunks
    # One hash for every chunk after the security header. The original does not
    # check them when it opens or sends an image, so they stay zero.
    $hashTableSize = (2 + $payloadChunks) * 32
    $security = [byte[]]::new(32 + $hashTableSize)
    Set-U32 $security 0x00 32
    Set-Ascii $security 0x04 'SignedImage '
    Set-U32 $security 0x10 ($chunk / 1024)
    Set-U32 $security 0x14 0x800C
    Set-U32 $security 0x1C $hashTableSize
    & $writePadded $security

    $manifest = [Text.Encoding]::ASCII.GetBytes("[FullFlash]`r`nDescription = Test image`r`n")
    $image = [byte[]]::new(24 + $manifest.Length)
    Set-U32 $image 0x00 24
    Set-Ascii $image 0x04 'ImageFlash  '
    Set-U32 $image 0x10 $manifest.Length
    Set-U32 $image 0x14 ($chunk / 1024)
    $manifest.CopyTo($image, 24)
    & $writePadded $image

    # Two write descriptors: the table at chunk 0 of the disk, the data at chunk 2.
    $blocks = @(, @(0, 2))
    if ($DataChunks -gt 0) { $blocks += , @(2, $DataChunks) }
    $store = [byte[]]::new(248 + 16 * $blocks.Count)
    $store[4] = 1
    Set-Ascii $store 0x0C 'Nokia.MSM8226.P6036'
    Set-U32 $store 204 $chunk
    Set-U32 $store 208 $blocks.Count
    Set-U32 $store 212 (16 * $blocks.Count)
    for ($i = 0; $i -lt $blocks.Count; $i++) {
        $at = 248 + 16 * $i
        Set-U32 $store $at 1
        Set-U32 $store ($at + 4) $blocks[$i][1]
        Set-U32 $store ($at + 8) 0
        Set-U32 $store ($at + 12) $blocks[$i][0]
    }
    & $writePadded $store

    $table = [byte[]]::new(2 * $chunk)
    $table[0x1FE] = 0x55
    $table[0x1FF] = 0xAA
    (New-GptSectors @(@{ name = 'DATA'; first = 0x40; last = 0x40 + 0x20 * $DataChunks })).CopyTo($table, 0x200)
    $file.Write($table, 0, $table.Length)
    if ($DataChunks -gt 0) {
        $data = New-Bytes ($DataChunks * $chunk) 4242
        $file.Write($data, 0, $data.Length)
    }
    , $file.ToArray()
}

# ---------------------------------------------------------------------------
# What the original hands back, as JSON data
# ---------------------------------------------------------------------------

# Every field of an information object. Bytes become hex, the state its name,
# other enums their number.
function ConvertTo-FieldRecord($Object) {
    if ($null -eq $Object) { return $null }
    $record = [ordered]@{}
    foreach ($field in $Object.GetType().GetFields([Reflection.BindingFlags]'Instance,Public,NonPublic')) {
        $value = $field.GetValue($Object)
        if ($null -eq $value) { $record[$field.Name] = $null }
        elseif ($value -is [byte[]]) { $record[$field.Name] = ConvertTo-Hex $value }
        elseif ($value -is [Enum]) { $record[$field.Name] = if ($field.Name -eq 'State') { "$value" } else { [int]$value } }
        else { $record[$field.Name] = $value }
    }
    $record
}

function ConvertTo-GptRecord($Gpt) {
    $buffer = [byte[]](Get-Member2 $Gpt 'GPTBuffer')
    $partitions = foreach ($partition in (Get-Member2 $Gpt 'Partitions')) {
        [ordered]@{
            name  = [string](Get-Member2 $partition 'Name')
            first = [uint64](Get-Member2 $partition 'FirstSector')
            last  = [uint64](Get-Member2 $partition 'LastSector')
        }
    }
    [ordered]@{ len = $buffer.Length; sha256 = Get-Sha256 $buffer; partitions = @($partitions) }
}

function ConvertTo-BytesRecord([byte[]]$Bytes) {
    if ($null -eq $Bytes) { return $null }
    [ordered]@{ len = $Bytes.Length; sha256 = Get-Sha256 $Bytes }
}

function New-Updater($Total) {
    if ($null -eq $Total) { return $null }
    $callback = [Action[int, Nullable[TimeSpan]]] { param($percentage, $remaining) }
    New-Model 'WPinternals.HelperClasses.ProgressUpdater' @([uint64]$Total, $callback)
}

function Get-UpdaterRecord($Updater) {
    if ($null -eq $Updater) { return $null }
    [ordered]@{
        progress   = [uint64](Get-Member2 $Updater 'Progress')
        percentage = [int](Get-Member2 $Updater 'ProgressPercentage')
    }
}

function New-WorkFile([string]$Name, [byte[]]$Bytes) {
    $path = [IO.Path]::Combine($WorkDir, $Name)
    [IO.File]::WriteAllBytes($path, $Bytes)
    $path
}

function New-Ffu([byte[]]$Bytes) {
    $source = [Func[IO.Stream]] { [IO.MemoryStream]::new($Bytes, $false) }.GetNewClosure()
    New-Model 'WPinternals.FFU' @('synthetic.ffu', $source) -Signature @([string], [Func[IO.Stream]])
}

# The lines that an information object writes to the log file or the console.
function Get-LogLines($Info, [string]$Audience) {
    if ($Audience -eq 'file') {
        # Make sure that the log exists before its length is taken.
        [void](Invoke-Static 'WPinternals.HelperClasses.LogFile' 'Log' @('marker', [Enum]::Parse($LogType, 'FileOnly')))
        $stream = [IO.FileStream]::new($LogPath, 'Open', 'Read', 'ReadWrite')
        try {
            $before = $stream.Length
            [void](Invoke-Model $Info 'Log' @([Enum]::Parse($LogType, 'FileOnly')))
            [void]$stream.Seek($before, 'Begin')
            $reader = [IO.StreamReader]::new($stream)
            $text = $reader.ReadToEnd()
        } finally {
            $stream.Dispose()
        }
        # Every line starts with a time stamp of 23 characters, a colon and a blank.
        $lines = $text -split "`r`n" | Where-Object { $_ -ne '' } | ForEach-Object { $_.Substring(25) }
        return [ordered]@{ lines = @($lines) }
    }
    $visible = (Get-ModelType 'WPinternals.CommandLine').GetField('IsConsoleVisible', [Reflection.BindingFlags]'Static,Public,NonPublic')
    $console = [Console]::Out
    $writer = [IO.StringWriter]::new()
    $visible.SetValue($null, $true)
    [Console]::SetOut($writer)
    try {
        [void](Invoke-Model $Info 'Log' @([Enum]::Parse($LogType, 'ConsoleOnly')))
    } finally {
        [Console]::SetOut($console)
        $visible.SetValue($null, $false)
    }
    $lines = $writer.ToString() -split "`r`n" | Where-Object { $_ -ne '' }
    [ordered]@{ lines = @($lines) }
}

# ---------------------------------------------------------------------------
# Steps
# ---------------------------------------------------------------------------

# Records which interface a model announces: the original raises an event when
# an application hands over to another one on the same connection.
$script:InterfaceEvents = [Collections.Generic.List[string]]::new()
$interfaceSink = [Action[object, string]] { param($which, $where) $script:InterfaceEvents.Add("$which") }
$handlerType = Get-ModelType 'WPinternals.Models.Lumia.UEFI.InterfaceChangedHandler'
$whichParameter = [Linq.Expressions.Expression]::Parameter((Get-ModelType 'WPinternals.PhoneInterfaces'), 'which')
$whereParameter = [Linq.Expressions.Expression]::Parameter([string], 'where')
# The delegate type is internal, so the handler is built as an expression tree.
$InterfaceHandler = [Linq.Expressions.Expression]::Lambda(
    $handlerType,
    [Linq.Expressions.Expression]::Invoke(
        [Linq.Expressions.Expression]::Constant($interfaceSink),
        [Linq.Expressions.Expression[]]@([Linq.Expressions.Expression]::Convert($whichParameter, [object]), $whereParameter)),
    [Linq.Expressions.ParameterExpression[]]@($whichParameter, $whereParameter)).Compile()
$InterfaceEvent = (Get-ModelType $Models.uefi).GetEvent('InterfaceChanged', [Reflection.BindingFlags]'Instance,Public,NonPublic')

function Get-InfoObject($Model, [string]$Kind) {
    switch ($Kind) {
        'bootmgr' { Get-Member2 $Model 'BootManagerInfo' }
        'flash' { Get-Member2 $Model 'FlashAppInfo' }
        'phoneinfo' { Get-Member2 $Model 'PhoneInfoAppInfo' }
        default { Get-Member2 $Model 'CommonInfo' }
    }
}

function Get-KeyType($Model, $Value) {
    $method = Find-Method $Model.GetType() 'ProvisionSecureBootKeys' $null 1
    [Enum]::ToObject($method.GetParameters()[0].ParameterType, [int]$Value)
}

# Makes the call of the original that a step stands for.
function Invoke-Op($Model, [string]$Kind, $Step) {
    switch ($Step.op) {
        # What all three applications have in common.
        'get_flash_app_type' { return [int](Invoke-Model $Model 'GetFlashAppType') }
        'read_phone_info_common' { return ConvertTo-FieldRecord (Invoke-Model $Model 'ReadPhoneInfoCommon') }
        'disable_reboot_timeout' { [void](Invoke-Model $Model 'DisableRebootTimeOut'); return $null }
        'hello' { [void](Invoke-Model $Model 'Hello'); return $null }
        'switch_to_flash_app' { [void](Invoke-Model $Model 'SwitchToFlashAppContext'); return $null }
        'switch_to_phone_info_app' { [void](Invoke-Model $Model 'SwitchToPhoneInfoAppContext'); return $null }
        'switch_to_boot_manager' { [void](Invoke-Model $Model 'SwitchToBootManagerContext' @($true)); return $null }
        'switch_to_mmos' { [void](Invoke-Model $Model 'SwitchToMmosContext'); return $null }
        'switch_to_normal_mode' { [void](Invoke-Model $Model 'SwitchToNormalModeContext'); return $null }
        'switch_to_mass_storage_mode' { [void](Invoke-Model $Model 'SwitchToMassStorageModeContext'); return $null }
        'switch_to_reset' { [void](Invoke-Model $Model 'SwitchToResetContext'); return $null }
        'switch_to_emergency_mode' { [void](Invoke-Model $Model 'SwitchToEmergencyMode'); return $null }
        'send_switch_command' { [void](Invoke-Model $Model 'SendCommonExtendedSwitchToCommand' @([char]$Step.mode)); return $null }
        'set_transfer_timeout' { [void](Invoke-Model $Model 'SetTransferTimeout' @([int]$Step.ms)); return $null }
        'set_transfer_timeouts' { [void](Invoke-Model $Model 'SetTransferTimeout' @([int]$Step.read_ms, [int]$Step.write_ms)); return $null }
        'reset_device' { [void](Invoke-Model $Model 'ResetDevice'); return $null }
        'execute' { return ConvertTo-Hex (Invoke-Model $Model 'ExecuteRawMethod' @(, [byte[]]$Step.request)) }
        'send' { [void](Invoke-Model $Model 'ExecuteRawVoidMethod' @(, [byte[]]$Step.request)); return $null }
        'common_log' { return Get-LogLines (Get-Member2 $Model 'CommonInfo') $Step.audience }

        # Information of one application.
        'read_phone_info' {
            if ($Kind -eq 'bootmgr') { return ConvertTo-FieldRecord (Invoke-Model $Model 'ReadPhoneInfo' @($true)) }
            return ConvertTo-FieldRecord (Invoke-Model $Model 'ReadPhoneInfo' @([bool]$Step.extended))
        }
        'log' { return Get-LogLines (Get-InfoObject $Model $Kind) $Step.audience }

        # Boot manager and flash application.
        'read_gpt' { return ConvertTo-GptRecord (Invoke-Model $Model 'ReadGPT') }
        'gpt_chunk' { return ConvertTo-BytesRecord ([byte[]](Invoke-Model $Model 'GetGptChunk' @([uint32]$Step.size))) }
        'reset_to_mass_storage_mode' { [void](Invoke-Model $Model 'ResetToMassStorageMode'); return $null }
        'provision_secure_boot_keys' { [void](Invoke-Model $Model 'ProvisionSecureBootKeys' @(Get-KeyType $Model $Step.key_type)); return $null }
        'shutdown' { [void](Invoke-Model $Model 'Shutdown'); return $null }
        'reset_phone' { [void](Invoke-Model $Model 'ResetPhone'); return $null }
        'switch_to_phone_info_app_legacy' { [void](Invoke-Model $Model 'SwitchToPhoneInfoAppContextLegacy'); return $null }
        'continue_boot' { [void](Invoke-Model $Model 'ContinueBoot'); return $null }
        'reset_phone_to_flash_mode' { [void](Invoke-Model $Model 'ResetPhoneToFlashMode'); return $null }

        # Phone info application.
        'phone_info_text' { return Invoke-Model $Model 'GetPhoneInfo' }
        'read_phone_info_variable' { return Invoke-Model $Model 'ReadPhoneInfoVariable' @([string]$Step.name) }
        'read_product_code' { return Invoke-Model $Model 'ReadProductCode' }

        # Flash application: questions.
        'is_bootloader_secure' { return [bool](Invoke-Model $Model 'CanReadGPT') }
        'read_param' { return ConvertTo-Hex ([byte[]](Invoke-Model $Model 'ReadParam' @([string]$Step.name))) }
        'read_string_param' { return Invoke-Model $Model 'ReadStringParam' @([string]$Step.name) }
        'read_bitlocker_state' { return Invoke-Model $Model 'ReadBitlockerState' }
        'read_security_flags' { return Invoke-Model $Model 'ReadSecurityFlags' }
        'read_fuse_status' {
            $fuse = [Enum]::Parse((Get-ModelType 'WPinternals.Models.UEFIApps.Flash.Fuse'), [string]$Step.fuse)
            return Invoke-Model $Model 'ReadFuseStatus' @($fuse)
        }
        'read_current_charge_level' { return Invoke-Model $Model 'ReadCurrentChargeLevel' }
        'read_current_charge_current' { return Invoke-Model $Model 'ReadCurrentChargeCurrent' }
        'read_security_status' { return ConvertTo-FieldRecord (Invoke-Model $Model 'ReadSecurityStatus') }
        'is_bootloader_unlocked' { return Invoke-Model $Model 'IsBootLoaderUnlocked' }
        'flash_version' { return ConvertTo-FieldRecord (Invoke-Model $Model 'GetFlashVersion') }
        'read_secure_ffu_supported_protocol_mask' { return [int](Invoke-Model $Model 'ReadSecureFfuSupportedProtocolMask') }
        'terminal_response' {
            $response = Invoke-Model $Model 'GetTerminalResponse'
            if ($null -eq $response) { return $null }
            $entries = [ordered]@{}
            foreach ($entry in (Get-Member2 $response 'RawEntries').GetEnumerator()) { $entries["$($entry.Key)"] = ConvertTo-Hex $entry.Value }
            return [ordered]@{
                raw_entries   = $entries
                public_id     = ConvertTo-Hex ([byte[]](Get-Member2 $response 'PublicId'))
                root_key_hash = ConvertTo-Hex ([byte[]](Get-Member2 $response 'RootKeyHash'))
            }
        }

        # Flash application: commands.
        'write_param' { [void](Invoke-Model $Model 'WriteParam' @([string]$Step.name, [byte[]]$Step.value)); return $null }
        'send_ffu_header_v1' { [void](Invoke-Model $Model 'SendFfuHeaderV1' @([byte[]]$Step.header, [byte]$Step.options)); return $null }
        'send_ffu_header_v2' {
            [void](Invoke-Model $Model 'SendFfuHeaderV2' @([uint32]$Step.total, [uint32]$Step.offset, [byte[]]$Step.header, [byte]$Step.options))
            return $null
        }
        'send_ffu_payload_v1' { [void](Invoke-Model $Model 'SendFfuPayloadV1' @([byte[]]$Step.payload, [int]$Step.progress, [byte]$Step.options)); return $null }
        'send_ffu_payload_v2' { [void](Invoke-Model $Model 'SendFfuPayloadV2' @([byte[]]$Step.payload, [int]$Step.progress, [byte]$Step.options)); return $null }
        'send_ffu_payload_v3' {
            [void](Invoke-Model $Model 'SendFfuPayloadV3' @([byte[]]$Step.payload, [uint32]$Step.index, [uint32]$Step.crc, [int]$Step.progress, [byte]$Step.options))
            return $null
        }
        'backup_partition_to_ram' { [void](Invoke-Model $Model 'BackupPartitionToRam' @([string]$Step.name)); return $null }
        'load_mmos_binary' {
            [void](Invoke-Model $Model 'LoadMmosBinary' @([uint32]$Step.total, [uint32]$Step.offset, [bool]$Step.skip_check, [byte[]]$Step.part))
            return $null
        }
        'erase_partition' { [void](Invoke-Model $Model 'ErasePartition' @([string]$Step.name)); return $null }
        'start_async_flash' { [void](Invoke-Model $Model 'StartAsyncFlash'); return $null }
        'end_async_flash' { [void](Invoke-Model $Model 'EndAsyncFlash'); return $null }
        'factory_reset' { [void](Invoke-Model $Model 'DoFactoryReset'); return $null }
        'flash_sectors' { [void](Invoke-Model $Model 'FlashSectors' @([uint32]$Step.start, [byte[]]$Step.data, [int]$Step.progress)); return $null }
        'flash_error_text' { [void](Invoke-Model $Model 'ThrowFlashError' @([int]$Step.code)); return $null }
        'write_gpt' {
            $gpt = New-Model 'WPinternals.GPT' @(, [byte[]]$Step.gpt)
            [void](Invoke-Model $Model 'WriteGPT' @($gpt))
            return $null
        }
        'flash_mmos' {
            $path = New-WorkFile 'mmos.bin' ([byte[]]$Step.image)
            $updater = New-Updater $Step.progress_total
            [void](Invoke-Model $Model 'FlashMMOS' @($path, $updater))
            return Get-UpdaterRecord $updater
        }
        'flash_ffu' {
            $overload = if ($Step.Contains('overload')) { [string]$Step.overload } else { 'counter' }
            if ($overload -eq 'path') {
                $path = New-WorkFile 'image.ffu' ([byte[]]$Step.ffu)
                [void](Invoke-Model $Model 'FlashFFU' @($path, [bool]$Step.reset, [byte]$Step.options) -Signature @([string], [bool], [byte]))
                return $null
            }
            if ($Step.Contains('partial')) {
                $ffu = New-Model 'WPinternals.FFU' @(New-WorkFile 'partial.ffupart' ([byte[]]$Step.ffu))
            } else {
                $ffu = New-Ffu ([byte[]]$Step.ffu)
            }
            if ($overload -eq 'image') {
                [void](Invoke-Model $Model 'FlashFFU' @($ffu, [bool]$Step.reset, [byte]$Step.options) -Signature @($ffu.GetType(), [bool], [byte]))
                return $null
            }
            $updater = New-Updater $Step.progress_total
            [void](Invoke-Model $Model 'FlashFFU' @($ffu, $updater, [bool]$Step.reset, [byte]$Step.options) `
                    -Signature @($ffu.GetType(), $UpdaterType, [bool], [byte]))
            return Get-UpdaterRecord $updater
        }
        'flash_raw_partition' {
            $image = [byte[]]$Step.image
            $name = [string]$Step.partition
            $updater = New-Updater $Step.progress_total
            $leading = @()
            $types = @()
            if ($null -ne $Step.gpt) {
                $leading = @(New-Model 'WPinternals.GPT' @(, [byte[]]$Step.gpt))
                $types = @($GptType)
            }
            switch ([string]$Step.via) {
                'buffer' { $arguments = $leading + @($image, $name, $updater); $types += @([byte[]], [string], $UpdaterType) }
                'stream' { $arguments = $leading + @([IO.MemoryStream]::new($image, $false), $name, $updater); $types += @([IO.Stream], [string], $UpdaterType) }
                'path' { $arguments = $leading + @((New-WorkFile 'partition.bin' $image), $name, $updater); $types += @([string], [string], $UpdaterType) }
                'path_plain' { $arguments = $leading + @((New-WorkFile 'partition.bin' $image), $name); $types += @([string], [string]) }
                'path_callback' {
                    $callback = [Action[int, Nullable[TimeSpan]]] { param($percentage, $remaining) }
                    $arguments = $leading + @((New-WorkFile 'partition.bin' $image), $name, $callback)
                    $types += @([string], [string], $CallbackType)
                }
                default { throw "Unknown way to hand over an image: $($Step.via)" }
            }
            [void](Invoke-Model $Model 'FlashRawPartition' $arguments -Signature $types)
            return Get-UpdaterRecord $updater
        }
        default { throw "The suite has no step $($Step.op)" }
    }
}

# A step as it goes into the record: bytes become hex or a blob.
function ConvertTo-StepRecord($Step) {
    $record = [ordered]@{}
    foreach ($key in $Step.Keys) {
        $value = $Step[$key]
        if ($value -is [byte[]]) { $record[$key] = ConvertTo-Payload $value } else { $record[$key] = $value }
    }
    $record
}

function Invoke-Step($Model, [string]$Kind, $Step, [string]$DevicePath) {
    $before = [MadWizard.WinUSBNet.FakeUsb]::Transcript($DevicePath).Count
    $script:InterfaceEvents.Clear()
    $outcome = [ordered]@{ ok = $true; value = $null; error = $null }
    try {
        $outcome.value = Invoke-Op $Model $Kind $Step
    } catch {
        $exception = Get-RootException $_
        $subMessage = $null
        if ($exception.GetType().FullName -match 'WPinternalsException$|FlashNotAnsweredException$') { $subMessage = Get-Member2 $exception 'SubMessage' }
        # A failure of this script is not an answer of the original.
        if ($exception.GetType().FullName -like 'System.Management.Automation.*' -or $exception.Message -match 'PSObject') {
            $script:SuiteFault = "$($Step.op): $($exception.Message)"
        }
        $outcome.ok = $false
        $outcome.error = [ordered]@{ type = $exception.GetType().FullName; message = $exception.Message; sub_message = $subMessage }
    }
    $events = [MadWizard.WinUSBNet.FakeUsb]::Transcript($DevicePath)
    $outcome.last_op = if ($events.Count -gt $before) { $events[$events.Count - 1].Op } else { $null }
    $written = 0
    for ($i = $before; $i -lt $events.Count; $i++) { if ($events[$i].Op -eq 'write') { $written += $events[$i].Data.Length } }
    $outcome.written = $written
    $outcome.comm_failed = [bool](Get-Member2 $Model 'LastCommunicationFailed')
    $outcome.interface_changed = @($script:InterfaceEvents)
    $outcome
}

# A step: its name and its arguments.
function S([string]$Op, $Arguments = @{}) {
    $step = [ordered]@{ op = $Op }
    foreach ($key in ($Arguments.Keys | Sort-Object)) { $step[$key] = $Arguments[$key] }
    $step
}

# The defaults of a step with some of them replaced.
function Merge($Defaults, $Changes) {
    $merged = @{}
    foreach ($key in $Defaults.Keys) { $merged[$key] = $Defaults[$key] }
    foreach ($key in $Changes.Keys) { $merged[$key] = $Changes[$key] }
    $merged
}

$script:ScenarioCount = 0
$script:SuiteFault = $null

# Records the steps on one model object and a phone with the given answers.
function Scenario([string]$Name, [string]$Kind, [object[]]$Reads, [object[]]$Steps) {
    $devicePath = Register-FakePhone -Reads $Reads
    $records = @($Steps | ForEach-Object { ConvertTo-StepRecord $_ })
    Save-UsbScenario -Name $Name -Call $Kind -Arguments ([ordered]@{ steps = $records }) -Path $devicePath -Body {
        $model = New-Model $Models[$Kind] @($devicePath)
        try {
            [void]$InterfaceEvent.GetAddMethod($true).Invoke($model, @($InterfaceHandler))
            $outcomes = foreach ($step in $Steps) { Invoke-Step $model $Kind $step $devicePath }
            , @($outcomes)
        } finally {
            $model.Dispose()
        }
    }
    if ($script:SuiteFault) { throw "Scenario ${Name}: the suite itself failed in $($script:SuiteFault)" }
    $script:ScenarioCount++
}

# One scenario of one step for every set of answers: name suffix and answers.
function Variants([string]$Prefix, [string]$Kind, $Step, $Cases) {
    foreach ($suffix in $Cases.Keys) {
        Scenario "$Prefix-$suffix" $Kind @($Cases[$suffix]) @($Step)
    }
}

# ---------------------------------------------------------------------------
# What all three applications have in common
# ---------------------------------------------------------------------------

$BootMgrV1 = Info-Answer 1 @(1, 4, 1, 9) @(
    (Block 0x01 (Be32 0x100000)), (Block 0x04 '010F0105'), (Block 0x1F '01'), (Block 0x20 '01DEADBEEF'), (Block 0x77 ''))
$BootMgrV2 = Info-Answer 1 @(2, 0, 2, 3) @((Block 0x01 (Be32 0x240000)), (Block 0x04 '0200021B'), (Block 0x1F '00'))
$FlashV1 = Flash-Info -Versions @(1, 15, 1, 28) -Mask 0x01 -WriteBuffer 0
$FlashV2 = Flash-Info
$PhoneInfoV1 = Info-Answer 3 @(1, 0, 1, 1) @()
$PhoneInfoV2 = Info-Answer 3 @(2, 0, 2, 5) @((Block 0x20 '01DEADBEEF'))

Variants 'app-type' 'uefi' (S get_flash_app_type) ([ordered]@{
        'bootmgr'         = @($BootMgrV1)
        'flash'           = @($FlashV2)
        'phoneinfo'       = @($PhoneInfoV1)
        'other'           = @((Hx 'NOKV') + '0009')
        'unknown-command' = @($NOKU)
        'short-3'         = @('4E4F4B')
        'short-5'         = @((Hx 'NOKV') + '00')
        'empty'           = @('')
        'no-answer'       = @()
    })

Variants 'common-info' 'uefi' (S read_phone_info_common) ([ordered]@{
        'flash-v2'        = @($FlashV2)
        'bootmgr-v1'      = @($BootMgrV1)
        'no-blocks'       = @((Hx 'NOKV') + '000301000101')
        'unknown-command' = @($NOKU)
        'short-9'         = @((Hx 'NOKV') + '0002020002')
        'short-3'         = @('4E4F4B')
        'no-answer'       = @()
    })
Scenario 'common-info-asked-once' 'uefi' @($BootMgrV2, $FlashV2) @(
    (S read_phone_info_common), (S read_phone_info_common), (S get_flash_app_type), (S common_log @{ audience = 'file' }),
    (S common_log @{ audience = 'console' }))
Scenario 'common-info-asked-again-after-silence' 'uefi' @($null, $PhoneInfoV2) @(
    (S read_phone_info_common), (S read_phone_info_common), (S read_phone_info_common))
Scenario 'common-info-unknown-is-remembered' 'uefi' @($NOKU) @((S read_phone_info_common), (S read_phone_info_common))
Scenario 'common-info-garbled-asked-again' 'uefi' @(((Hx 'NOKV') + '00020200'), $FlashV1) @(
    (S read_phone_info_common), (S read_phone_info_common))

Variants 'disable-reboot-timeout' 'uefi' (S disable_reboot_timeout) ([ordered]@{
        'good'            = @(Hx 'NOKD')
        'unknown-command' = @($NOKU)
        'no-answer'       = @()
    })
Variants 'hello' 'uefi' (S hello) ([ordered]@{
        'good'            = @(Hx 'NOKI')
        'long'            = @((Hx 'NOKI') + '00000000')
        'unknown-command' = @($NOKU)
        'other-answer'    = @(Hx 'NOKX')
        'short-3'         = @('4E4F4B')
        'no-answer'       = @()
    })

# The three switches between the applications.
foreach ($operation in @('switch_to_flash_app', 'switch_to_phone_info_app', 'switch_to_boot_manager')) {
    $name = $operation -replace '_', '-'
    Variants $name 'uefi' (S $operation) ([ordered]@{
            'old-app'            = @($BootMgrV1, (Ok 'NOKXCB'))
            'new-app'            = @($BootMgrV2, (Ok 'NOKXCB'), (Hx 'NOKD'))
            'new-app-nokd-lost'  = @($FlashV2, (Ok 'NOKXCB'))
            'new-app-refused'    = @($FlashV2, (Code 'NOKXCB' 0x0008))
            'old-app-refused'    = @($FlashV1, (Code 'NOKXCB' 0x1234))
            'switch-unknown'     = @($BootMgrV1, $NOKU)
            'switch-short-3'     = @($BootMgrV2, '4E4F4B')
            'switch-short-7'     = @($BootMgrV2, ((Hx 'NOKXCB') + '00'))
            'switch-no-answer'   = @($BootMgrV2)
            'info-no-answer'     = @($null, (Ok 'NOKXCB'))
            'info-unknown'       = @($NOKU, (Ok 'NOKXCB'))
            'info-garbled'       = @(((Hx 'NOKV') + '0001'), (Ok 'NOKXCB'))
            'nothing-answers'    = @()
        })
}
Scenario 'switch-twice-asks-for-versions-once' 'uefi' @($FlashV2, (Ok 'NOKXCB'), (Hx 'NOKD'), (Ok 'NOKXCB'), (Hx 'NOKD'), (Ok 'NOKXCB'), (Hx 'NOKD')) @(
    (S switch_to_phone_info_app), (S read_phone_info_common), (S switch_to_boot_manager), (S switch_to_flash_app), (S read_phone_info_common))
Scenario 'switch-after-silence-asks-again' 'uefi' @($null, (Ok 'NOKXCB'), $BootMgrV2, (Ok 'NOKXCB'), (Hx 'NOKD')) @(
    (S switch_to_flash_app), (S switch_to_flash_app))

# The switches that are one command.
foreach ($operation in @('switch_to_mmos', 'switch_to_normal_mode', 'switch_to_mass_storage_mode', 'switch_to_reset', 'switch_to_emergency_mode')) {
    $name = $operation -replace '_', '-'
    Variants $name 'uefi' (S $operation) ([ordered]@{
            'good'      = @(Ok 'NOKXCB')
            'refused'   = @(Code 'NOKXCB' 0x0012)
            'no-answer' = @()
        })
}
Variants 'switch-command' 'uefi' (S send_switch_command @{ mode = 'Q' }) ([ordered]@{
        'good'            = @(Ok 'NOKXCB')
        'long-answer'     = @((Ok 'NOKXCB') + '0102030405')
        'refused-ffff'    = @(Code 'NOKXCB' 0xFFFF)
        'refused-0001'    = @(Code 'NOKXCB' 0x0001)
        'unknown-command' = @($NOKU)
        'short-3'         = @('4E4F4B')
        'short-4'         = @(Hx 'NOKX')
        'short-7'         = @((Hx 'NOKXCB') + '00')
        'empty'           = @('')
        'no-answer'       = @()
    })

# Time limits: the caller probes with a short limit and goes back to the default.
Scenario 'time-limits-probe' 'uefi' @($FlashV2, (Hx 'NOKD'), $FlashV2) @(
    (S set_transfer_timeout @{ ms = 3000 }), (S get_flash_app_type), (S disable_reboot_timeout),
    (S set_transfer_timeout @{ ms = 30000 }), (S get_flash_app_type))
Scenario 'time-limits-one-direction' 'uefi' @((Hx 'NOKI'), (Hx 'NOKI'), (Hx 'NOKI')) @(
    (S set_transfer_timeouts @{ read_ms = 5000; write_ms = -1 }), (S hello),
    (S set_transfer_timeouts @{ read_ms = -1; write_ms = 1000 }), (S hello),
    (S set_transfer_timeouts @{ read_ms = -1; write_ms = -1 }), (S hello))
Scenario 'reset-device-after-silence' 'uefi' @($null, $BootMgrV1) @(
    (S get_flash_app_type), (S reset_device), (S get_flash_app_type))

# Raw requests.
Scenario 'raw-requests' 'uefi' @((Hx 'NOKXCE-echo'), '', $null) @(
    (S execute @{ request = [byte[]](ConvertFrom-Hex (Hx 'NOKXCE-echo')) }),
    (S execute @{ request = [byte[]](ConvertFrom-Hex (Hx 'NOKA')) }),
    (S execute @{ request = [byte[]](ConvertFrom-Hex (Hx 'NOKD')) }),
    (S send @{ request = [byte[]](ConvertFrom-Hex (Hx 'NOKR')) }),
    (S execute @{ request = [byte[]]@() }))

# ---------------------------------------------------------------------------
# Boot manager
# ---------------------------------------------------------------------------

Variants 'bootmgr-info' 'bootmgr' (S read_phone_info) ([ordered]@{
        'v1'               = @($BootMgrV1)
        'v2'               = @($BootMgrV2)
        'no-blocks'        = @(Info-Answer 1 @(1, 0, 1, 0) @())
        'from-flash-app'   = @($FlashV2)
        'unknown-command'  = @($NOKU)
        'short-3'          = @('4E4F4B')
        'no-count'         = @((Hx 'NOKV') + '000101040109')
        'block-missing'    = @((Hx 'NOKV') + '00010104010902' + (Block 0x01 (Be32 0x100000)))
        'block-cut'        = @((Hx 'NOKV') + '00010104010901' + '04000401')
        'block-too-long'   = @((Hx 'NOKV') + '00010104010902' + '01FFFF00100000' + (Block 0x1F '01'))
        'last-block-long'  = @((Hx 'NOKV') + '00010104010901' + '01FFFF00100000')
        'no-answer'        = @()
    })
Scenario 'bootmgr-info-asked-once' 'bootmgr' @($BootMgrV1) @(
    (S read_phone_info), (S read_phone_info), (S log @{ audience = 'file' }), (S log @{ audience = 'console' }),
    (S read_phone_info_common))
Scenario 'bootmgr-info-after-silence' 'bootmgr' @($null, $BootMgrV2) @(
    (S read_phone_info), (S log @{ audience = 'file' }), (S read_phone_info), (S log @{ audience = 'file' }))
Scenario 'bootmgr-log-of-another-app' 'bootmgr' @($PhoneInfoV1) @((S read_phone_info), (S log @{ audience = 'file' }))

$GptGarbled = [byte[]]$GptSectors.Clone()
$GptGarbled[0] = 0x58
$GptTableTooLarge = [byte[]]$GptSectors.Clone()
Set-U32 $GptTableTooLarge 0x50 0x100
$gptCases = [ordered]@{
    'good'            = @($GptAnswer)
    'empty-table'     = @(Gpt-Answer (New-GptSectors @()))
    'long-answer'     = @(Gpt-Answer $GptSectors -Tail 0x300)
    'refused'         = @(Gpt-Answer $GptSectors -Code 0x0012)
    'refused-short'   = @(Code 'NOKT' 0x0012)
    'short-by-one'    = @($GptAnswer.Substring(0, 2 * 0x4407))
    'unknown-command' = @($NOKU)
    'no-signature'    = @(Gpt-Answer $GptGarbled)
    'table-too-large' = @(Gpt-Answer $GptTableTooLarge)
    'no-answer'       = @()
}
Variants 'bootmgr-gpt' 'bootmgr' (S read_gpt) $gptCases
Variants 'bootmgr-gpt-chunk' 'bootmgr' (S gpt_chunk @{ size = 0x4400 }) ([ordered]@{
        'good'         = @($GptAnswer)
        'refused'      = @(Gpt-Answer $GptSectors -Code 0x0002)
        'short-by-one' = @($GptAnswer.Substring(0, 2 * 0x4407))
        'no-answer'    = @()
    })
Scenario 'bootmgr-gpt-chunk-sizes' 'bootmgr' @($GptAnswer, $GptAnswer, $GptAnswer) @(
    (S gpt_chunk @{ size = 0x20000 }), (S gpt_chunk @{ size = 0x43FF }), (S gpt_chunk @{ size = 0x4401 }))

$massStorageCases = [ordered]@{
    'good'            = @(Ok 'NOKM')
    'refused'         = @(Code 'NOKM' 0x0009)
    'unknown-command' = @($NOKU)
    'short-3'         = @('4E4F4B')
    'short-6'         = @((Hx 'NOKM') + '0000')
    'no-answer'       = @()
}
Variants 'bootmgr-mass-storage' 'bootmgr' (S reset_to_mass_storage_mode) $massStorageCases

$keyCases = [ordered]@{
    'good'            = @((Ok 'NOKXBK') + '0000')
    'status-08'       = @((Hx 'NOKXBK') + '08000000')
    'status-1200'     = @((Hx 'NOKXBK') + '00120000')
    'status-high'     = @((Hx 'NOKXBK') + '000000F0')
    'short-9'         = @((Hx 'NOKXBK') + '000000')
    'unknown-command' = @($NOKU)
    'no-answer'       = @()
}
Variants 'bootmgr-keys-retail' 'bootmgr' (S provision_secure_boot_keys @{ key_type = 0 }) $keyCases
Variants 'bootmgr-keys-engineering' 'bootmgr' (S provision_secure_boot_keys @{ key_type = 1 }) ([ordered]@{ 'good' = @((Ok 'NOKXBK') + '0000') })

Scenario 'bootmgr-continue-boot' 'bootmgr' @() @((S continue_boot))
Scenario 'bootmgr-reset-phone' 'bootmgr' @() @((S reset_phone))
# The original does not look at the answers of the commands that follow here.
$ignoredAnswers = {
    param([string]$Signature)
    [ordered]@{
        'good'            = @(Ok $Signature)
        'refused'         = @(Code $Signature 0x0012)
        'unknown-command' = @($NOKU)
        'short-3'         = @('4E4F4B')
        'empty'           = @('')
        'no-answer'       = @()
    }
}
Variants 'bootmgr-shutdown' 'bootmgr' (S shutdown) (& $ignoredAnswers 'NOKZ')

foreach ($restart in @('reset_phone_to_flash_mode', 'switch_to_phone_info_app_legacy')) {
    $name = 'bootmgr-' + ($restart -replace '_', '-')
    Variants $name 'bootmgr' (S $restart) ([ordered]@{
            'v1'              = @($BootMgrV1)
            'v2'              = @($BootMgrV2, (Hx 'NOKD'))
            'v2-nothing-more' = @($BootMgrV2)
            'from-flash-app'  = @($FlashV2)
            'info-unknown'    = @($NOKU)
            'info-garbled'    = @((Hx 'NOKV') + '0001')
            'info-no-answer'  = @()
        })
}
Scenario 'bootmgr-restart-uses-what-was-read' 'bootmgr' @($BootMgrV2, (Hx 'NOKD')) @(
    (S read_phone_info), (S reset_phone_to_flash_mode), (S read_phone_info), (S switch_to_phone_info_app_legacy), (S read_phone_info))
Scenario 'bootmgr-shared-commands' 'bootmgr' @((Hx 'NOKI'), $BootMgrV1, $BootMgrV1, (Ok 'NOKXCB'), $BootMgrV1) @(
    (S hello), (S get_flash_app_type), (S switch_to_flash_app), (S read_phone_info))

# ---------------------------------------------------------------------------
# Phone info application
# ---------------------------------------------------------------------------

function Text-Answer([string]$Text) { (Hx 'NOKH') + (Be16 $Text.Length) + '0000' + (Hx $Text) }
function Variable-Answer([string]$Value) { (Hx 'NOKXPH') + (Be16 ($Value.Length / 2)) + $Value }

$PhoneText = "Version: 1.1.1.3`nTYPE: RM-885`nBTR: 059R0M0`nLPSN: `nHWID: 1000`nCTR: 059S4B1`nMC: 0205354`nIMEI: 351234567890123`n"
Variants 'phoneinfo-info-v1' 'phoneinfo' (S read_phone_info @{ extended = $true }) ([ordered]@{
        'good'             = @($PhoneInfoV1, (Text-Answer $PhoneText))
        'crlf-and-colons'  = @($PhoneInfoV1, (Text-Answer "TYPE:  RM-885 `r`nCTR: 059S4B1:X`r`nno colon here`r`n IMEI :1:2`r`n"))
        'no-ctr'           = @($PhoneInfoV1, (Text-Answer "TYPE: RM-885`nIMEI: 351234567890123`n"))
        'no-type'          = @($PhoneInfoV1, (Text-Answer "CTR: 059S4B1`nIMEI: 351234567890123`n"))
        'no-imei'          = @($PhoneInfoV1, (Text-Answer "TYPE: RM-885`nCTR: 059S4B1`n"))
        'name-twice'       = @($PhoneInfoV1, (Text-Answer "TYPE: RM-885`nCTR: 059S4B1`nIMEI: 1`nTYPE: RM-886`n"))
        'zero-at-end'      = @($PhoneInfoV1, ((Text-Answer "TYPE: RM-885`nCTR: 059S4B1`nIMEI: 351234567890123") -replace '^(........)(....)', '${1}0033') + '00')
        'empty-text'       = @($PhoneInfoV1, (Text-Answer ''))
        'text-unknown'     = @($PhoneInfoV1, $NOKU)
        'text-short-3'     = @($PhoneInfoV1, '4E4F4B')
        'text-short-5'     = @($PhoneInfoV1, ((Hx 'NOKH') + '00'))
        'text-cut'         = @($PhoneInfoV1, ((Hx 'NOKH') + '00100000' + (Hx 'TYPE: RM')))
        'text-no-answer'   = @($PhoneInfoV1)
        'from-bootmgr'     = @($BootMgrV2, (Text-Answer $PhoneText))
        'app-2-protocol-1' = @((Info-Answer 3 @(1, 0, 2, 0) @()), (Text-Answer $PhoneText))
        'info-unknown'     = @($NOKU, (Text-Answer $PhoneText))
        'info-short-3'     = @('4E4F4B')
        'info-block-cut'   = @((Hx 'NOKV') + '0003010001010120')
        'info-no-answer'   = @()
    })
Variants 'phoneinfo-info-v2' 'phoneinfo' (S read_phone_info @{ extended = $true }) ([ordered]@{
        'good'            = @($PhoneInfoV2, (Variable-Answer (Hx 'RM-1085')), (Variable-Answer (Hx '059X4T1')), (Variable-Answer (Hx '355555555555555')))
        'padded'          = @($PhoneInfoV2, (Variable-Answer ((Hx ' RM-1085  ') + '0000')), (Variable-Answer ('00' + (Hx '059X4T1'))), (Variable-Answer (Hx '355555555555555 ')))
        'ctr-unknown'     = @($PhoneInfoV2, (Variable-Answer (Hx 'RM-1085')), $NOKU, (Variable-Answer (Hx '355555555555555')))
        'type-no-answer'  = @($PhoneInfoV2, $null, (Variable-Answer (Hx '059X4T1')), (Variable-Answer (Hx '355555555555555')))
        'imei-cut'        = @($PhoneInfoV2, (Variable-Answer (Hx 'RM-1085')), (Variable-Answer (Hx '059X4T1')), ((Hx 'NOKXPH') + '000F' + (Hx '3555')))
        'imei-short-7'    = @($PhoneInfoV2, (Variable-Answer (Hx 'RM-1085')), (Variable-Answer (Hx '059X4T1')), ((Hx 'NOKXPH') + '00'))
        'empty-values'    = @($PhoneInfoV2, (Variable-Answer ''), (Variable-Answer ''), (Variable-Answer ''))
        'nothing-more'    = @($PhoneInfoV2)
    })
Variants 'phoneinfo-info-basic' 'phoneinfo' (S read_phone_info @{ extended = $false }) ([ordered]@{
        'v1'              = @($PhoneInfoV1)
        'v2'              = @($PhoneInfoV2)
        'unknown-command' = @($NOKU)
        'no-answer'       = @()
    })
Scenario 'phoneinfo-info-step-by-step' 'phoneinfo' @($PhoneInfoV1, (Text-Answer $PhoneText)) @(
    (S read_phone_info @{ extended = $false }), (S log @{ audience = 'file' }), (S read_phone_info @{ extended = $true }),
    (S read_phone_info @{ extended = $true }), (S read_phone_info @{ extended = $false }), (S log @{ audience = 'file' }),
    (S log @{ audience = 'console' }), (S read_phone_info_common))
Scenario 'phoneinfo-info-v2-log' 'phoneinfo' @($PhoneInfoV2, (Variable-Answer (Hx 'RM-1085')), $NOKU, (Variable-Answer (Hx '355555555555555'))) @(
    (S read_phone_info @{ extended = $true }), (S log @{ audience = 'file' }), (S log @{ audience = 'console' }))
Scenario 'phoneinfo-failed-text-is-not-asked-again' 'phoneinfo' @($PhoneInfoV1, $null, (Text-Answer $PhoneText)) @(
    (S read_phone_info @{ extended = $true }), (S read_phone_info @{ extended = $true }), (S phone_info_text))
Scenario 'phoneinfo-info-after-silence' 'phoneinfo' @($null, $PhoneInfoV1, (Text-Answer $PhoneText)) @(
    (S read_phone_info @{ extended = $true }), (S read_phone_info @{ extended = $true }))

Variants 'phoneinfo-text' 'phoneinfo' (S phone_info_text) ([ordered]@{
        'good'            = @(Text-Answer $PhoneText)
        'high-bytes'      = @((Hx 'NOKH') + '00040000' + '41C3A942')
        'empty'           = @(Text-Answer '')
        'unknown-command' = @($NOKU)
        'short-3'         = @('4E4F4B')
        'short-5'         = @((Hx 'NOKH') + '00')
        'short-6'         = @((Hx 'NOKH') + '0000')
        'cut'             = @((Hx 'NOKH') + '00100000' + (Hx 'TYPE: RM'))
        'no-answer'       = @()
    })
Scenario 'phoneinfo-text-not-asked-of-new-app' 'phoneinfo' @($PhoneInfoV2) @(
    (S read_phone_info @{ extended = $false }), (S phone_info_text))

Variants 'phoneinfo-variable' 'phoneinfo' (S read_phone_info_variable @{ name = 'BTR' }) ([ordered]@{
        'good'            = @(Variable-Answer (Hx '059R0M0'))
        'padded'          = @(Variable-Answer ('0020' + (Hx '059R0M0') + '200000'))
        'longer-answer'   = @((Variable-Answer (Hx '059R0M0')) + 'FFFF')
        'empty'           = @(Variable-Answer '')
        'unknown-command' = @($NOKU)
        'short-7'         = @((Hx 'NOKXPH') + '00')
        'cut'             = @((Hx 'NOKXPH') + '0008' + (Hx '059R0M0'))
        'no-answer'       = @()
    })
Scenario 'phoneinfo-variable-names' 'phoneinfo' @((Variable-Answer (Hx 'a')), (Variable-Answer (Hx 'b')), (Variable-Answer (Hx 'c'))) @(
    (S read_phone_info_variable @{ name = 'NINECHARS' }), (S read_phone_info_variable @{ name = 'TENLETTERS' }),
    (S read_phone_info_variable @{ name = '' }), (S read_product_code))
Variants 'phoneinfo-product-code' 'phoneinfo' (S read_product_code) ([ordered]@{
        'good'            = @(Variable-Answer (Hx '059X4T1'))
        'unknown-command' = @($NOKU)
        'short-7'         = @((Hx 'NOKXPH') + '00')
        'no-answer'       = @()
    })
Scenario 'phoneinfo-continue-boot' 'phoneinfo' @() @((S continue_boot))
Scenario 'phoneinfo-shared-commands' 'phoneinfo' @((Hx 'NOKI'), $PhoneInfoV2, (Ok 'NOKXCB'), (Hx 'NOKD')) @(
    (S hello), (S switch_to_boot_manager), (S read_phone_info_common))

# ---------------------------------------------------------------------------
# Flash application: questions
# ---------------------------------------------------------------------------

$FlashLocked = Flash-Info -Security $LockedSecurity
$FlashOpen = Flash-Info -Security $OpenSecurity
$Fver = Param-Answer ((Hx '02040.00021.15235.50000') + '0000')
$Rrkh = Param-Answer '8C1DE1E2B6B0A5C3F1D8E4B7A6C5D4E3F2A1B0C9D8E7F6A5B4C3D2E1F0A9B8C7'

Variants 'flash-info-extended' 'flash' (S read_phone_info @{ extended = $true }) ([ordered]@{
        'good'             = @($FlashV2, $Fver, $Rrkh)
        'locked'           = @($FlashLocked, $Fver, $Rrkh)
        'open'             = @($FlashOpen, $Fver, $Rrkh)
        'old-app'          = @($FlashV1, $Fver, $Rrkh)
        'authenticated-2'  = @((Flash-Info -Security '0301010100020101'), $Fver, $Rrkh)
        'fver-no-answer'   = @($FlashV2, $null, $Rrkh)
        'fver-unknown'     = @($FlashV2, $NOKU, $Rrkh)
        'fver-empty'       = @($FlashV2, (Param-Answer ''), $Rrkh)
        'fver-short-16'    = @($FlashV2, ($Fver.Substring(0, 32)), $Rrkh)
        'fver-cut'         = @($FlashV2, ($Fver.Substring(0, 40)), $Rrkh)
        'rrkh-no-answer'   = @($FlashV2, $Fver)
        'rrkh-cut'         = @($FlashV2, $Fver, ($Rrkh.Substring(0, 60)))
        'from-bootmgr'     = @($BootMgrV1, $Fver, $Rrkh)
        'no-blocks'        = @((Info-Answer 2 @(1, 0, 1, 0) @()), $Fver, $Rrkh)
        'info-unknown'     = @($NOKU, $Fver, $Rrkh)
        'info-short-3'     = @('4E4F4B')
        'info-no-count'    = @((Hx 'NOKV') + '00020200021B')
        'security-cut'     = @((Info-Answer 2 @(2, 0, 2, 27) @((Block 0x0F $LockedSecurity))).Substring(0, 40))
        'mask-cut'         = @((Info-Answer 2 @(2, 0, 2, 27) @((Block 0x10 '01001F'))).Substring(0, 32))
        'platform-id-cut'  = @((Hx 'NOKV') + '00020200021B01' + '050020' + (Hx 'Nokia'))
        'short-blocks'     = @((Hx 'NOKV') + '00020200021B02' + '01000100' + '0200010012345678')
        'info-no-answer'   = @()
    })
Variants 'flash-info-basic' 'flash' (S read_phone_info @{ extended = $false }) ([ordered]@{
        'good'            = @($FlashV2)
        'locked'          = @($FlashLocked)
        'unknown-command' = @($NOKU)
        'no-answer'       = @()
    })
Scenario 'flash-info-step-by-step' 'flash' @($FlashLocked, $Fver, $Rrkh) @(
    (S read_phone_info @{ extended = $false }), (S log @{ audience = 'file' }), (S log @{ audience = 'console' }),
    (S read_phone_info @{ extended = $true }), (S read_phone_info @{ extended = $true }), (S read_phone_info @{ extended = $false }),
    (S log @{ audience = 'file' }), (S log @{ audience = 'console' }), (S is_bootloader_secure), (S read_phone_info_common))
Scenario 'flash-info-log-open-phone' 'flash' @($FlashOpen, (Param-Answer ''), $NOKU) @(
    (S read_phone_info @{ extended = $true }), (S log @{ audience = 'file' }), (S log @{ audience = 'console' }))
Scenario 'flash-info-log-of-another-app' 'flash' @($BootMgrV1) @(
    (S read_phone_info @{ extended = $false }), (S log @{ audience = 'file' }), (S is_bootloader_secure))
Scenario 'flash-info-parameter-asked-again-after-crash' 'flash' @($FlashV2, ($Fver.Substring(0, 32)), $Fver, $Rrkh) @(
    (S read_phone_info @{ extended = $true }), (S read_phone_info @{ extended = $true }), (S read_phone_info @{ extended = $true }))
Scenario 'flash-info-after-silence' 'flash' @($null, $FlashV2, $Fver, $Rrkh) @(
    (S read_phone_info @{ extended = $true }), (S is_bootloader_secure), (S read_phone_info @{ extended = $true }))

# The partition table is only given by an unlocked phone.
$flashGptCases = [ordered]@{}
foreach ($suffix in $gptCases.Keys) { $flashGptCases[$suffix] = @($FlashV2) + $gptCases[$suffix] }
Variants 'flash-gpt' 'flash' (S read_gpt) $flashGptCases
Variants 'flash-gpt-state' 'flash' (S read_gpt) ([ordered]@{
        'locked'          = @($FlashLocked, $GptAnswer)
        'open'            = @($FlashOpen, $GptAnswer)
        'info-unknown'    = @($NOKU, $GptAnswer)
        'info-no-answer'  = @($null, $GptAnswer)
        'info-garbled'    = @(((Hx 'NOKV') + '0002'), $GptAnswer)
        'nothing-answers' = @()
    })
Variants 'flash-gpt-chunk' 'flash' (S gpt_chunk @{ size = 0x8000 }) ([ordered]@{
        'good'      = @($FlashV2, $GptAnswer)
        'locked'    = @($FlashLocked, $GptAnswer)
        'refused'   = @($FlashV2, (Gpt-Answer $GptSectors -Code 0x0012))
        'short'     = @($FlashV2, (Ok 'NOKT'))
        'no-answer' = @($FlashV2)
    })
Scenario 'flash-gpt-twice-asks-for-info-once' 'flash' @($FlashV2, $GptAnswer, $GptAnswer, $GptAnswer) @(
    (S read_gpt), (S gpt_chunk @{ size = 0x4400 }), (S gpt_chunk @{ size = 0x100 }), (S read_gpt))

# Parameters.
Variants 'flash-param' 'flash' (S read_param @{ name = 'ABCD' }) ([ordered]@{
        'good'            = @(Param-Answer '010203')
        'empty-value'     = @(Param-Answer '')
        'longer-answer'   = @((Param-Answer '010203') + 'FFFF')
        'long-value'      = @(Param-Answer ('5A' * 255))
        'short-16'        = @((Param-Answer '010203').Substring(0, 32))
        'short-15'        = @((Param-Answer '010203').Substring(0, 30))
        'value-cut'       = @((Param-Answer '010203').Substring(0, 38))
        'unknown-command' = @($NOKU)
        'empty'           = @('')
        'no-answer'       = @()
    })
Scenario 'flash-param-names' 'flash' @((Param-Answer '01'), (Param-Answer '02'), (Param-Answer '03')) @(
    (S read_param @{ name = 'A' }), (S read_param @{ name = '' }), (S read_param @{ name = 'TOOLONG' }), (S read_param @{ name = 'FIVE5' }),
    (S read_string_param @{ name = 'CS' }))
Variants 'flash-string-param' 'flash' (S read_string_param @{ name = 'FVER' }) ([ordered]@{
        'good'       = @($Fver)
        'zeros'      = @(Param-Answer ('0000' + (Hx 'a b') + '00' + (Hx 'c') + '0000'))
        'high-bytes' = @(Param-Answer '41C3A942')
        'empty'      = @(Param-Answer '')
        'short-16'   = @($Fver.Substring(0, 32))
        'unknown'    = @($NOKU)
        'no-answer'  = @()
    })
Variants 'flash-bitlocker' 'flash' (S read_bitlocker_state) ([ordered]@{
        'on'          = @(Param-Answer '01')
        'off'         = @(Param-Answer '00')
        'other-value' = @(Param-Answer '02FF')
        'empty-value' = @(Param-Answer '')
        'unknown'     = @($NOKU)
        'short-16'    = @((Param-Answer '01').Substring(0, 32))
        'no-answer'   = @()
    })
$flagCases = [ordered]@{
    'good'      = @(Param-Answer '00004005')
    'all'       = @(Param-Answer 'FFFFFFFF')
    'none'      = @(Param-Answer '00000000')
    'three'     = @(Param-Answer '004005')
    'five'      = @(Param-Answer '0000400500')
    'unknown'   = @($NOKU)
    'short-16'  = @((Param-Answer '00004005').Substring(0, 32))
    'no-answer' = @()
}
Variants 'flash-security-flags' 'flash' (S read_security_flags) $flagCases
Variants 'flash-fuse-jtag' 'flash' (S read_fuse_status @{ fuse = 'Jtag' }) $flagCases
Scenario 'flash-fuses' 'flash' (@(Param-Answer '00002A55') * 15) @(
    foreach ($fuse in @('SecureBoot', 'FfuVerify', 'Jtag', 'Shk', 'Simlock', 'ProductionDone', 'Rkh', 'PublicId', 'Dak', 'SecGen', 'OemId',
            'FastBoot', 'SpdmSecMode', 'RpmWdog', 'Ssm')) { S read_fuse_status @{ fuse = $fuse } })
$chargeCases = [ordered]@{
    'good'      = @(Param-Answer '00000063FFFFFE0C')
    'charging'  = @(Param-Answer '0000000000000190')
    'extremes'  = @(Param-Answer 'FFFFFFFF80000000')
    'zero'      = @(Param-Answer '0000000000000000')
    'seven'     = @(Param-Answer '00000063FFFFFE')
    'nine'      = @(Param-Answer '00000063FFFFFE0C00')
    'unknown'   = @($NOKU)
    'no-answer' = @()
}
Variants 'flash-charge-level' 'flash' (S read_current_charge_level) $chargeCases
Variants 'flash-charge-current' 'flash' (S read_current_charge_current) $chargeCases
Variants 'flash-security-status' 'flash' (S read_security_status) ([ordered]@{
        'locked'        = @($SsLocked)
        'unlocked'      = @($SsUnlocked)
        'authenticated' = @($SsAuthenticated)
        'no-secure-ffu' = @($SsNoSecureFfu)
        'other-values'  = @(Param-Answer '7F02FF8040201008AA')
        'seven'         = @(Param-Answer '00010100010001')
        'empty-value'   = @(Param-Answer '')
        'unknown'       = @($NOKU)
        'short-16'      = @($SsLocked.Substring(0, 32))
        'no-answer'     = @()
    })
Variants 'flash-unlocked' 'flash' (S is_bootloader_unlocked) ([ordered]@{
        'locked'        = @($SsLocked)
        'unlocked'      = @($SsUnlocked)
        'authenticated' = @($SsAuthenticated)
        'no-secure-ffu' = @($SsNoSecureFfu)
        'seven'         = @(Param-Answer '00010100010001')
        'unknown'       = @($NOKU)
        'no-answer'     = @()
    })
Scenario 'flash-security-status-asked-once' 'flash' @($SsUnlocked) @(
    (S read_security_status), (S is_bootloader_unlocked), (S read_security_status))
Scenario 'flash-security-status-asked-again-after-failure' 'flash' @($null, $NOKU, (Param-Answer '000101'), $SsLocked) @(
    (S read_security_status), (S is_bootloader_unlocked), (S read_security_status), (S is_bootloader_unlocked), (S is_bootloader_unlocked))
Variants 'flash-version' 'flash' (S flash_version) ([ordered]@{
        'good'      = @(Param-Answer '00020002 1B00'.Replace(' ', ''))
        'long'      = @(Param-Answer '0001 0F 01 1C 00 FFFF'.Replace(' ', ''))
        'five'      = @(Param-Answer '000200021B')
        'unknown'   = @($NOKU)
        'short-16'  = @((Param-Answer '000200021B00').Substring(0, 32))
        'no-answer' = @()
    })
Variants 'flash-protocol-mask' 'flash' (S read_secure_ffu_supported_protocol_mask) ([ordered]@{
        'good'      = @(Param-Answer '001F')
        'long'      = @(Param-Answer '010500')
        'one'       = @(Param-Answer '1F')
        'empty'     = @(Param-Answer '')
        'unknown'   = @($NOKU)
        'no-answer' = @()
    })

# Terminal challenge. The answer carries its length twice and a tree of nodes.
function Node([int]$Number, [string]$Data) {
    (ConvertTo-Hex ([BitConverter]::GetBytes([int32]$Number))) + (ConvertTo-Hex ([BitConverter]::GetBytes([int32]($Data.Length / 2)))) + $Data
}
function Terminal-Answer([string]$Nodes) {
    $length = $Nodes.Length / 2
    (Hx 'NOKXFT') + ('00' * 14) + (Be32 ($length + 8)) + (Node 0x10000 $Nodes)
}
$PublicId = 'A1B2C3D4E5F60718293A4B5C6D7E8F9001020304'
$RootKeyHash = '8C1DE1E2B6B0A5C3F1D8E4B7A6C5D4E3F2A1B0C9D8E7F6A5B4C3D2E1F0A9B8C7'
$TerminalGood = Terminal-Answer ((Node 1 '01000000') + (Node 3 $PublicId) + (Node 7 $RootKeyHash) + (Node 0x20 ''))
Variants 'flash-terminal' 'flash' (S terminal_response) ([ordered]@{
        'good'            = @($TerminalGood)
        'no-known-nodes'  = @(Terminal-Answer ((Node 2 'AABB') + (Node -5 'CC')))
        'one-byte-node'   = @(Terminal-Answer '00')
        'outer-length'    = @($TerminalGood.Substring(0, 0x14 * 2) + '00000001' + $TerminalGood.Substring(0x18 * 2))
        'inner-length'    = @($TerminalGood.Substring(0, 0x1C * 2) + '01000000' + $TerminalGood.Substring(0x20 * 2))
        'other-root'      = @($TerminalGood.Substring(0, 0x18 * 2) + '00000200' + $TerminalGood.Substring(0x1C * 2))
        'node-cut'        = @(Terminal-Answer ((Node 3 $PublicId) + '07000000' + '40000000' + 'AABBCCDD'))
        'node-header-cut' = @(Terminal-Answer ((Node 3 $PublicId) + '070000'))
        'node-negative'   = @(Terminal-Answer ((Node 3 $PublicId) + '07000000' + 'FFFFFFFF' + 'AABBCCDD'))
        'node-twice'      = @(Terminal-Answer ((Node 3 $PublicId) + (Node 3 'AA')))
        'short-32'        = @($TerminalGood.Substring(0, 64))
        'unknown-command' = @($NOKU)
        'no-answer'       = @()
    })

# ---------------------------------------------------------------------------
# Flash application: commands
# ---------------------------------------------------------------------------

function Bytes([string]$Hex) { , [byte[]](ConvertFrom-Hex $Hex) }
function Ascii([string]$Text) { , [Text.Encoding]::ASCII.GetBytes($Text) }

Variants 'flash-write-param' 'flash' (S write_param @{ name = 'UBF'; value = (Ascii 'Y') }) ([ordered]@{
        'good'            = @(Ok 'NOKXFW')
        'refused'         = @(Code 'NOKXFW' 0x0008)
        'unknown-command' = @($NOKU)
        'short-3'         = @('4E4F4B')
        'short-7'         = @((Hx 'NOKXFW') + '00')
        'no-answer'       = @()
    })
# A value that is longer than the name does not fit in the request of the
# original, which throws before it sends anything. The port sends it.
Scenario 'flash-write-param-shapes' 'flash' @((Ok 'NOKXFW'), (Ok 'NOKXFW'), (Ok 'NOKXFW'), (Ok 'NOKXFW')) @(
    (S write_param @{ name = 'UBF'; value = (Ascii 'M') }), (S write_param @{ name = 'ABCD'; value = (Bytes '') }),
    (S write_param @{ name = 'ABCD'; value = (Bytes '01020304') }), (S write_param @{ name = ''; value = (Bytes '') }),
    (S write_param @{ name = 'FIVE5'; value = (Bytes '01') }),
    (S write_param @{ name = 'AB'; value = (Bytes '010203'); port_differs = 'the original cannot send a value that is longer than the name' }))

Variants 'flash-mass-storage' 'flash' (S reset_to_mass_storage_mode) $massStorageCases

$flashAnswers = {
    param([string]$Signature)
    [ordered]@{
        'good'            = @(Ok $Signature)
        'refused-1003'    = @(Code $Signature 0x1003)
        'refused-unknown' = @(Code $Signature 0xBEEF)
        'unknown-command' = @($NOKU)
        'short-7'         = @((Hx $Signature).PadRight(14, '0'))
        'empty'           = @('')
        'no-answer'       = @()
    }
}
$SmallHeader = New-Bytes 0x60 11
$SmallChunk = New-Bytes 0x200 12
Variants 'flash-header-v1' 'flash' (S send_ffu_header_v1 @{ header = $SmallHeader; options = 0 }) (& $flashAnswers 'NOKXFS')
Variants 'flash-header-v2' 'flash' (S send_ffu_header_v2 @{ total = 0x180; offset = 0x60; header = $SmallHeader; options = 0 }) (& $flashAnswers 'NOKXFS')
Variants 'flash-payload-v1' 'flash' (S send_ffu_payload_v1 @{ payload = $SmallChunk; progress = 50; options = 0 }) (& $flashAnswers 'NOKXFS')
Variants 'flash-payload-v2' 'flash' (S send_ffu_payload_v2 @{ payload = $SmallChunk; progress = 50; options = 0 }) (& $flashAnswers 'NOKXFS')
Scenario 'flash-message-options-and-progress' 'flash' (@(Ok 'NOKXFS') * 12) @(
    (S send_ffu_header_v1 @{ header = $SmallHeader; options = 0x0F }),
    (S send_ffu_header_v1 @{ header = (Bytes ''); options = 1 }),
    (S send_ffu_header_v2 @{ total = 0x60; offset = 0; header = $SmallHeader; options = 0x0A }),
    (S send_ffu_header_v2 @{ total = 0xFFFFFFFFL; offset = 0xFFFFFFF0L; header = (Bytes 'AA'); options = 0xFF }),
    (S send_ffu_payload_v1 @{ payload = $SmallChunk; progress = 0; options = 0 }),
    (S send_ffu_payload_v1 @{ payload = $SmallChunk; progress = 100; options = 1 }),
    (S send_ffu_payload_v1 @{ payload = (Bytes ''); progress = 300; options = 0x80 }),
    (S send_ffu_payload_v2 @{ payload = $SmallChunk; progress = 0; options = 0 }),
    (S send_ffu_payload_v2 @{ payload = $SmallChunk; progress = 100; options = 2 }),
    (S send_ffu_payload_v2 @{ payload = (New-Bytes 0x5000 13); progress = 255; options = 0x0F }),
    (S send_ffu_payload_v2 @{ payload = (Bytes '55'); progress = 256; options = 0 }))
# The request of the original is 0x20 bytes too small for the payload, so it
# throws before it sends anything.
Scenario 'flash-payload-v3-never-sent' 'flash' @((Ok 'NOKXFS')) @(
    (S send_ffu_payload_v3 @{ payload = $SmallChunk; index = 3; crc = 0xCAFEF00DL; progress = 10; options = 0;
            port_differs = 'the original cannot send this message at all' }),
    (S send_ffu_payload_v3 @{ payload = (Bytes ''); index = 0; crc = 0; progress = 0; options = 0;
            port_differs = 'the original cannot send this message at all' }))

Variants 'flash-backup-to-ram' 'flash' (S backup_partition_to_ram @{ name = 'MODEM_FSG' }) (& $flashAnswers 'NOKXFB')
Scenario 'flash-backup-to-ram-names' 'flash' (@(Ok 'NOKXFB') * 5) @(
    foreach ($name in @('modem_fs1', 'MODEM_FS2', 'Ssd', 'DPP', 'MODEM_FSG', 'EFIESP', '')) { S backup_partition_to_ram @{ name = $name } })

$MmosPart = New-Bytes 0x300 21
Variants 'flash-load-mmos' 'flash' (S load_mmos_binary @{ total = 0x12345; offset = 0x1000; skip_check = $false; part = $MmosPart }) (& $flashAnswers 'NOKXFL')
Scenario 'flash-load-mmos-shapes' 'flash' (@(Ok 'NOKXFL') * 3) @(
    (S load_mmos_binary @{ total = 0x300; offset = 0; skip_check = $true; part = $MmosPart }),
    (S load_mmos_binary @{ total = 0xFFFFFFFFL; offset = 0xFFFFFF00L; skip_check = $false; part = (Bytes '01') }),
    (S load_mmos_binary @{ total = 0; offset = 0; skip_check = $false; part = (Bytes '') }))

Variants 'flash-erase' 'flash' (S erase_partition @{ name = 'Data' }) (& $ignoredAnswers 'NOKXFP')
Scenario 'flash-erase-names' 'flash' (@(Ok 'NOKXFP') * 3) @(
    (S erase_partition @{ name = ('P' * 0x23) }), (S erase_partition @{ name = ('P' * 0x24) }), (S erase_partition @{ name = '' }),
    (S erase_partition @{ name = 'MODEM_FS1' }))

Variants 'flash-async-start' 'flash' (S start_async_flash) (& $ignoredAnswers 'NOKXFF')
Variants 'flash-async-end' 'flash' (S end_async_flash) (& $ignoredAnswers 'NOKXFF')
Variants 'flash-factory-reset' 'flash' (S factory_reset) (& $ignoredAnswers 'NOKG')
Variants 'flash-shutdown' 'flash' (S shutdown) (& $ignoredAnswers 'NOKZ')
Scenario 'flash-reset-phone' 'flash' @() @((S reset_phone))
Scenario 'flash-phone-info-app-legacy' 'flash' @() @((S switch_to_phone_info_app_legacy))

$flashKeyCases = [ordered]@{}
foreach ($suffix in $keyCases.Keys) { $flashKeyCases[$suffix] = @($keyCases[$suffix] | ForEach-Object { if ($null -ne $_) { $_ -replace '^4E4F4B58424B', '4E4F4B58464B' } }) }
Variants 'flash-keys-engineering' 'flash' (S provision_secure_boot_keys @{ key_type = 1 }) $flashKeyCases
Variants 'flash-keys-retail' 'flash' (S provision_secure_boot_keys @{ key_type = 0 }) ([ordered]@{ 'good' = @((Ok 'NOKXFK') + '0000') })

# Every error code that the original has a text for, and some that it has not.
Scenario 'flash-error-texts' 'flash' @() @(
    foreach ($code in @(0x0001, 0x0002, 0x0004, 0x0008, 0x0009, 0x000D, 0x000E, 0x000F, 0x0010, 0x0012, 0x0013, 0x1000, 0x1001, 0x1003,
            0x1004, 0x1005, 0x1006, 0x1007, 0x1008, 0x100B, 0x1100, 0x1101, 0x1102, 0x1103, 0x1104, 0x1105, 0x1106, 0x1202, 0x1203,
            0x1204, 0x1301, 0x1302, 0x1303, 0x1304, 0x1305, 0x1306, 0x1307, 0x0003, 0x1002, 0x1201, 0xFFFF, 0x12345, 0x7FFFFFFF, -1)) {
        S flash_error_text @{ code = $code }
    })

# Raw sectors.
$Sector = New-Bytes 0x200 31
Variants 'flash-sectors' 'flash' (S flash_sectors @{ start = 0x6000; data = $Sector; progress = 42 }) ([ordered]@{
        'good'            = @(Ok 'NOKF')
        'refused'         = @(Code 'NOKF' 0x0004)
        'unknown-command' = @($NOKU)
        'empty'           = @('')
        'no-answer'       = @()
    })
Scenario 'flash-sectors-shapes' 'flash' (@(Ok 'NOKF') * 5) @(
    (S flash_sectors @{ start = 0; data = (New-Bytes 0x600 32); progress = 0 }),
    (S flash_sectors @{ start = 0xFFFFFFFFL; data = (New-Bytes 0x333 33); progress = 100 }),
    (S flash_sectors @{ start = 1; data = (Bytes ''); progress = 300 }),
    (S flash_sectors @{ start = 0x8000; data = (New-Bytes 0x2000 34); progress = -1 }),
    (S flash_sectors @{ start = 2; data = (New-Bytes 0x1FF 35); progress = 7 }))

# The partition table.
$GptWithMbr = [byte[]]::new(0x4400)
$GptSectors.CopyTo($GptWithMbr, 0x200)
Variants 'flash-write-gpt' 'flash' (S write_gpt @{ gpt = $GptSectors }) ([ordered]@{
        'unlocked'        = @($SsUnlocked, (Ok 'NOKF'))
        'no-secure-ffu'   = @($SsNoSecureFfu, (Ok 'NOKF'))
        'locked'          = @($SsLocked, (Ok 'NOKF'))
        'state-unknown'   = @($NOKU, (Ok 'NOKF'))
        'state-no-answer' = @($null, (Ok 'NOKF'))
        'state-cut'       = @((Param-Answer '000101'), (Ok 'NOKF'))
        'flash-no-answer' = @($SsUnlocked)
        'flash-refused'   = @($SsUnlocked, (Code 'NOKF' 0x0012))
    })
Scenario 'flash-write-gpt-shapes' 'flash' @($SsUnlocked, (Ok 'NOKF'), (Ok 'NOKF')) @(
    (S write_gpt @{ gpt = $GptWithMbr }), (S write_gpt @{ gpt = (New-GptSectors @()) }), (S write_gpt @{ gpt = $GptSectors }))

# The manufacturing operating system, in parts as large as the write buffer.
$MmosInfo = Flash-Info -WriteBuffer 0x1000
$Mmos = New-Bytes 0x2800 41
Variants 'flash-mmos' 'flash' (S flash_mmos @{ image = $Mmos; progress_total = 3 }) ([ordered]@{
        'good'             = @($MmosInfo, $Fver, $Rrkh) + (@(Ok 'NOKXFL') * 3) + @((Ok 'NOKXCB'))
        'no-parameters'    = @($MmosInfo, $null, $null) + (@(Ok 'NOKXFL') * 3) + @((Ok 'NOKXCB'))
        'not-supported'    = @((Flash-Info -WriteBuffer 0x1000 -Mmos 0), $Fver, $Rrkh)
        'no-write-buffer'  = @((Flash-Info -WriteBuffer 0), $Fver, $Rrkh)
        'part-refused'     = @($MmosInfo, $Fver, $Rrkh, (Ok 'NOKXFL'), (Code 'NOKXFL' 0x0001))
        'part-no-answer'   = @($MmosInfo, $Fver, $Rrkh, (Ok 'NOKXFL'), (Ok 'NOKXFL'))
        'part-short'       = @($MmosInfo, $Fver, $Rrkh, ((Hx 'NOKXFL') + '00'))
        'switch-refused'   = @($MmosInfo, $Fver, $Rrkh) + (@(Ok 'NOKXFL') * 3) + @((Code 'NOKXCB' 0x0008))
        'switch-no-answer' = @($MmosInfo, $Fver, $Rrkh) + (@(Ok 'NOKXFL') * 3)
        'info-unknown'     = @($NOKU, $Fver, $Rrkh)
        'info-no-answer'   = @()
    })
Scenario 'flash-mmos-whole-parts' 'flash' (@($MmosInfo, $Fver, $Rrkh) + (@(Ok 'NOKXFL') * 2) + @((Ok 'NOKXCB'))) @(
    (S flash_mmos @{ image = (New-Bytes 0x2000 42); progress_total = 2 }))
Scenario 'flash-mmos-smaller-than-buffer' 'flash' (@($MmosInfo, $Fver, $Rrkh) + (@(Ok 'NOKXFL') * 1) + @((Ok 'NOKXCB'))) @(
    (S flash_mmos @{ image = (New-Bytes 0x7FF 43); progress_total = 10 }))
Scenario 'flash-mmos-empty' 'flash' (@($MmosInfo, $Fver, $Rrkh) + @((Ok 'NOKXCB'))) @(
    (S flash_mmos @{ image = (Bytes ''); progress_total = 1 }))
Scenario 'flash-mmos-large-parts' 'flash' (@((Flash-Info -WriteBuffer 0x100000), $Fver, $Rrkh) + (@(Ok 'NOKXFL') * 3) + @((Ok 'NOKXCB'))) @(
    (S flash_mmos @{ image = (New-Bytes 0x280123 44); progress_total = 3 }))
Scenario 'flash-mmos-after-info' 'flash' (@($MmosInfo, $Fver, $Rrkh) + (@(Ok 'NOKXFL') * 3) + @((Ok 'NOKXCB'))) @(
    (S read_phone_info @{ extended = $true }), (S flash_mmos @{ image = $Mmos; progress_total = 7 }))
# Without a counter the original crashes before it sends the first part. The
# port takes none.
Scenario 'flash-mmos-without-counter' 'flash' (@($MmosInfo, $Fver, $Rrkh) + (@(Ok 'NOKXFL') * 3) + @((Ok 'NOKXCB'))) @(
    (S flash_mmos @{ image = $Mmos; progress_total = $null; port_differs = 'the original crashes without a counter' }))

# A whole FFU image. Seven chunks of payload: two with the table, five of data.
$Ffu = New-SyntheticFfu 5
$FfuNoData = New-SyntheticFfu 0
$ffuStep = { param($Arguments = @{}) S flash_ffu (Merge @{ ffu = $Ffu; reset = $true; options = 0; progress_total = 7 } $Arguments) }
$v1Info = Flash-Info -Mask 0x01 -WriteBuffer 0
$v2Info = Flash-Info -Mask 0x05 -WriteBuffer 0xC000
$oks = { param([int]$Count) @(Ok 'NOKXFS') * $Count }
Variants 'flash-ffu-v1' 'flash' (& $ffuStep) ([ordered]@{
        'good'             = @($v1Info, $Fver, $Rrkh) + (& $oks 8)
        'no-parameters'    = @($v1Info, $null, $NOKU) + (& $oks 8)
        'async-as-well'    = @((Flash-Info -Mask 0x1B -WriteBuffer 0xC000), $Fver, $Rrkh) + (& $oks 8)
        'header-refused'   = @($v1Info, $Fver, $Rrkh, (Code 'NOKXFS' 0x1106))
        'header-no-answer' = @($v1Info, $Fver, $Rrkh)
        'header-short'     = @($v1Info, $Fver, $Rrkh, (Hx 'NOKXFS'))
        'chunk-refused'    = @($v1Info, $Fver, $Rrkh) + (& $oks 3) + @((Code 'NOKXFS' 0x1003))
        'chunk-no-answer'  = @($v1Info, $Fver, $Rrkh) + (& $oks 5)
        'chunk-unknown'    = @($v1Info, $Fver, $Rrkh) + (& $oks 2) + @($NOKU)
        'not-supported'    = @((Flash-Info -Mask 0x1A), $Fver, $Rrkh)
        'no-mask'          = @((Info-Answer 2 @(1, 0, 1, 0) @()), $Fver, $Rrkh)
        'info-unknown'     = @($NOKU, $Fver, $Rrkh)
        'info-no-answer'   = @()
    })
Variants 'flash-ffu-v2' 'flash' (& $ffuStep) ([ordered]@{
        'three-chunks'      = @($v2Info, $Fver, $Rrkh) + (& $oks 4)
        'only-v2'           = @((Flash-Info -Mask 0x04 -WriteBuffer 0x10000), $Fver, $Rrkh) + (& $oks 3)
        'one-chunk'         = @((Flash-Info -Mask 0x1F -WriteBuffer 0x4000), $Fver, $Rrkh) + (& $oks 8)
        'all-at-once'       = @((Flash-Info -Mask 0x05 -WriteBuffer 0x100000), $Fver, $Rrkh) + (& $oks 2)
        'exactly-all'       = @((Flash-Info -Mask 0x05 -WriteBuffer 0x1C000), $Fver, $Rrkh) + (& $oks 2)
        'odd-write-buffer'  = @((Flash-Info -Mask 0x05 -WriteBuffer 0x5000), $Fver, $Rrkh) + (& $oks 7)
        'half-chunks'       = @((Flash-Info -Mask 0x05 -WriteBuffer 0x2000), $Fver, $Rrkh) + (& $oks 15)
        'payload-refused'   = @($v2Info, $Fver, $Rrkh) + (& $oks 2) + @((Code 'NOKXFS' 0x100B))
        'payload-no-answer' = @($v2Info, $Fver, $Rrkh) + (& $oks 3)
    })
# A phone that takes version 2 of the protocol and says that its write buffer
# holds nothing: the original sends empty messages for as long as the phone
# answers. The port does not start.
Scenario 'flash-ffu-v2-no-write-buffer' 'flash' (@((Flash-Info -Mask 0x05 -WriteBuffer 0), $Fver, $Rrkh) + (& $oks 4)) @(
    (& $ffuStep @{ port_differs = 'the original sends empty messages for as long as the phone answers' }))
Scenario 'flash-ffu-no-reset' 'flash' (@($v2Info, $Fver, $Rrkh) + (& $oks 4)) @((& $ffuStep @{ reset = $false }))
Scenario 'flash-ffu-options' 'flash' (@($v1Info, $Fver, $Rrkh) + (& $oks 8)) @((& $ffuStep @{ options = 0x0F; reset = $false }))
Scenario 'flash-ffu-without-counter' 'flash' (@($v2Info, $Fver, $Rrkh) + (& $oks 4)) @((& $ffuStep @{ progress_total = $null }))
Scenario 'flash-ffu-v2-options' 'flash' (@($v2Info, $Fver, $Rrkh) + (& $oks 4)) @((& $ffuStep @{ options = 0x05 }))
# The overloads without a counter: of an image file and of an opened image.
Scenario 'flash-ffu-from-a-file' 'flash' (@($v2Info, $Fver, $Rrkh) + (& $oks 4)) @(
    (& $ffuStep @{ overload = 'path'; progress_total = $null; options = 0x02 }))
Scenario 'flash-ffu-of-an-opened-image' 'flash' (@($v1Info, $Fver, $Rrkh) + (& $oks 8)) @(
    (& $ffuStep @{ overload = 'image'; progress_total = $null; reset = $false }))
Scenario 'flash-ffu-counter-of-a-larger-job' 'flash' (@($v1Info, $Fver, $Rrkh) + (& $oks 8)) @((& $ffuStep @{ progress_total = 1000 }))
Scenario 'flash-ffu-without-data' 'flash' (@($v2Info, $Fver, $Rrkh) + (& $oks 2)) @(
    (S flash_ffu @{ ffu = $FfuNoData; reset = $true; options = 0; progress_total = 2 }))
Scenario 'flash-ffu-after-info' 'flash' (@($v2Info, $Fver, $Rrkh) + (& $oks 8)) @(
    (S read_phone_info @{ extended = $true }), (& $ffuStep @{ reset = $false }), (& $ffuStep))
# An image that was only downloaded in part: the headers and the table are
# there, the data is not. The original refuses it before it sends anything.
$partialPath = [IO.Path]::Combine($WorkDir, 'source.ffupart')
$parts = [Collections.Generic.List[ValueTuple[long, byte[]]]]::new()
$parts.Add([ValueTuple[long, byte[]]]::new(0L, [byte[]]$Ffu[0..(5 * 0x4000 - 1)]))
[void](Invoke-Static 'WPinternals.PartialFfu' 'Write' @($partialPath, [long]$Ffu.Length, $parts))
$PartialFfu = [IO.File]::ReadAllBytes($partialPath)
Scenario 'flash-ffu-partial-image' 'flash' (@($v2Info, $Fver, $Rrkh) + (& $oks 4)) @(
    (S flash_ffu @{ ffu = $PartialFfu; partial = $true; reset = $true; options = 0; progress_total = 7 }))

# Partition images, in messages of 2 MiB.
$rawStep = {
    param($Arguments = @{})
    S flash_raw_partition (Merge @{ gpt = $GptSectors; partition = 'SBL1'; image = $SmallImage; via = 'buffer'; progress_total = 3 } $Arguments)
}
$SmallImage = New-Bytes 0x600 51
$noks = { param([int]$Count) @(Ok 'NOKF') * $Count }
Variants 'flash-raw-partition' 'flash' (& $rawStep) ([ordered]@{
        'unlocked'        = @($SsUnlocked, (Ok 'NOKF'))
        'authenticated'   = @($SsAuthenticated, (Ok 'NOKF'))
        'locked'          = @($SsLocked, (Ok 'NOKF'))
        'state-unknown'   = @($NOKU, (Ok 'NOKF'))
        'state-no-answer' = @($null, (Ok 'NOKF'))
        'state-cut'       = @((Param-Answer '00'), (Ok 'NOKF'))
        'flash-refused'   = @($SsUnlocked, (Code 'NOKF' 0x0004))
        'flash-no-answer' = @($SsUnlocked)
    })
foreach ($via in @('stream', 'path', 'path_plain', 'path_callback')) {
    Scenario "flash-raw-partition-via-$($via -replace '_', '-')" 'flash' @($SsUnlocked, (Ok 'NOKF')) @(
        (& $rawStep @{ via = $via; progress_total = $(if ($via -in 'path_plain', 'path_callback') { $null } else { 3 }) }))
}
$BigImage = New-Bytes (2 * 0x200000 + 0x1200) 52
Scenario 'flash-raw-partition-three-messages' 'flash' (@($SsUnlocked) + (& $noks 3)) @(
    (& $rawStep @{ partition = 'UEFI'; image = $BigImage; progress_total = 0x2009 }))
Scenario 'flash-raw-partition-three-messages-callback' 'flash' (@($SsUnlocked) + (& $noks 3)) @(
    (& $rawStep @{ partition = 'UEFI'; image = $BigImage; via = 'path_callback'; progress_total = $null }))
Scenario 'flash-raw-partition-three-messages-no-counter' 'flash' (@($SsUnlocked) + (& $noks 3)) @(
    (& $rawStep @{ partition = 'UEFI'; image = $BigImage; via = 'stream'; progress_total = $null }))
Scenario 'flash-raw-partition-counter-runs-over' 'flash' (@($SsUnlocked) + (& $noks 3)) @(
    (& $rawStep @{ partition = 'UEFI'; image = $BigImage; progress_total = 0x800 }))
Scenario 'flash-raw-partition-counter-of-a-larger-job' 'flash' (@($SsUnlocked) + (& $noks 4)) @(
    (& $rawStep @{ partition = 'UEFI'; image = $BigImage; progress_total = 0x10000 }), (& $rawStep @{ progress_total = 0x10000 }))
$TwoMessages = New-Bytes (2 * 0x200000) 53
Scenario 'flash-raw-partition-ends-with-a-full-message' 'flash' (@($SsUnlocked) + (& $noks 2)) @(
    (& $rawStep @{ partition = 'UEFI'; image = $TwoMessages; progress_total = 0x2000 }))
Scenario 'flash-raw-partition-second-message-lost' 'flash' (@($SsUnlocked) + (& $noks 1)) @(
    (& $rawStep @{ partition = 'UEFI'; image = $BigImage; progress_total = 0x2009 }))
Scenario 'flash-raw-partition-fills-the-partition' 'flash' (@($SsUnlocked) + (& $noks 1)) @(
    (& $rawStep @{ image = (New-Bytes 0x20000 54) }))
Scenario 'flash-raw-partition-too-large' 'flash' (@($SsUnlocked) + (& $noks 1)) @(
    (& $rawStep @{ image = (New-Bytes 0x20001 55) }), (& $rawStep @{ partition = 'TINY'; image = (New-Bytes 0x201 56) }))
Scenario 'flash-raw-partition-odd-sizes' 'flash' (@($SsUnlocked) + (& $noks 3)) @(
    (& $rawStep @{ image = (New-Bytes 0x333 57) }), (& $rawStep @{ image = (Bytes '') }), (& $rawStep @{ image = (Bytes 'AA') }),
    (& $rawStep @{ partition = 'TINY'; image = (New-Bytes 0x200 58) }))
Scenario 'flash-raw-partition-names' 'flash' (@($SsUnlocked) + (& $noks 2)) @(
    (& $rawStep @{ partition = 'sbl1' }), (& $rawStep @{ partition = 'NOPE' }), (& $rawStep @{ partition = '' }), (& $rawStep @{ partition = 'Data' }))
# Without a table at hand the original reads it from the phone first.
foreach ($via in @('buffer', 'stream', 'path', 'path_plain', 'path_callback')) {
    Scenario "flash-raw-partition-reads-table-via-$($via -replace '_', '-')" 'flash' @($FlashV2, $GptAnswer, $SsUnlocked, (Ok 'NOKF')) @(
        (& $rawStep @{ gpt = $null; via = $via; progress_total = $(if ($via -in 'path_plain', 'path_callback') { $null } else { 3 }) }))
}
Variants 'flash-raw-partition-reads-table' 'flash' (& $rawStep @{ gpt = $null }) ([ordered]@{
        'locked-info'    = @($FlashLocked, $GptAnswer, $SsUnlocked, (Ok 'NOKF'))
        'locked-state'   = @($FlashV2, $GptAnswer, $SsLocked, (Ok 'NOKF'))
        'table-refused'  = @($FlashV2, (Gpt-Answer $GptSectors -Code 0x0012), $SsUnlocked, (Ok 'NOKF'))
        'table-missing'  = @($FlashV2)
    })
# A compressed image, as the original writes them when it makes a backup: a
# header with the length and a gzip stream.
function New-CompressedImage([byte[]]$Raw) {
    $out = [IO.MemoryStream]::new()
    $out.WriteByte(0xFF)
    $signature = [Text.Encoding]::ASCII.GetBytes('CompressedPartition')
    $out.Write($signature, 0, $signature.Length)
    $out.WriteByte(0)
    $out.Write([BitConverter]::GetBytes([uint32]1), 0, 4)
    $out.Write([BitConverter]::GetBytes([uint32]($signature.Length + 2 + 0x10)), 0, 4)
    $out.Write([BitConverter]::GetBytes([uint64]$Raw.Length), 0, 8)
    $gzip = [IO.Compression.GZipStream]::new($out, [IO.Compression.CompressionLevel]::Optimal, $true)
    $gzip.Write($Raw, 0, $Raw.Length)
    $gzip.Dispose()
    , $out.ToArray()
}
$Compressible = [byte[]]::new(0x1400)
for ($i = 0; $i -lt $Compressible.Length; $i++) { $Compressible[$i] = ($i % 251) -bxor ($i -shr 8) }
$TooLargeUnpacked = [byte[]]::new(0x20200)
Scenario 'flash-raw-partition-compressed' 'flash' (@($SsUnlocked) + (& $noks 2)) @(
    (& $rawStep @{ image = (New-CompressedImage $Compressible); unpacked_length = $Compressible.Length }),
    (& $rawStep @{ image = (New-CompressedImage $Compressible); via = 'path'; unpacked_length = $Compressible.Length }),
    (& $rawStep @{ image = (New-CompressedImage $TooLargeUnpacked); unpacked_length = $TooLargeUnpacked.Length }))

# An image that hardly shrinks comes out of the unpacker of the original in
# pieces of a few kilobytes. The original takes the first piece for the whole
# image: it writes that piece and reports success. The port unpacks all of it,
# so it cannot repeat this step on the wire; "unpacked" is what has to arrive.
$Unshrinkable = New-Bytes 0x20000 59
Scenario 'flash-raw-partition-compressed-cut-off' 'flash' (@($SsUnlocked) + (& $noks 1)) @(
    (& $rawStep @{ image = (New-CompressedImage $Unshrinkable); unpacked_length = $Unshrinkable.Length; unpacked = $Unshrinkable
            port_differs = 'the original stops after the first piece that its unpacker hands out' }))

Scenario 'flash-shared-commands' 'flash' @((Hx 'NOKI'), $FlashV2, (Ok 'NOKXCB'), (Hx 'NOKD'), $FlashV2, (Hx 'NOKD')) @(
    (S hello), (S switch_to_boot_manager), (S read_phone_info @{ extended = $false }), (S disable_reboot_timeout), (S read_phone_info_common))

# ---------------------------------------------------------------------------
# Headers of a real image, when the repository of the tool has one
# ---------------------------------------------------------------------------

$realFfu = Get-ChildItem -Path 'C:\ProgramData\WPinternals\Repository\*\*.ffu' -ErrorAction Ignore | Sort-Object Length | Select-Object -First 1
if ($realFfu) {
    $ffu = New-Model 'WPinternals.FFU' @($realFfu.FullName)
    $realTable = [byte[]](Get-Member2 (Get-Member2 $ffu 'GPT') 'GPTBuffer')
    Scenario 'real-partition-table' 'flash' @($FlashV2, (Gpt-Answer $realTable), $SsUnlocked, (Ok 'NOKF'), (Ok 'NOKF')) @(
        (S read_gpt), (S write_gpt @{ gpt = $realTable }),
        (S flash_raw_partition @{ gpt = $realTable; partition = 'UEFI'; image = (New-Bytes 0x4000 61); via = 'buffer'; progress_total = 0x20 }))
    Scenario 'real-partition-table-bootmgr' 'bootmgr' @((Gpt-Answer $realTable), (Gpt-Answer $realTable)) @(
        (S read_gpt), (S gpt_chunk @{ size = 0x4400 }))

    $headerSize = [int](Get-Member2 $ffu 'HeaderSize')
    $realHeader = [byte[]]::new($headerSize)
    $stream = [IO.File]::OpenRead($realFfu.FullName)
    try { [void]$stream.Read($realHeader, 0, $headerSize) } finally { $stream.Dispose() }
    Scenario 'real-ffu-headers' 'flash' @((Ok 'NOKXFS'), (Ok 'NOKXFS')) @(
        (S send_ffu_header_v1 @{ header = $realHeader; options = 0 }),
        (S send_ffu_header_v2 @{ total = $headerSize; offset = 0; header = $realHeader; options = 0 }))
} else {
    Write-Host '  (no FFU image in the repository: the scenarios with real headers are left out)'
}

# ---------------------------------------------------------------------------
# The counter of the original, without a phone
# ---------------------------------------------------------------------------

foreach ($case in @(
        @{ name = 'progress-thirds'; total = 3; steps = @(1, 1, 1, 1, 3) },
        @{ name = 'progress-sectors'; total = 0x2009; steps = @(0x1000, 0x1000, 0x1000, 0, 0x1000) },
        @{ name = 'progress-large'; total = 0x3A3E000; steps = @(1, 0x1000, 0x1D1F000, 0x1D1E000, 0xFFF, 1) },
        @{ name = 'progress-one'; total = 1; steps = @(0, 1, 20, 1000) }
    )) {
    $devicePath = Register-FakePhone
    Save-UsbScenario -Name $case.name -Call 'progress' -Arguments ([ordered]@{ total = $case.total; steps = $case.steps }) -Path $devicePath -Body {
        $updater = New-Updater $case.total
        $states = foreach ($step in $case.steps) {
            [void](Invoke-Model $updater 'IncreaseProgress' @([uint64]$step))
            Get-UpdaterRecord $updater
        }
        , @($states)
    }
    $script:ScenarioCount++
}

Write-Host "$($script:ScenarioCount) scenarios"
