<#
.SYNOPSIS
    Records how the original code talks to the Unified Flashing Platform (UFP)
    application of a phone: UnifiedFlashingPlatform.UnifiedFlashingPlatformModel.

.DESCRIPTION
    A scenario is one call of the Rust port; "call" is the name of the method of
    ms_ufp::Ufp and "args" holds its arguments. "result" is what the original
    returned. Three more members of "args" say where the port does something
    else than the original on purpose:

        rust_error    the error of the port where the original returns null or a
                      default, crashes or throws: the name of a variant of
                      ms_ufp::Error, with the code for Rejected.
        rust_result   what the port returns where that is not what the original
                      returns, or where the original fails and the port does
                      not.
        port_refuses  the port refuses the call before it sends anything; the
                      transcript shows what the original sends.
        original_sends_nothing
                      the original fails before it sends anything, whatever
                      its arguments are; there is nothing to compare.

    The answers of the phone are made up. Where the original reads a field, the
    answer has it at that place; the bytes that the original skips are a guess.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle')
)

. (Join-Path $PSScriptRoot '..\usb-common.ps1')
Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'ms-ufp'

$UfpModel = 'UnifiedFlashingPlatform.UnifiedFlashingPlatformModel'
$OutDir = [IO.Path]::GetFullPath($Out)

# ---------------------------------------------------------------------------
# Bytes as hex strings. PowerShell takes arrays apart when they pass through
# an expression, so everything is put together as text.
# ---------------------------------------------------------------------------

function Hx([string]$Text) { ConvertTo-Hex ([Text.Encoding]::ASCII.GetBytes($Text)) }
function Hw([string]$Text) { ConvertTo-Hex ([Text.Encoding]::Unicode.GetBytes($Text)) }
function B16([int]$Value) { '{0:X4}' -f $Value }
function B32([uint32]$Value) { '{0:X8}' -f $Value }
function B64([uint64]$Value) { '{0:X16}' -f $Value }
function L16([uint16]$Value) { ConvertTo-Hex ([BitConverter]::GetBytes($Value)) }
function L32([uint32]$Value) { ConvertTo-Hex ([BitConverter]::GetBytes($Value)) }
function L64([uint64]$Value) { ConvertTo-Hex ([BitConverter]::GetBytes($Value)) }
function Zero([int]$Count) { '00' * $Count }
function GuidHex([string]$Value) { ConvertTo-Hex (([Guid]$Value).ToByteArray()) }
function Clean([string]$Hex) { $Hex -replace '\s', '' }
function Size([string]$Hex) { [int]((Clean $Hex).Length / 2) }

# Writes hex at a place in a byte array.
function Put([byte[]]$Target, [int]$At, [string]$Hex) {
    $source = [Convert]::FromHexString((Clean $Hex))
    [Array]::Copy($source, 0, $Target, $At, $source.Length)
}

# A pattern that is not the same in any two places.
function Pattern([int]$Count, [int]$Seed) {
    $bytes = [byte[]]::new($Count)
    for ($i = 0; $i -lt $Count; $i++) { $bytes[$i] = ($i * 7 + ($i -shr 8) * 13 + $Seed) -band 0xFF }
    ConvertTo-Hex $bytes
}

# The answer to a parameter query. The original takes the length of the value
# from the byte at 0x10 and the value from 0x11.
function ParamAnswer([string]$Param, [string]$Value) {
    $value = Clean $Value
    (Hx 'NOKXFR') + '00' + (Hx $Param.PadRight(4, [char]0)) + '0000' + (B32 (Size $value)) + $value
}

$Unknown = Hx 'NOKU'

# ---------------------------------------------------------------------------
# One scenario: a phone with these answers, and one call of the original.
# -Do gets the model and returns the result as JSON data.
# ---------------------------------------------------------------------------

function Add-UfpScenario {
    param(
        [Parameter(Mandatory)][string]$Id,
        [Parameter(Mandatory)][string]$Operation,
        $With = [ordered]@{},
        [object[]]$Answers = @(),
        [byte[]]$Endpoints,
        [Parameter(Mandatory)][scriptblock]$Do
    )
    $device = if ($Endpoints) { Register-FakePhone -Reads $Answers -Pipes $Endpoints } else { Register-FakePhone -Reads $Answers }
    Save-UsbScenario -Name $Id -Call $Operation -Arguments $With -Path $device -Body {
        $ufp = New-Model $UfpModel @($device)
        try {
            & $Do $ufp
        } finally {
            $ufp.Dispose()
        }
    }
    $device
}

# The arguments of a scenario, with what the port does differently.
function With([Collections.IDictionary]$Values, [Collections.IDictionary]$Case) {
    $with = [ordered]@{}
    foreach ($key in $Values.Keys) { $with[$key] = $Values[$key] }
    foreach ($key in 'rust_error', 'rust_result', 'port_refuses', 'original_sends_nothing') {
        if ($Case.Contains($key)) { $with[$key] = $Case[$key] }
    }
    $with
}

# ---------------------------------------------------------------------------
# Which pipes the original uses: the last one of each direction.
# ---------------------------------------------------------------------------

foreach ($case in @(
        @{ id = 'pipes-two-pairs'; pipes = [byte[]](0x81, 0x01, 0x82, 0x02) },
        @{ id = 'pipes-out-first'; pipes = [byte[]](0x03, 0x83, 0x01, 0x81) },
        @{ id = 'pipes-three-in-one-out'; pipes = [byte[]](0x81, 0x02, 0x83, 0x84) }
    )) {
    [void](Add-UfpScenario -Id $case.id -Operation 'pipes' -With ([ordered]@{ pipes = @($case.pipes | ForEach-Object { [int]$_ }) }) `
            -Answers @(Hx 'NOKI') -Endpoints $case.pipes -Do {
            param($ufp)
            [void](Invoke-Model $ufp 'Hello')
            $events = [MadWizard.WinUSBNet.FakeUsb]::Transcript($device)
            [ordered]@{
                out_pipe = [int]($events | Where-Object Op -EQ 'write' | Select-Object -First 1).Pipe
                in_pipe  = [int]($events | Where-Object Op -EQ 'read' | Select-Object -First 1).Pipe
            }
        })
}

# A device without a pipe in one of the directions is refused when the model
# is made, before anything is sent. The port has no pipes to hand out for it.
foreach ($case in @(
        @{ id = 'pipes-in-only'; pipes = [byte[]](0x81, 0x82) },
        @{ id = 'pipes-out-only'; pipes = [byte[]](0x01, 0x02) }
    )) {
    [void](Add-UfpScenario -Id $case.id -Operation 'pipes' -With ([ordered]@{ pipes = @($case.pipes | ForEach-Object { [int]$_ }); rust_result = $null }) `
            -Endpoints $case.pipes -Do {
            param($ufp)
            throw 'the original accepted a device that lacks a pipe'
        })
}

# ---------------------------------------------------------------------------
# Raw requests.
# ---------------------------------------------------------------------------

foreach ($case in @(
        @{ id = 'execute-answered'; request = Hx 'NOKV'; answers = @((Hx 'NOKV') + '0002020002330000') },
        @{ id = 'execute-empty-answer'; request = (Hx 'NOKXFR') + '00' + (Hx 'EMS') + '00'; answers = @('') },
        @{ id = 'execute-no-answer'; request = Hx 'NOKXCBR'; answers = @(); rust_error = 'NoAnswer' }
    )) {
    [void](Add-UfpScenario -Id $case.id -Operation 'execute' -With (With ([ordered]@{ request = $case.request }) $case) -Answers $case.answers -Do {
            param($ufp)
            ConvertTo-Hex (Invoke-Model $ufp 'ExecuteRawMethod' (, (ConvertFrom-Hex $case.request)))
        })
}

[void](Add-UfpScenario -Id 'send' -Operation 'send' -With ([ordered]@{ request = Hx 'NOKXCBZ' }) -Do {
        param($ufp)
        [void](Invoke-Model $ufp 'ExecuteRawVoidMethod' (, (ConvertFrom-Hex (Hx 'NOKXCBZ'))))
    })

# ---------------------------------------------------------------------------
# Commands without arguments.
# ---------------------------------------------------------------------------

# With an answer that the original does not look at. "next" is what the port
# tells its caller to wait for; a phone that leaves may not answer any more.
foreach ($command in @(
        @{ op = 'relock'; method = 'Relock'; signature = 'NOKXFO' },
        @{ op = 'clear_screen'; method = 'ClearScreen'; signature = 'NOKXCC' },
        @{ op = 'mass_storage'; method = 'MassStorage'; signature = 'NOKM'; next = 'MassStorage' },
        @{ op = 'reboot'; method = 'RebootPhone'; signature = 'NOKXCBR'; next = 'Reboot' },
        @{ op = 'switch_to_ufp'; method = 'SwitchToUFP'; signature = 'NOKXCBU'; next = 'Ufp' },
        @{ op = 'continue_boot'; method = 'ContinueBoot'; signature = 'NOKXCBW'; next = 'OperatingSystem' }
    )) {
    $leaves = $command.Contains('next')
    foreach ($case in @(
            @{ id = 'answered'; answers = @((Hx $command.signature) + '0000') },
            @{ id = 'unknown-command'; answers = @($Unknown); rust_error = 'NotSupported' },
            @{ id = 'garbled-answer'; answers = @('FF00FF') },
            @{ id = 'empty-answer'; answers = @('') },
            @{ id = 'no-answer'; answers = @() }
        )) {
        if ($case.id -eq 'no-answer' -and -not $leaves) { $case.rust_error = 'NoAnswer' }
        $values = [ordered]@{}
        if ($leaves) { $values.next = $command.next }
        [void](Add-UfpScenario -Id "$($command.op -replace '_', '-')-$($case.id)" -Operation $command.op -With (With $values $case) -Answers $case.answers -Do {
                param($ufp)
                [void](Invoke-Model $ufp $command.method)
            })
    }
}

# Without an answer: the original does not read.
foreach ($command in @(
        @{ op = 'power_off'; method = 'PowerOff'; next = 'Off' },
        @{ op = 'transition_to_ufp_boot_app'; method = 'TransitionToUFPBootApp'; next = 'UfpBootApp' },
        @{ op = 'reset'; method = 'ResetPhone'; next = 'Reboot' },
        @{ op = 'shutdown'; method = 'Shutdown'; next = 'Off' },
        @{ op = 'telemetry_start'; method = 'TelemetryStart' },
        @{ op = 'telemetry_end'; method = 'TelemetryEnd' }
    )) {
    $values = [ordered]@{}
    if ($command.Contains('next')) { $values.next = $command.next }
    [void](Add-UfpScenario -Id ($command.op -replace '_', '-') -Operation $command.op -With $values -Do {
            param($ufp)
            [void](Invoke-Model $ufp $command.method)
        })
}

# NOKI
foreach ($case in @(
        @{ id = 'hello'; answers = @(Hx 'NOKI') },
        @{ id = 'hello-long-answer'; answers = @((Hx 'NOKI') + '0001') },
        @{ id = 'hello-unknown-command'; answers = @($Unknown); rust_error = 'NotSupported' },
        @{ id = 'hello-other-answer'; answers = @((Hx 'NOKXFR') + '0000'); rust_error = 'BadAnswer' },
        @{ id = 'hello-short-answer'; answers = @(Hx 'NO'); rust_error = 'BadAnswer' },
        @{ id = 'hello-empty-answer'; answers = @(''); rust_error = 'BadAnswer' },
        @{ id = 'hello-no-answer'; answers = @(); rust_error = 'NoAnswer' }
    )) {
    [void](Add-UfpScenario -Id $case.id -Operation 'hello' -With (With ([ordered]@{}) $case) -Answers $case.answers -Do {
            param($ufp)
            [void](Invoke-Model $ufp 'Hello')
        })
}

# NOKXCM
foreach ($case in @(
        @{ id = 'display-custom-message'; message = 'Flashing MainOS'; row = 3; answers = @((Hx 'NOKXCM') + '0000') },
        @{ id = 'display-custom-message-not-ascii'; message = "Villog$([char]0xF3) t$([char]0xE1)rol$([char]0xE1)s $([char]::ConvertFromUtf32(0x1F4F1))"; row = 0x0102; answers = @((Hx 'NOKXCM') + '0000') },
        @{ id = 'display-custom-message-empty'; message = ''; row = 0; answers = @((Hx 'NOKXCM') + '0000') },
        @{ id = 'display-custom-message-unknown-command'; message = 'Hello'; row = 1; answers = @($Unknown); rust_error = 'NotSupported' },
        @{ id = 'display-custom-message-no-answer'; message = 'Hello'; row = 1; answers = @(); rust_error = 'NoAnswer' }
    )) {
    [void](Add-UfpScenario -Id $case.id -Operation 'display_custom_message' -With (With ([ordered]@{ message = $case.message; row = $case.row }) $case) -Answers $case.answers -Do {
            param($ufp)
            [void](Invoke-Model $ufp 'DisplayCustomMessage' @([string]$case.message, [uint16]$case.row))
        })
}

# NOKXCE. The original takes the echo from offset 6 of the answer, although it
# puts the data at offset 10 of the request.
$echoData = Pattern 24 0x41
$echoLong = Pattern 6000 0x10
foreach ($case in @(
        @{ id = 'echo'; data = $echoData; answers = @((Hx 'NOKXCE') + $echoData) },
        @{ id = 'echo-of-the-whole-request'; data = $echoData; answers = @((Hx 'NOKXCE') + (B32 24) + $echoData) },
        @{ id = 'echo-long'; data = $echoLong; answers = @((Hx 'NOKXCE') + $echoLong) },
        @{ id = 'echo-nothing'; data = ''; answers = @(Hx 'NOKXCE') },
        @{ id = 'echo-short-answer'; data = $echoData; answers = @((Hx 'NOKXCE') + $echoData.Substring(0, 46)); rust_error = 'BadAnswer' },
        @{ id = 'echo-unknown-command'; data = $echoData; answers = @($Unknown); rust_error = 'NotSupported' },
        @{ id = 'echo-no-answer'; data = $echoData; answers = @(); rust_error = 'NoAnswer' }
    )) {
    [void](Add-UfpScenario -Id $case.id -Operation 'echo' -With (With ([ordered]@{ data = $case.data }) $case) -Answers $case.answers -Do {
            param($ufp)
            ConvertTo-Hex (Invoke-Model $ufp 'Echo' (, (ConvertFrom-Hex $case.data)))
        })
}

# ---------------------------------------------------------------------------
# Parameters, read by name.
# ---------------------------------------------------------------------------

$rootKeyHash = '0E4B9FA4A1C8B4B8E2B0D5E3C7F1A6D98B7C6D5E4F3A2B1C0D9E8F7A6B5C4D3E'
$publicId = '00000014' + '5A6B7C8D9EAFB0C1D2E3F405162738495A6B7C8D'
foreach ($case in @(
        @{ id = 'read-param-root-key-hash'; param = 'RRKH'; answers = @(ParamAnswer 'RRKH' $rootKeyHash) },
        @{ id = 'read-param-short-name'; param = 'EMS'; answers = @(ParamAnswer 'EMS' '03A3E000') },
        @{ id = 'read-param-two-letters'; param = 'SS'; answers = @(ParamAnswer 'SS' '0001010100000100') },
        @{ id = 'read-param-empty-value'; param = 'FO'; answers = @(ParamAnswer 'FO' '') },
        @{ id = 'read-param-longest-value'; param = 'SMBD'; answers = @(ParamAnswer 'SMBD' (Pattern 255 3)) },
        # The length is taken from one byte: 256 bytes read as none.
        @{ id = 'read-param-value-of-256-bytes'; param = 'SMBD'; answers = @(ParamAnswer 'SMBD' (Pattern 256 3)) },
        @{ id = 'read-param-more-after-the-value'; param = 'EMS'; answers = @((ParamAnswer 'EMS' '03A3E000') + 'DEADBEEF') },
        @{ id = 'read-param-unknown-command'; param = 'EMS'; answers = @($Unknown); rust_error = 'NotSupported' },
        @{ id = 'read-param-no-value'; param = 'XXXX'; answers = @((Hx 'NOKXFR') + '000000000000000008'); rust_error = 'NoValue' },
        @{ id = 'read-param-empty-answer'; param = 'EMS'; answers = @(''); rust_error = 'NoValue' },
        @{ id = 'read-param-ends-before-the-length'; param = 'EMS'; answers = @((ParamAnswer 'EMS' '').Substring(0, 32)); rust_error = 'BadAnswer' },
        @{ id = 'read-param-ends-inside-the-value'; param = 'EMS'; answers = @((ParamAnswer 'EMS' '03A3E000').Substring(0, 40)); rust_error = 'BadAnswer' },
        @{ id = 'read-param-no-answer'; param = 'EMS'; answers = @(); rust_error = 'NoAnswer' }
    )) {
    [void](Add-UfpScenario -Id $case.id -Operation 'read_param' -With (With ([ordered]@{ param = $case.param }) $case) -Answers $case.answers -Do {
            param($ufp)
            ConvertTo-Hex (Invoke-Model $ufp 'ReadParam' @([string]$case.param))
        })
}

foreach ($case in @(
        @{ id = 'read-string-param'; param = 'DPI'; answers = @(ParamAnswer 'DPI' ((Hx 'Microsoft.MSM8994.P6211') + '0000')) },
        @{ id = 'read-string-param-nuls-at-both-ends'; param = 'FVER'; answers = @(ParamAnswer 'FVER' ('00' + (Hx '01078.00053.16236.35035') + '00')) },
        @{ id = 'read-string-param-nul-inside'; param = 'BNFO'; answers = @(ParamAnswer 'BNFO' ((Hx 'UEFI') + '00' + (Hx '10586'))) },
        @{ id = 'read-string-param-not-ascii'; param = 'BNFO'; answers = @(ParamAnswer 'BNFO' ((Hx 'caf') + 'E9FF')) },
        @{ id = 'read-string-param-empty'; param = 'FO'; answers = @(ParamAnswer 'FO' '') },
        @{ id = 'read-string-param-no-answer'; param = 'DPI'; answers = @(); rust_error = 'NoAnswer' }
    )) {
    [void](Add-UfpScenario -Id $case.id -Operation 'read_string_param' -With (With ([ordered]@{ param = $case.param }) $case) -Answers $case.answers -Do {
            param($ufp)
            Invoke-Model $ufp 'ReadStringParam' @([string]$case.param)
        })
}

# What the view model of the original reads next to the platform ID. It drops
# the first four bytes of the public ID when there are more than four.
foreach ($case in @(
        @{ id = 'read-public-id'; op = 'read_public_id'; param = 'PID'; value = $publicId; rust_result = $publicId.Substring(8) },
        @{ id = 'read-public-id-too-short'; op = 'read_public_id'; param = 'PID'; value = '00000014'; rust_error = 'BadAnswer' },
        @{ id = 'read-root-key-hash'; op = 'read_root_key_hash'; param = 'RRKH'; value = $rootKeyHash }
    )) {
    [void](Add-UfpScenario -Id $case.id -Operation $case.op -With (With ([ordered]@{}) $case) -Answers @(ParamAnswer $case.param $case.value) -Do {
            param($ufp)
            ConvertTo-Hex (Invoke-Model $ufp 'ReadParam' @([string]$case.param))
        })
}

# ---------------------------------------------------------------------------
# Parameters with a reader of their own.
# ---------------------------------------------------------------------------

$targetingTexts = @('Microsoft Corporation', 'Lumia', 'Lumia 950 XL', 'RM-1085', 'RM-1085_15539', 'Microsoft', 'Cityman')
$targetingInfo = (($targetingTexts | ForEach-Object { B16 $_.Length }) -join '') + (($targetingTexts | ForEach-Object { Hx $_ }) -join '')

function ConvertFrom-TargetingInfo($info) {
    [ordered]@{
        manufacturer           = $info.Manufacturer
        family                 = $info.Family
        product_name           = $info.ProductName
        product_version        = $info.ProductVersion
        sku_number             = $info.SKUNumber
        baseboard_manufacturer = $info.BaseboardManufacturer
        baseboard_product      = $info.BaseboardProduct
    }
}

# A boot option of the firmware. The offsets count from the start of the option.
function BootOptionHex([int]$Index, [uint32]$Attributes, [int]$Number, [string]$Description, [string]$DevicePath, [string]$CommandLine) {
    $description = Hw "$Description`0"
    $devicePath = Hw "$DevicePath`0"
    $commandLine = if ($CommandLine) { Hw "$CommandLine`0" } else { '' }
    $descriptionAt = 15
    $devicePathAt = $descriptionAt + (Size $description)
    $commandLineAt = if ($CommandLine) { $devicePathAt + (Size $devicePath) } else { 0 }
    $total = $devicePathAt + (Size $devicePath) + (Size $commandLine)
    ('{0:X2}' -f $Index) + (B32 $Attributes) + (B16 $Number) + (B16 $descriptionAt) + (B16 $devicePathAt) + (B16 $commandLineAt) + (B16 $total) +
    $description + $devicePath + $commandLine
}

function ConvertFrom-BootOptions($options) {
    [ordered]@{
        options = @($options | ForEach-Object {
                [ordered]@{
                    boot_order_index           = [int]$_.BootOrderIndex
                    boot_option                = [int]$_.BootOption
                    attributes                 = [uint32]$_.Attributes
                    description                = $_.Description
                    device_path                = $_.DevicePath
                    command_line               = $_.CommandLine
                    description_string_offset  = [int]$_.DescriptionStringOffset
                    device_path_string_offset  = [int]$_.DevicePathStringOffset
                    command_line_string_offset = [int]$_.CommandLineStringOffset
                    total_size                 = [int]$_.TotalSize
                }
            })
    }
}

$bootOptions = (BootOptionHex 0 1 2 'Windows Boot Manager' 'HD(8,GPT,C0F2B1A4-6D0E-4C1B-9A52-3A7E0D7C1B11)/\EFI\Microsoft\Boot\bootmgfw.efi' 'WINDOWS') +
    (BootOptionHex 1 0x101 0 'BootShim' 'VenHw(B615F1F5-5088-43CD-809C-A16E52487D00)/\EFI\boot\BootShim.efi' '') +
    (BootOptionHex 2 9 5 'Developer Menu' 'Fv(1A2B3C4D-0000-0000-0000-000000000001)/DeveloperMenu.efi' '')
# The options start at 0x19: eight bytes after the place of a value.
$bootOptionsPrefix = (ParamAnswer 'UEBO' '') + (B32 3) + (B32 (Size $bootOptions))
$brokenBootOption = '00' + (B32 1) + (B16 2) + (B16 15) + (B16 19) + (B16 0) + (B16 40) + (Hw "A`0B`0")

$efiGlobal = '8be4df61-93ca-11d2-aa0d-00e098032b8c'
$logType = Get-ModelType 'UnifiedFlashingPlatform.DeviceLogType'
$modeType = Get-ModelType 'UnifiedFlashingPlatform.Mode'
$bootFile = '\Windows\System32\Boot\mobilestartup.efi'

$number = { param($r) $r }
$guid = { param($r) $r.ToString() }
$text = { param($r) [string]$r }

# cases: "value" is the value of the parameter; "answer" is a whole answer.
$readers = @(
    @{ op = 'read_app_type'; method = 'ReadAppType'; param = 'APPT'; convert = { param($r) "$r" }; cases = @(
            @{ id = 'uefi'; value = '01' },
            @{ id = 'none'; value = '00' },
            # The original only knows the UEFI application apart.
            @{ id = 'boot'; value = '02'; rust_result = 'BOOT' },
            @{ id = 'empty-value'; value = ''; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_reset_protection'; method = 'ReadResetProtection'; param = 'ATRP'; convert = { param($r) [ordered]@{
                is_reset_protection_enabled = $r.IsResetProtectionEnabled; major_version = $r.MajorVersion; minor_version = $r.MinorVersion }
        }; cases = @(
            @{ id = 'enabled'; value = '01' + (B32 2) + (B32 1) },
            @{ id = 'disabled'; value = '00' + (B32 0) + (B32 0) },
            @{ id = 'longer-value'; value = '01' + (B32 0x01020304) + (B32 0x05060708) + 'FFFF' },
            @{ id = 'short-value'; value = '01' + (B32 2) + '000000'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_bitlocker'; method = 'ReadBitlocker'; param = 'BITL'; convert = $number; cases = @(
            @{ id = 'on'; value = '01' },
            @{ id = 'off'; value = '00' },
            @{ id = 'empty-value'; value = ''; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_build_info'; method = 'ReadBuildInfo'; param = 'BNFO'; convert = $text; cases = @(
            @{ id = 'good'; value = (Hx 'Lumia UEFI 10586.11 (rel_wp) Sep 2 2016 02:35:23') + '00' }
        )
    },
    @{ op = 'read_current_boot_option'; method = 'ReadCurrentBootOption'; param = 'CUFO'; convert = $number; cases = @(
            @{ id = 'good'; value = '0002' },
            @{ id = 'wrong-length'; value = '000002'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_device_async_support'; method = 'ReadDeviceAsyncSupport'; param = "DAS`0"; convert = $number; cases = @(
            @{ id = 'yes'; value = '0001' },
            @{ id = 'no'; value = '0000' },
            @{ id = 'wrong-length'; value = '01'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_device_platform_id'; method = 'ReadDevicePlatformID'; param = "DPI`0"; convert = $text; cases = @(
            @{ id = 'good'; value = (Hx 'Microsoft.MSM8994.P6211') + '00' }
        )
    },
    @{ op = 'read_device_properties'; method = 'ReadDeviceProperties'; param = "DPR`0"; convert = $text; cases = @(
            @{ id = 'good'; value = (Hx 'OemDeviceName=RM-1085_15539;MobileOperator=000-88') + '00' }
        )
    },
    @{ op = 'read_device_target_info'; method = 'ReadDeviceTargetInfo'; param = "DTI`0"; convert = { param($r) ConvertFrom-TargetingInfo $r }; cases = @(
            @{ id = 'good'; value = $targetingInfo },
            @{ id = 'empty-texts'; value = Zero 14 },
            @{ id = 'cut-off'; value = $targetingInfo.Substring(0, $targetingInfo.Length - 6); rust_error = 'BadAnswer' },
            @{ id = 'no-lengths'; value = '0009'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_data_verify_speed'; method = 'ReadDataVerifySpeed'; param = 'DTSP'; convert = $number; cases = @(
            @{ id = 'good'; value = B32 41250 },
            @{ id = 'wrong-length'; value = '00A122'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_device_id'; method = 'ReadDeviceID'; param = "DUI`0"; convert = $guid; cases = @(
            @{ id = 'good'; value = GuidHex '6f1d2b3c-4a5e-4f60-8172-93a4b5c6d7e8' },
            @{ id = 'wrong-length'; value = (GuidHex '6f1d2b3c-4a5e-4f60-8172-93a4b5c6d7e8').Substring(2); rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_emmc_test_result'; method = 'ReadEmmcTestResult'; param = 'EMMT'; convert = $number; cases = @(
            @{ id = 'good'; value = B32 0 },
            @{ id = 'failed'; value = '80000007' }
        )
    },
    @{ op = 'read_emmc_size'; method = 'ReadEmmcSize'; param = "EMS`0"; convert = $number; cases = @(
            @{ id = 'good'; value = B32 0x03A3E000 },
            @{ id = 'wrong-length'; value = B64 0x03A3E000; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_emmc_write_speed'; method = 'ReadEmmcWriteSpeed'; param = 'EMWS'; convert = $number; cases = @(
            @{ id = 'good'; value = B32 23040 }
        )
    },
    @{ op = 'read_flash_app_info'; method = 'ReadFlashAppInfo'; param = "FAI`0"; convert = { param($r) [ordered]@{
                protocol_major_version = [int]$r.ProtocolMajorVersion; protocol_minor_version = [int]$r.ProtocolMinorVersion
                implementation_major_version = [int]$r.ImplementationMajorVersion; implementation_minor_version = [int]$r.ImplementationMinorVersion }
        }; cases = @(
            @{ id = 'good'; value = '0202000233' + '00' },
            @{ id = 'another-application'; value = '0102000233' + '00'; rust_error = 'BadAnswer' },
            @{ id = 'wrong-length'; value = '0202000233'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_flash_options'; method = 'ReadFlashOptions'; param = "FO`0`0"; convert = $text; cases = @(
            @{ id = 'good'; value = (Hx 'SkipPlatformIdCheck=0;SkipHash=0') + '00' }
        )
    },
    @{ op = 'read_flashing_status'; method = 'ReadFlashingStatus'; param = "FS`0`0"; convert = $number; cases = @(
            @{ id = 'good'; value = B32 0 },
            @{ id = 'failed'; value = B32 0x1003 }
        )
    },
    @{ op = 'read_secure_boot_status'; method = 'ReadSecureBootStatus'; param = 'GSBS'; convert = $number; cases = @(
            @{ id = 'on'; value = '01' },
            @{ id = 'off'; value = '00' },
            @{ id = 'empty-value'; value = ''; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_largest_memory_region'; method = 'ReadLargestMemoryRegion'; param = 'LGMR'; convert = $number; cases = @(
            @{ id = 'good'; value = B64 0x000000007E800000 },
            @{ id = 'above-32-bits'; value = B64 0x0000000123456789 },
            @{ id = 'wrong-length'; value = B32 0x7E800000; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_mac_address'; method = 'ReadMacAddress'; param = "MAC`0"; convert = $text; cases = @(
            @{ id = 'good'; value = (Hx '48-50-73-1a-2b-3c') + '00' }
        )
    },
    @{ op = 'read_processor_manufacturer'; method = 'ReadProcessorManufacturer'; param = "pm`0`0"; convert = $text; cases = @(
            @{ id = 'good'; value = (Hx 'QUALCOMM') + '00' }
        )
    },
    @{ op = 'read_sd_card_size'; method = 'ReadSDCardSize'; param = "SDS`0"; convert = $number; cases = @(
            @{ id = 'good'; value = B32 0x0773C000 },
            @{ id = 'no-card'; value = B32 0 }
        )
    },
    @{ op = 'read_serial_number'; method = 'ReadSerialNumber'; param = "SN`0`0"; convert = $guid; cases = @(
            @{ id = 'good'; value = GuidHex '00010203-0405-0607-0809-0a0b0c0d0e0f' },
            @{ id = 'wrong-length'; value = (GuidHex '00010203-0405-0607-0809-0a0b0c0d0e0f') + '00'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_size_of_system_memory'; method = 'ReadSizeOfSystemMemory'; param = 'SOSM'; convert = $number; cases = @(
            @{ id = 'good'; value = B64 0x00000000002DC6C0 },
            @{ id = 'wrong-length'; value = '002DC6C0'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_transfer_size'; method = 'ReadTransferSize'; param = "TS`0`0"; convert = $number; cases = @(
            @{ id = 'good'; value = B32 0x00240000 }
        )
    },
    @{ op = 'read_uefi_boot_flag'; method = 'ReadUEFIBootFlag'; param = "UBF`0"; convert = $text; cases = @(
            @{ id = 'good'; value = (Hx 'FFULoader') + '00' }
        )
    },
    @{ op = 'read_unlock_id'; method = 'ReadUnlockID'; param = 'UKID'; convert = { param($r) ConvertTo-Hex $r }; cases = @(
            @{ id = 'good'; value = Pattern 32 0x77 }
        )
    },
    @{ op = 'read_usb_speed'; method = 'ReadUSBSpeed'; param = 'USBS'; convert = { param($r) [ordered]@{
                current_usb_speed = [int]$r.CurrentUSBSpeed; max_usb_speed = [int]$r.MaxUSBSpeed }
        }; cases = @(
            @{ id = 'good'; value = '0203' },
            @{ id = 'wrong-length'; value = '02'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_write_buffer_size'; method = 'ReadWriteBufferSize'; param = "WBS`0"; convert = $number; cases = @(
            @{ id = 'good'; value = B32 0x00200000 }
        )
    },
    # The original reads these five as text and says that it does not know
    # their form. The port hands out the bytes.
    @{ op = 'read_supported_ffu_protocol_info'; method = 'ReadSupportedFFUProtocolInfo'; param = 'SFPI'; convert = $text; cases = @(
            @{ id = 'good'; value = '0015'; rust_result = '0015' }
        )
    },
    @{ op = 'read_smbios_data'; method = 'ReadSMBIOSData'; param = 'SMBD'; convert = $text; cases = @(
            @{ id = 'good'; value = (Hx 'Microsoft Corporation') + '00' + (Hx 'Lumia 950 XL') + '00'; rust_result = (Hx 'Microsoft Corporation') + '00' + (Hx 'Lumia 950 XL') + '00' }
        )
    },
    @{ op = 'read_security_status'; method = 'ReadSecurityStatus'; param = "SS`0`0"; convert = $text; cases = @(
            @{ id = 'good'; value = '0301010100000100'; rust_result = '0301010100000100' }
        )
    },
    @{ op = 'read_telemetry_log_size'; method = 'ReadTelemetryLogSize'; param = 'TELS'; convert = $text; cases = @(
            @{ id = 'good'; value = B32 0x00012C00; rust_result = B32 0x00012C00 }
        )
    },
    @{ op = 'read_unlock_token_files'; method = 'ReadUnlockTokenFiles'; param = 'UKTF'; convert = $text; cases = @(
            @{ id = 'good'; value = (Hx 'unlock.cer') + '00'; rust_result = (Hx 'unlock.cer') + '00' }
        )
    },
    # Readers that send more than the name of the parameter.
    @{ op = 'read_directory_entries_size'; method = 'ReadDirectoryEntriesSize'; param = "DES`0"; convert = $number
        callArgs = @('EFIESP', '\Windows\System32\Boot'); with = [ordered]@{ partition = 'EFIESP'; directory = '\Windows\System32\Boot' }; cases = @(
            @{ id = 'good'; value = B64 0x168 },
            @{ id = 'above-32-bits'; value = B64 0x0000000200000168 },
            # The last eight bytes count.
            @{ id = 'longer-value'; value = 'FF' + (B64 0x168) },
            @{ id = 'short-value'; value = B32 0x168; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_file_size'; method = 'ReadFileSize'; param = "FZ`0`0"; convert = $number
        callArgs = @('EFIESP', $bootFile); with = [ordered]@{ partition = 'EFIESP'; file = $bootFile }; cases = @(
            @{ id = 'good'; value = B64 1404392 },
            @{ id = 'short-value'; value = '15'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_uefi_variable_size'; method = 'ReadUEFIVariableSize'; param = 'GUVS'; convert = $number
        callArgs = @([Guid]$efiGlobal, 'BootOrder'); with = [ordered]@{ guid = $efiGlobal; name = 'BootOrder' }; cases = @(
            @{ id = 'good'; value = B32 6 },
            @{ id = 'wrong-length'; value = B16 6; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_uefi_variable'; method = 'ReadUEFIVariable'; param = 'GUFV'; convert = { param($r) [ordered]@{
                attributes = [uint32]$r.Attributes; data_size = $r.DataSize; data = ConvertTo-Hex $r.Data }
        }
        callArgs = @([Guid]$efiGlobal, 'BootOrder', [uint32]6); with = [ordered]@{ guid = $efiGlobal; name = 'BootOrder'; size = 6 }; cases = @(
            @{ id = 'good'; value = (B32 7) + (B32 6) + '020000000500' },
            @{ id = 'no-data'; value = (B32 7) + (B32 0) },
            @{ id = 'short-value'; value = (B32 7) + '000000'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_log_size'; method = 'ReadLogSize'; param = "LZ`0`0"; convert = $number
        callArgs = @([Enum]::ToObject($logType, 1)); with = [ordered]@{ log = 'Flashing' }; cases = @(
            @{ id = 'flashing'; value = B64 73514 },
            @{ id = 'short-value'; value = B32 73514; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_log_size'; name = 'read-log-size-servicing'; method = 'ReadLogSize'; param = "LZ`0`0"; convert = $number
        callArgs = @([Enum]::ToObject($logType, 2)); with = [ordered]@{ log = 'Servicing' }; cases = @(
            @{ id = 'good'; value = B64 2048 }
        )
    },
    @{ op = 'read_mode_data'; method = 'ReadModeData'; param = 'MODE'; convert = $number
        callArgs = @([Enum]::ToObject($modeType, 0)); with = [ordered]@{ mode = 'Diagnostic' }; cases = @(
            @{ id = 'good'; value = B32 1 },
            @{ id = 'wrong-length'; value = '01'; rust_error = 'BadAnswer' }
        )
    },
    @{ op = 'read_uefi_boot_options'; method = 'ReadUEFIBootOptions'; param = 'UEBO'; convert = { param($r) ConvertFrom-BootOptions $r }; cases = @(
            @{ id = 'good'; answer = $bootOptionsPrefix + $bootOptions },
            @{ id = 'none'; answer = $bootOptionsPrefix },
            @{ id = 'ends-before-the-options'; answer = $bootOptionsPrefix.Substring(0, 48); rust_error = 'BadAnswer' },
            @{ id = 'option-is-cut-off'; answer = $bootOptionsPrefix + $bootOptions.Substring(0, $bootOptions.Length - 8); rust_error = 'BadAnswer' },
            @{ id = 'option-is-longer-than-the-answer'; answer = $bootOptionsPrefix + $brokenBootOption; rust_error = 'BadAnswer' }
        )
    }
)

foreach ($reader in $readers) {
    $prefix = if ($reader.Contains('name')) { $reader.name } else { $reader.op -replace '_', '-' }
    # Not through "if" as an expression: that would take the arrays apart.
    $callArgs = @()
    if ($reader.Contains('callArgs')) { $callArgs = $reader.callArgs }
    $values = if ($reader.Contains('with')) { $reader.with } else { [ordered]@{} }
    $cases = @($reader.cases)
    if (-not $reader.Contains('name')) {
        # What every reader has to cope with.
        $cases += @{ id = 'unknown-command'; answer = $Unknown; rust_error = 'NotSupported' }
        $cases += @{ id = 'no-value'; answer = (Hx 'NOKXFR') + '000000000000000008'; rust_error = 'NoValue' }
        $cases += @{ id = 'ends-inside-the-value'; answer = (ParamAnswer $reader.param (Pattern 32 1)).Substring(0, 42); rust_error = 'BadAnswer' }
        $cases += @{ id = 'no-answer'; rust_error = 'NoAnswer' }
    }
    foreach ($case in $cases) {
        $answers = @()
        if ($case.Contains('answer')) { $answers = @($case.answer) } elseif ($case.Contains('value')) { $answers = @(ParamAnswer $reader.param $case.value) }
        [void](Add-UfpScenario -Id "$prefix-$($case.id)" -Operation $reader.op -With (With $values $case) -Answers $answers -Do {
                param($ufp)
                $raw = Invoke-Model $ufp $reader.method $callArgs
                if ($null -eq $raw) { $null } else { & $reader.convert $raw }
            })
    }
}

# Names that do not fit in a request. The original sends nothing for a
# partition name of more than 35 characters.
$longPartition = 'P' * 36
[void](Add-UfpScenario -Id 'read-directory-entries-size-long-partition-name' -Operation 'read_directory_entries_size' `
        -With ([ordered]@{ partition = $longPartition; directory = '\'; rust_error = 'InvalidArgument' }) -Do {
        param($ufp)
        Invoke-Model $ufp 'ReadDirectoryEntriesSize' @($longPartition, '\')
    })
[void](Add-UfpScenario -Id 'read-file-size-long-partition-name' -Operation 'read_file_size' `
        -With ([ordered]@{ partition = $longPartition; file = '\a.efi'; rust_error = 'InvalidArgument' }) -Do {
        param($ufp)
        Invoke-Model $ufp 'ReadFileSize' @($longPartition, '\a.efi')
    })
$longestPartition = 'P' * 35
[void](Add-UfpScenario -Id 'read-file-size-longest-partition-name' -Operation 'read_file_size' `
        -With ([ordered]@{ partition = $longestPartition; file = '' }) -Answers @(ParamAnswer "FZ`0`0" (B64 0)) -Do {
        param($ufp)
        Invoke-Model $ufp 'ReadFileSize' @($longestPartition, '')
    })

# ---------------------------------------------------------------------------
# Parameters, written.
# ---------------------------------------------------------------------------

$written = (Hx 'NOKXFW') + '0000'
foreach ($case in @(
        @{ id = 'write-param'; param = 'LI'; data = Hx 'WPinternals was here'; answers = @($written) },
        @{ id = 'write-param-no-data'; param = 'MODE'; data = ''; answers = @($written) },
        @{ id = 'write-param-answer-with-a-code'; param = 'FO'; data = Hx 'SkipHash=1'; answers = @((Hx 'NOKXFW') + '0012') },
        @{ id = 'write-param-unknown-command'; param = 'LI'; data = '01'; answers = @($Unknown); rust_error = 'NotSupported' },
        @{ id = 'write-param-no-answer'; param = 'LI'; data = '01'; answers = @(); rust_error = 'NoAnswer' },
        # The original lets a longer name run into the bytes after it.
        @{ id = 'write-param-long-name'; param = 'TOOLONG'; data = '01'; answers = @($written); rust_error = 'InvalidArgument'; port_refuses = $true }
    )) {
    $values = [ordered]@{ param = $case.param; data = $case.data }
    if ($case.answers.Count -gt 0) { $values.answer = $case.answers[0] }
    [void](Add-UfpScenario -Id $case.id -Operation 'write_param' -With (With $values $case) -Answers $case.answers -Do {
            param($ufp)
            [void](Invoke-Model $ufp 'WriteParam' @([string]$case.param, (ConvertFrom-Hex $case.data)))
        })
}

foreach ($setter in @(
        @{ op = 'set_one_time_boot_sequence'; method = 'SetOneTimeBootSequence'; value = [uint16]0x0102; with = [ordered]@{ boot_entry_id = 0x0102 } },
        @{ op = 'set_boot_option_as_first_entry'; method = 'SetBootOptionAsFirstEntry'; value = [uint16]0x0102; with = [ordered]@{ boot_entry_id = 0x0102 } },
        @{ op = 'set_boot_option_as_last_entry'; method = 'SetBootOptionAsLastEntry'; value = [uint16]0x0102; with = [ordered]@{ boot_entry_id = 0x0102 } },
        @{ op = 'set_progress_bar'; method = 'SetProgressBar'; value = [uint32]42; with = [ordered]@{ percentage = 42 } }
    )) {
    foreach ($case in @(
            @{ id = 'answered'; answers = @($written) },
            @{ id = 'unknown-command'; answers = @($Unknown); rust_error = 'NotSupported' },
            @{ id = 'no-answer'; answers = @(); rust_error = 'NoAnswer' }
        )) {
        [void](Add-UfpScenario -Id "$($setter.op -replace '_', '-')-$($case.id)" -Operation $setter.op -With (With $setter.with $case) -Answers $case.answers -Do {
                param($ufp)
                [void](Invoke-Model $ufp $setter.method @($setter.value))
            })
    }
}
[void](Add-UfpScenario -Id 'set-progress-bar-full' -Operation 'set_progress_bar' -With ([ordered]@{ percentage = 100 }) -Answers @($written) -Do {
        param($ufp)
        [void](Invoke-Model $ufp 'SetProgressBar' @([uint32]100))
    })

# SUFV. The original fails before it sends anything: its helper for big-endian
# numbers does not take the type of the attributes.
$variableData = '020000000500'
$variableWith = [ordered]@{ guid = $efiGlobal; name = 'BootOrder'; attributes = 7; data = $variableData }
[void](Add-UfpScenario -Id 'set-uefi-variable-original-fails' -Operation 'set_uefi_variable' -With (With $variableWith @{ original_sends_nothing = $true }) -Do {
        param($ufp)
        $attributes = [Enum]::ToObject((Get-ModelType 'UnifiedFlashingPlatform.UEFI.UefiVariableAttributes'), 7)
        [void](Invoke-Model $ufp 'SetUEFIVariable' @([Guid]$efiGlobal, 'BootOrder', $attributes, (ConvertFrom-Hex $variableData)))
    })

# The value that the original means to send, put together here the way its code
# lays it out and sent with its WriteParam. This is not the original at work:
# it only pins down what the port sends.
function VariableValue([string]$Guid, [string]$Name, [uint32]$Attributes, [string]$Data) {
    $name = Hw $Name
    $value = [byte[]]::new(540 + (Size $Data))
    Put $value 0 (GuidHex $Guid)
    Put $value 16 (B32 (Size $name))
    Put $value 20 $name
    Put $value 532 (B32 $Attributes)
    Put $value 536 (B32 (Size $Data))
    Put $value 540 $Data
    ConvertTo-Hex $value
}
foreach ($case in @(
        @{ id = 'set-uefi-variable-rebuilt'; name = 'BootOrder'; attributes = 7; data = $variableData; answers = @($written) },
        @{ id = 'set-uefi-variable-rebuilt-no-data'; name = 'OsIndications'; attributes = 0x27; data = ''; answers = @($written) },
        @{ id = 'set-uefi-variable-rebuilt-longest-name'; name = 'N' * 256; attributes = 3; data = '01'; answers = @($written) },
        @{ id = 'set-uefi-variable-rebuilt-no-answer'; name = 'BootOrder'; attributes = 7; data = $variableData; answers = @(); rust_error = 'NoAnswer' }
    )) {
    $values = [ordered]@{ guid = $efiGlobal; name = $case.name; attributes = $case.attributes; data = $case.data }
    [void](Add-UfpScenario -Id $case.id -Operation 'set_uefi_variable' -With (With $values $case) -Answers $case.answers -Do {
            param($ufp)
            $value = VariableValue $efiGlobal $case.name $case.attributes $case.data
            [void](Invoke-Model $ufp 'WriteParam' @('SUFV', (ConvertFrom-Hex $value)))
        })
}

# ---------------------------------------------------------------------------
# NOKV: what the application tells about itself and the phone.
# ---------------------------------------------------------------------------

function Sub([int]$Id, [string]$Payload) {
    $payload = Clean $Payload
    ('{0:X2}' -f $Id) + (B16 (Size $payload)) + $payload
}

function InfoAnswer([int]$App, [string[]]$Blocks, [string]$Versions = '02000233') {
    (Hx 'NOKV') + '00' + ('{0:X2}' -f $App) + $Versions + ('{0:X2}' -f $Blocks.Count) + ($Blocks -join '')
}

function ConvertFrom-PhoneInfo($info) {
    [ordered]@{
        app                                = [int]$info.App
        flash_app_version_major            = [int]$info.FlashAppVersionMajor
        flash_app_version_minor            = [int]$info.FlashAppVersionMinor
        flash_app_protocol_version_major   = [int]$info.FlashAppProtocolVersionMajor
        flash_app_protocol_version_minor   = [int]$info.FlashAppProtocolVersionMinor
        transfer_size                      = $info.TransferSize
        mmos_over_usb_supported            = $info.MmosOverUsbSupported
        sd_card_size_in_sectors            = $info.SdCardSizeInSectors
        write_buffer_size                  = $info.WriteBufferSize
        emmc_size_in_sectors               = $info.EmmcSizeInSectors
        platform_id                        = $info.PlatformID
        secure_ffu_supported_protocol_mask = [int]$info.SecureFfuSupportedProtocolMask
        async_support                      = $info.AsyncSupport
        platform_secure_boot_enabled       = $info.PlatformSecureBootEnabled
        secure_ffu_enabled                 = $info.SecureFfuEnabled
        jtag_disabled                      = $info.JtagDisabled
        rdc_present                        = $info.RdcPresent
        authenticated                      = $info.Authenticated
        uefi_secure_boot_enabled           = $info.UefiSecureBootEnabled
        secondary_hardware_key_present     = $info.SecondaryHardwareKeyPresent
        targeting                          = if ($null -eq $info.Manufacturer) { $null } else { ConvertFrom-TargetingInfo $info }
        largest_memory_region              = $info.LargestMemoryRegion
        app_type                           = "$($info.AppType)"
        boot_devices                       = @($info.BootDevices | ForEach-Object {
                [ordered]@{
                    sector_count = $_.Item1; sector_size = $_.Item2; flash_type = [int]$_.Item3
                    flash_index = [int]$_.Item4; unknown = $_.Item5; device_path = $_.Item6
                }
            })
        is_bootloader_secure               = $info.IsBootloaderSecure
    }
}

function BootDevice([uint32]$Sectors, [uint32]$SectorSize, [int]$Type, [int]$Index, [string]$DevicePath) {
    (B32 $Sectors) + (B32 $SectorSize) + (B16 $Type) + (B16 $Index) + (B32 0) + (Hw "$DevicePath`0")
}

$security = '03' + '01' + '01' + '01' + '00' + '00' + '01' + '00'
$fullInfo = InfoAnswer 2 @(
    (Sub 0x01 (B32 0x00240000)),
    (Sub 0x02 (B32 0x00200000)),
    (Sub 0x03 (B32 0x03A3E000)),
    (Sub 0x04 (B32 0x0773C000)),
    (Sub 0x05 ((Hx 'Microsoft.MSM8994.P6211') + '0000')),
    (Sub 0x0D '0001'),
    (Sub 0x0F $security),
    (Sub 0x10 ('01' + (B16 0x15))),
    (Sub 0x1F '01'),
    (Sub 0x20 '0100000400'),
    (Sub 0x22 (BootDevice 0x03A3E000 512 1 0 'VenHw(B615F1F5-5088-43CD-809C-A16E52487D00)')),
    (Sub 0x22 (BootDevice 0x0773C000 512 2 1 'VenHw(D1531D41-3F80-4091-8D0A-541F59236D66)')),
    (Sub 0x23 $targetingInfo),
    (Sub 0x24 (B64 0x000000007E800000)),
    (Sub 0x25 '01')
)

foreach ($case in @(
        @{ id = 'phone-info'; answers = @($fullInfo) },
        @{ id = 'phone-info-no-subblocks'; answers = @(InfoAnswer 2 @() '01000105') },
        # Another application: no versions, and the size of the SD card is left out.
        @{ id = 'phone-info-another-application'; answers = @(InfoAnswer 1 @((Sub 0x04 (B32 0x0773C000)), (Sub 0x03 (B32 0x03A3E000)))) },
        @{ id = 'phone-info-unknown-subblocks'; answers = @(InfoAnswer 2 @((Sub 0x7E 'AABBCC'), (Sub 0x02 (B32 0x00100000)), (Sub 0x99 ''), (Sub 0x10 ('01' + (B16 5))))) },
        @{ id = 'phone-info-authenticated'; answers = @(InfoAnswer 2 @((Sub 0x0F '0301010100020100'))) },
        @{ id = 'phone-info-authenticated-otherwise'; answers = @(InfoAnswer 2 @((Sub 0x0F '0301010100010100'))) },
        @{ id = 'phone-info-rdc-present'; answers = @(InfoAnswer 2 @((Sub 0x0F '0301010101000101'))) },
        @{ id = 'phone-info-ffu-security-off'; answers = @(InfoAnswer 2 @((Sub 0x0F '0300000000000000'))) },
        @{ id = 'phone-info-padded-platform-id'; answers = @(InfoAnswer 2 @((Sub 0x05 ('2020' + (Hx 'Nokia.MSM8226.P6059') + '20002000')))) },
        @{ id = 'phone-info-app-type-out-of-range'; answers = @(InfoAnswer 2 @((Sub 0x25 '07'))) },
        @{ id = 'phone-info-more-after-the-subblocks'; answers = @((InfoAnswer 2 @((Sub 0x02 (B32 0x00100000)))) + 'FFFFFFFF') },
        @{ id = 'phone-info-unknown-command'; answers = @($Unknown); rust_error = 'NotSupported' },
        @{ id = 'phone-info-no-answer'; answers = @(); rust_error = 'NoAnswer' },
        @{ id = 'phone-info-short-answer'; answers = @((Hx 'NOKV') + '00'); rust_error = 'BadAnswer' },
        @{ id = 'phone-info-empty-answer'; answers = @(''); rust_error = 'BadAnswer' },
        @{ id = 'phone-info-ends-inside-a-subblock'; answers = @($fullInfo.Substring(0, 34)); rust_error = 'BadAnswer' },
        @{ id = 'phone-info-subblock-count-too-high'; answers = @((Hx 'NOKV') + '00' + '02' + '02000233' + '02' + (Sub 0x02 (B32 0x00100000))); rust_error = 'BadAnswer' },
        @{ id = 'phone-info-boot-device-too-short'; answers = @(InfoAnswer 2 @((Sub 0x22 (B64 1)))); rust_error = 'BadAnswer' }
    )) {
    [void](Add-UfpScenario -Id $case.id -Operation 'phone_info' -With (With ([ordered]@{}) $case) -Answers $case.answers -Do {
            param($ufp)
            ConvertFrom-PhoneInfo (Invoke-Model $ufp 'ReadPhoneInfo')
        })
}

# Asked twice: the original asks the phone once. It also remembers a query that
# got no answer, and hands out empty info from then on; the port asks again.
[void](Add-UfpScenario -Id 'phone-info-twice' -Operation 'phone_info_twice' -Answers @($fullInfo) -Do {
        param($ufp)
        $first = ConvertFrom-PhoneInfo (Invoke-Model $ufp 'ReadPhoneInfo')
        $second = ConvertFrom-PhoneInfo (Invoke-Model $ufp 'ReadPhoneInfo')
        [ordered]@{ first = $first; second = $second }
    })
[void](Add-UfpScenario -Id 'phone-info-twice-no-answer' -Operation 'phone_info_twice' -With ([ordered]@{ rust_error = 'NoAnswer' }) -Do {
        param($ufp)
        $first = ConvertFrom-PhoneInfo (Invoke-Model $ufp 'ReadPhoneInfo')
        $second = ConvertFrom-PhoneInfo (Invoke-Model $ufp 'ReadPhoneInfo')
        [ordered]@{ first = $first; second = $second }
    })

# ---------------------------------------------------------------------------
# NOKT: the partition table.
# ---------------------------------------------------------------------------

$basicData = 'ebd0a0a2-b9e5-4433-87c0-68b6b72699c7'
$efiSystem = 'c12a7328-f81f-11d2-ba4b-00a0c93ec93b'
$partitions = @(
    @{ name = 'DPP'; type = $basicData; guid = '1a2b3c4d-0001-4000-8000-000000000001'; first = 0x800; last = 0x47FF; attributes = [uint64]0 },
    @{ name = 'SBL1'; type = 'dea0ba2c-cbdd-4805-b4f9-f428251c3e98'; guid = '1a2b3c4d-0002-4000-8000-000000000002'; first = 0x7000; last = 0x7BB7; attributes = [uint64]1 },
    @{ name = 'UEFI'; type = '400ffdcd-22e0-47e7-9a23-f16ed9382388'; guid = '1a2b3c4d-0003-4000-8000-000000000003'; first = 0x8000; last = 0x97FF; attributes = [uint64]0 },
    @{ name = 'EFIESP'; type = $efiSystem; guid = '1a2b3c4d-0004-4000-8000-000000000004'; first = 0x20000; last = 0x3FFFF; attributes = [uint64]0 },
    @{ name = 'MainOS'; type = $basicData; guid = '1a2b3c4d-0005-4000-8000-000000000005'; first = 0x54000; last = 0x6B3FFF; attributes = [uint64]0 },
    @{ name = 'Data'; type = $basicData; guid = '1a2b3c4d-0006-4000-8000-000000000006'; first = 0x6B4000; last = 0x3A3DFDE; attributes = [uint64]0x1000000000000000 }
)

# Sector 0, the header of the table and its entries, behind eight bytes of
# header with the result code.
function GptAnswer([int]$SectorSize, [int]$Code = 0, [string]$Signature = 'EFI PART') {
    $bytes = [byte[]]::new($(if ($SectorSize -eq 512) { 0x4408 } else { 0x6008 }))
    Put $bytes 0 (Hx 'NOKT')
    Put $bytes 6 (B16 $Code)
    # The protective MBR.
    Put $bytes (8 + 0x1C2) 'EE'
    Put $bytes (8 + 0x1FE) '55AA'
    $header = 8 + $SectorSize
    Put $bytes $header ((Hx $Signature) + '00000100' + (L32 0x5C))
    Put $bytes ($header + 0x18) ((L64 1) + (L64 0x3A3DFFF) + (L64 34) + (L64 0x3A3DFDE) + (GuidHex '9f8e7d6c-5b4a-4938-a271-605f4e3d2c1b') + (L64 2) + (L32 0x80) + (L32 0x80))
    $entry = $header + $SectorSize
    foreach ($partition in $partitions) {
        Put $bytes $entry ((GuidHex $partition.type) + (GuidHex $partition.guid) + (L64 $partition.first) + (L64 $partition.last) + (L64 $partition.attributes) + (Hw $partition.name))
        $entry += 0x80
    }
    ConvertTo-Hex $bytes
}

function ConvertFrom-Gpt($gpt) {
    [ordered]@{
        partitions = @($gpt.Partitions | ForEach-Object {
                [ordered]@{
                    name         = $_.Name
                    first_sector = Get-Member2 $_ 'FirstSector'
                    last_sector  = Get-Member2 $_ 'LastSector'
                    attributes   = Get-Member2 $_ 'Attributes'
                    type_guid    = $_.PartitionTypeGuid.ToString()
                    guid         = $_.PartitionGuid.ToString()
                }
            })
    }
}

$smallGpt = GptAnswer 512
foreach ($case in @(
        @{ id = 'read-gpt'; sector_size = 512; answers = @($smallGpt) },
        # The entries of a table with large sectors are looked for 512 bytes
        # after the header, where there are none.
        @{ id = 'read-gpt-large-sectors'; sector_size = 4096; answers = @(GptAnswer 4096) },
        @{ id = 'read-gpt-rejected'; answers = @(GptAnswer 512 0x0012); rust_error = 'Rejected(0x0012)' },
        @{ id = 'read-gpt-rejected-short-answer'; answers = @((Hx 'NOKT') + '0000' + '0012'); rust_error = 'Rejected(0x0012)' },
        @{ id = 'read-gpt-one-byte-short'; answers = @($smallGpt.Substring(0, $smallGpt.Length - 2)); rust_error = 'BadAnswer' },
        @{ id = 'read-gpt-one-byte-long'; answers = @($smallGpt + '00'); rust_error = 'BadAnswer' },
        @{ id = 'read-gpt-no-signature'; answers = @(GptAnswer 512 0 'EFI XART'); rust_error = 'Gpt' },
        @{ id = 'read-gpt-unknown-command'; answers = @($Unknown); rust_error = 'NotSupported' },
        @{ id = 'read-gpt-empty-answer'; answers = @(''); rust_error = 'BadAnswer' },
        @{ id = 'read-gpt-no-answer'; answers = @(); rust_error = 'NoAnswer' }
    )) {
    $values = [ordered]@{}
    if ($case.Contains('sector_size')) { $values.sector_size = $case.sector_size }
    [void](Add-UfpScenario -Id $case.id -Operation 'read_gpt' -With (With $values $case) -Answers $case.answers -Do {
            param($ufp)
            ConvertFrom-Gpt (Invoke-Model $ufp 'ReadGPT')
        })
}

# ---------------------------------------------------------------------------
# NOKXFX: the flashing log, read in parts of 0xDFF4 bytes.
# ---------------------------------------------------------------------------

function LogText([int]$Length) {
    $line = 'UFP: [FLASH] chunk written, status = Success'
    $builder = [Text.StringBuilder]::new()
    for ($i = 0; $builder.Length -lt $Length; $i++) { [void]$builder.Append("[$('{0:D6}' -f $i)] $line`r`n") }
    $builder.ToString().Substring(0, $Length)
}

function LogAnswers([string]$Log, [int]$Part = 0xDFF4) {
    $answers = @(ParamAnswer "LZ`0`0" (B64 $Log.Length))
    for ($at = 0; $at -lt $Log.Length; $at += $Part) {
        $answers += (Hx 'NOKXFX') + '0000' + (B32 ([Math]::Min($Part, $Log.Length - $at))) + (Hx $Log.Substring($at, [Math]::Min($Part, $Log.Length - $at)))
    }
    $answers
}

$shortLog = LogText 300
foreach ($case in @(
        @{ id = 'read-log'; answers = LogAnswers $shortLog },
        @{ id = 'read-log-one-full-part'; answers = LogAnswers (LogText 0xDFF4) },
        @{ id = 'read-log-one-byte-in-the-second-part'; answers = LogAnswers (LogText (0xDFF4 + 1)) },
        @{ id = 'read-log-three-parts'; answers = LogAnswers (LogText (2 * 0xDFF4 + 4321)) },
        # The original calls an empty log no log.
        @{ id = 'read-log-empty'; answers = @(ParamAnswer "LZ`0`0" (B64 0)); rust_result = '' },
        @{ id = 'read-log-part-without-text'; answers = @((ParamAnswer "LZ`0`0" (B64 5)), ((Hx 'NOKXFX') + '000000000000')) },
        @{ id = 'read-log-not-ascii'; answers = @((ParamAnswer "LZ`0`0" (B64 6)), ((Hx 'NOKXFX') + '000000000006' + (Hx 'caf') + 'E9FF0A')) },
        @{ id = 'read-log-part-is-cut-off'; answers = @((ParamAnswer "LZ`0`0" (B64 300)), ((Hx 'NOKXFX') + '0000000000')); rust_error = 'BadAnswer' },
        @{ id = 'read-log-part-unknown-command'; answers = @((ParamAnswer "LZ`0`0" (B64 300)), $Unknown); rust_error = 'NotSupported' },
        @{ id = 'read-log-second-part-no-answer'; answers = @(LogAnswers (LogText (0xDFF4 + 100)))[0..1]; rust_error = 'NoAnswer' },
        @{ id = 'read-log-size-query-unknown-command'; answers = @($Unknown); rust_error = 'NotSupported' },
        @{ id = 'read-log-size-query-is-cut-off'; answers = @(ParamAnswer "LZ`0`0" (B32 300)); rust_error = 'BadAnswer' },
        @{ id = 'read-log-no-answer'; answers = @(); rust_error = 'NoAnswer' }
    )) {
    [void](Add-UfpScenario -Id $case.id -Operation 'read_log' -With (With ([ordered]@{}) $case) -Answers $case.answers -Do {
            param($ufp)
            Invoke-Model $ufp 'ReadLog'
        })
}

# ---------------------------------------------------------------------------
# NOKXCD: the listing of a directory.
# ---------------------------------------------------------------------------

function EfiTime([int]$Year, [int]$Month, [int]$Day, [int]$Hour, [int]$Minute, [int]$Second, [uint32]$Nanosecond = 0, [int]$Timezone = 0x07FF, [int]$Daylight = 0) {
    (L16 $Year) + ('{0:X2}{1:X2}{2:X2}{3:X2}{4:X2}00' -f $Month, $Day, $Hour, $Minute, $Second) + (L32 $Nanosecond) +
    (ConvertTo-Hex ([BitConverter]::GetBytes([int16]$Timezone))) + ('{0:X2}00' -f $Daylight)
}

function FileEntry([string]$Name, [uint64]$FileSize, [uint64]$Attribute, [string]$Created, [string]$Accessed, [string]$Modified) {
    $name = Hw "$Name`0"
    $physical = [uint64]([Math]::Ceiling($FileSize / 4096) * 4096)
    (L64 (80 + (Size $name))) + (L64 $FileSize) + (L64 $physical) + $Created + $Accessed + $Modified + (L64 $Attribute) + $name
}

function ConvertFrom-Time($time) {
    [ordered]@{
        year = [int]$time.year; month = [int]$time.month; day = [int]$time.day; hour = [int]$time.hour; minute = [int]$time.minute
        second = [int]$time.second; nanosecond = $time.nanosecond; timezone = [int]$time.timezone; daylight = [int]$time.daylight
    }
}

function ConvertFrom-Listing($entries) {
    [ordered]@{
        entries = @($entries | ForEach-Object {
                [ordered]@{
                    size              = $_.Size
                    file_size         = $_.FileSize
                    physical_size     = $_.PhysicalSize
                    create_time       = ConvertFrom-Time $_.CreateTime
                    last_access_time  = ConvertFrom-Time $_.LastAccessTime
                    modification_time = ConvertFrom-Time $_.ModificationTime
                    attribute         = [uint64]$_.Attribute
                    file_name         = $_.FileName
                }
            })
    }
}

$created = EfiTime 2016 9 2 2 35 23
$modified = EfiTime 2017 11 28 17 4 59 500000000 -60 1
$listing = (FileEntry '.' 0 0x10 $created $created $created) +
    (FileEntry '..' 0 0x10 $created $created $created) +
    (FileEntry 'mobilestartup.efi' 1404392 0x20 $created $modified $modified) +
    (FileEntry 'ffuloader.efi' 825344 0x21 $created $created $created) +
    (FileEntry "Bet$([char]0xF6)lt$([char]0x151)" 0 0x12 $modified $modified $modified)

function ListingAnswer([string]$Listing, [int]$Code = 0) {
    $answer = (Hx 'NOKXCD') + (B16 $Code) + (B32 (Size $Listing)) + $Listing
    if ((Size $answer) -lt 0x10) { $answer += Zero (0x10 - (Size $answer)) }
    $answer
}

$bootDirectory = '\Windows\System32\Boot'
$sizeAnswer = ParamAnswer "DES`0" (B64 (Size $listing))
foreach ($case in @(
        @{ id = 'directory-entries'; answers = @($sizeAnswer, (ListingAnswer $listing)) },
        @{ id = 'directory-entries-root'; directory = '\'; answers = @($sizeAnswer, (ListingAnswer $listing.Substring(0, 2 * 84))) },
        @{ id = 'directory-entries-empty'; answers = @((ParamAnswer "DES`0" (B64 0)), (ListingAnswer '')) },
        # Only the low 32 bits of the size go into the request.
        @{ id = 'directory-entries-size-above-32-bits'; answers = @((ParamAnswer "DES`0" (B64 0x0000000100000170)), (ListingAnswer $listing)) },
        @{ id = 'directory-entries-longest-names'; partition = 'P' * 35; directory = '\' + ('d' * 511); answers = @($sizeAnswer, (ListingAnswer $listing)) },
        @{ id = 'directory-entries-rejected'; answers = @($sizeAnswer, (ListingAnswer '' 0x0002)); rust_error = 'Rejected(0x0002)' },
        @{ id = 'directory-entries-short-answer'; answers = @($sizeAnswer, ((Hx 'NOKXCD') + '0000')); rust_error = 'BadAnswer' },
        @{ id = 'directory-entries-listing-is-cut-off'; answers = @($sizeAnswer, (ListingAnswer $listing).Substring(0, 400)); rust_error = 'BadAnswer' },
        @{ id = 'directory-entries-entry-is-longer-than-the-listing'; answers = @($sizeAnswer, (ListingAnswer $listing.Substring(0, $listing.Length - 4))); rust_error = 'BadAnswer' },
        @{ id = 'directory-entries-unknown-command'; answers = @($sizeAnswer, $Unknown); rust_error = 'NotSupported' },
        @{ id = 'directory-entries-no-answer'; answers = @($sizeAnswer); rust_error = 'NoAnswer' },
        @{ id = 'directory-entries-no-size'; answers = @(); rust_error = 'NoAnswer' },
        @{ id = 'directory-entries-size-unknown-command'; answers = @($Unknown); rust_error = 'NotSupported' },
        @{ id = 'directory-entries-long-partition-name'; partition = 'P' * 36; answers = @(); rust_error = 'InvalidArgument' },
        # The original lets a longer name run into the size that follows it.
        @{ id = 'directory-entries-long-directory-name'; directory = 'd' * 513; answers = @($sizeAnswer, (ListingAnswer $listing)); rust_error = 'InvalidArgument'; port_refuses = $true }
    )) {
    $partition = if ($case.Contains('partition')) { $case.partition } else { 'EFIESP' }
    $directory = if ($case.Contains('directory')) { $case.directory } else { $bootDirectory }
    [void](Add-UfpScenario -Id $case.id -Operation 'directory_entries' -With (With ([ordered]@{ partition = $partition; directory = $directory }) $case) -Answers $case.answers -Do {
            param($ufp)
            $entries = Invoke-Model $ufp 'GetDirectoryEntries' @([string]$partition, [string]$directory)
            if ($null -eq $entries) { $null } else { ConvertFrom-Listing $entries }
        })
}

# ---------------------------------------------------------------------------
# NOKF: sectors.
# ---------------------------------------------------------------------------

$flashed = (Hx 'NOKF') + '00000000'
$twoSectors = Pattern 0x400 0x21
foreach ($case in @(
        @{ id = 'flash-sectors'; start = 0x00054000; data = $twoSectors; target = 0; progress = 50; answers = @($flashed) },
        @{ id = 'flash-sectors-sd-card'; start = 4294967294; data = $twoSectors.Substring(0, 0x400); target = 1; progress = 100; answers = @($flashed) },
        @{ id = 'flash-sectors-many'; start = 0x800; data = Pattern 0x2000 0x55; target = 0; progress = 7; answers = @($flashed) },
        @{ id = 'flash-sectors-none'; start = 0; data = ''; target = 0; progress = 0; answers = @($flashed) },
        @{ id = 'flash-sectors-unknown-command'; start = 1; data = $twoSectors; target = 0; progress = 0; answers = @($Unknown); rust_error = 'NotSupported' },
        @{ id = 'flash-sectors-no-answer'; start = 1; data = $twoSectors; target = 0; progress = 0; answers = @(); rust_error = 'NoAnswer' },
        # The original sends the data with a sector count that leaves the rest out.
        @{ id = 'flash-sectors-not-whole'; start = 1; data = $twoSectors.Substring(0, 0x400 + 0x1FE); target = 0; progress = 0; answers = @($flashed); rust_error = 'InvalidArgument'; port_refuses = $true }
    )) {
    $values = [ordered]@{ start_sector = [uint32]$case.start; data = $case.data; target_device = $case.target; progress = $case.progress }
    [void](Add-UfpScenario -Id $case.id -Operation 'flash_sectors' -With (With $values $case) -Answers $case.answers -Do {
            param($ufp)
            [void](Invoke-Model $ufp 'FlashSectors' @([uint32]$case.start, (ConvertFrom-Hex $case.data), [byte]$case.target, [int]$case.progress))
        })
}

# ---------------------------------------------------------------------------
# NOKXFS: the messages of an FFU flash, one at a time.
# ---------------------------------------------------------------------------

$accepted = (Hx 'NOKXFS') + '0000'
$headerPart = Pattern 0x300 0x61
$chunk = Pattern 0x800 0x93

# What the phone can answer to any of them.
$flashAnswers = @(
    @{ id = 'accepted'; answers = @($accepted) },
    @{ id = 'accepted-long-answer'; answers = @($accepted + '00000000') },
    @{ id = 'rejected-hash-mismatch'; answers = @((Hx 'NOKXFS') + '1003'); rust_error = 'Rejected(0x1003)' },
    @{ id = 'rejected-authentication-required'; answers = @((Hx 'NOKXFS') + '0012' + '0000'); rust_error = 'Rejected(0x0012)' },
    @{ id = 'rejected-unknown-code'; answers = @((Hx 'NOKXFS') + 'ABCD'); rust_error = 'Rejected(0xABCD)' },
    @{ id = 'answer-without-code'; answers = @((Hx 'NOKXFS') + '00'); rust_error = 'BadAnswer' },
    @{ id = 'no-answer'; answers = @(); rust_error = 'NoAnswer' }
)

$flashMessages = @(
    @{ op = 'send_ffu_header_v1'; method = 'SendFfuHeaderV1'; with = [ordered]@{ header = $headerPart; progress = 0; options = 8 }
        callArgs = @((ConvertFrom-Hex $headerPart), [int]0, [byte]8); unknown = 'NotSupported'
    },
    @{ op = 'send_ffu_header_v2'; method = 'SendFfuHeaderV2'; with = [ordered]@{ total_header_length = 0x900; offset_for_this_part = 0x600; header_part = $headerPart; progress = 3; options = 0 }
        callArgs = @([uint32]0x900, [uint32]0x600, (ConvertFrom-Hex $headerPart), [int]3, [byte]0); unknown = 'FlashProtocolV2NotSupported'
    },
    @{ op = 'send_ffu_payload_v1'; method = 'SendFfuPayloadV1'; with = [ordered]@{ chunk = $chunk; progress = 42; options = 1 }
        callArgs = @((ConvertFrom-Hex $chunk), [int]42, [byte]1); unknown = 'NotSupported'
    },
    @{ op = 'send_ffu_payload_v2'; method = 'SendFfuPayloadV2'; with = [ordered]@{ chunks = $chunk + $chunk; progress = 99; options = 0 }
        callArgs = @((ConvertFrom-Hex ($chunk + $chunk)), [int]99, [byte]0); unknown = 'NotSupported'
    }
)

foreach ($message in $flashMessages) {
    # Four bytes are how a phone says that it does not know the header of
    # version 2; for the other messages the original crashes on them.
    $cases = $flashAnswers + @{ id = 'unknown-command'; answers = @($Unknown); rust_error = $message.unknown }
    foreach ($case in $cases) {
        [void](Add-UfpScenario -Id "$($message.op -replace '_', '-')-$($case.id)" -Operation $message.op -With (With $message.with $case) -Answers $case.answers -Do {
                param($ufp)
                [void](Invoke-Model $ufp $message.method $message.callArgs)
            })
    }
}

[void](Add-UfpScenario -Id 'send-ffu-header-v2-first-part' -Operation 'send_ffu_header_v2' `
        -With ([ordered]@{ total_header_length = 0x300; offset_for_this_part = 0; header_part = $headerPart; progress = 0; options = 0x0E }) -Answers @($accepted) -Do {
        param($ufp)
        [void](Invoke-Model $ufp 'SendFfuHeaderV2' @([uint32]0x300, [uint32]0, (ConvertFrom-Hex $headerPart), [int]0, [byte]0x0E))
    })
[void](Add-UfpScenario -Id 'send-ffu-header-v2-other-four-bytes' -Operation 'send_ffu_header_v2' `
        -With ([ordered]@{ total_header_length = 0x300; offset_for_this_part = 0; header_part = $headerPart; progress = 0; options = 0; rust_error = 'FlashProtocolV2NotSupported' }) -Answers @('00000000') -Do {
        param($ufp)
        [void](Invoke-Model $ufp 'SendFfuHeaderV2' @([uint32]0x300, [uint32]0, (ConvertFrom-Hex $headerPart), [int]0, [byte]0))
    })

# Payload of version 3. The original fails before it sends anything: its
# buffer is 0x20 bytes too small for where it puts the data.
$crc = [Convert]::ToUInt32('DEADBEEF', 16)
$v3With = [ordered]@{ chunks = $chunk; write_descriptor_index = 0x01020304; crc = $crc; progress = 77; options = 1 }
[void](Add-UfpScenario -Id 'send-ffu-payload-v3-original-fails' -Operation 'send_ffu_payload_v3' -With (With $v3With @{ original_sends_nothing = $true }) -Answers @($accepted) -Do {
        param($ufp)
        [void](Invoke-Model $ufp 'SendFfuPayloadV3' @((ConvertFrom-Hex $chunk), [uint32]0x01020304, $crc, [int]77, [byte]1))
    })

# The message that the original means to send, put together here the way its
# code lays it out, in a buffer that is large enough, and sent as a raw request.
# This is not the original at work: it only pins down what the port sends.
function PayloadV3Message([string]$Data, [uint32]$DescriptorIndex, [uint32]$Crc, [int]$Progress, [int]$Options) {
    $message = [byte[]]::new(0x40 + (Size $Data))
    Put $message 0 ((Hx 'NOKXFS') + (B16 16) + ('{0:X2}' -f $Progress))
    Put $message 0x0B '01'
    Put $message 0x0C ((B32 0x1D) + (B32 ((Size $Data) + 0x2C)) + (B32 (Size $Data)) + ('{0:X2}' -f $Options) + (B32 $DescriptorIndex) + (B32 $Crc))
    Put $message 0x40 $Data
    ConvertTo-Hex $message
}
foreach ($case in $flashAnswers + @{ id = 'unknown-command'; answers = @($Unknown); rust_error = 'NotSupported' }) {
    [void](Add-UfpScenario -Id "send-ffu-payload-v3-rebuilt-$($case.id)" -Operation 'send_ffu_payload_v3' -With (With $v3With $case) -Answers $case.answers -Do {
            param($ufp)
            $message = PayloadV3Message $chunk 0x01020304 $crc 77 1
            $answer = Invoke-Model $ufp 'ExecuteRawMethod' (, (ConvertFrom-Hex $message))
            if ($null -eq $answer) { throw [IO.IOException]::new('no answer') }
            $code = ($answer[6] -shl 8) + $answer[7]
            if ($code -ne 0) { throw [InvalidOperationException]::new(('Error 0x{0:X4}' -f $code)) }
        })
}

# ---------------------------------------------------------------------------
# The texts of the result codes.
# ---------------------------------------------------------------------------

$codeLimit = 0x2000
$unusedDevice = Register-FakePhone
Save-UsbScenario -Name 'status-messages' -Call 'status_message' -Arguments ([ordered]@{ first = 0; limit = $codeLimit }) -Path $unusedDevice -Body {
    $messages = [ordered]@{}
    $default = $null
    for ($code = 0; $code -lt $codeLimit; $code++) {
        try {
            [void](Invoke-Static $UfpModel 'ThrowFlashError' @([int]$code))
            throw "ThrowFlashError returned for code $code"
        } catch {
            $exception = Get-RootException $_
            if ($exception.GetType().Name -ne 'WPinternalsException') { throw }
            $message = Get-Member2 $exception 'SubMessage'
            $expected = 'Error 0x{0:X4}: ' -f $code
            if (-not $message.StartsWith($expected)) { throw "Unexpected text for code ${code}: $message" }
            $message = $message.Substring($expected.Length)
            if ($message -eq 'Unknown error') { $default = $message } else { $messages['0x{0:X4}' -f $code] = $message }
        }
    }
    [ordered]@{ default = $default; messages = $messages }
}

# ---------------------------------------------------------------------------
# A whole FFU image.
#
# The original class has the single messages and no loop over an image. The loop
# is in its class for older phones, LumiaFlashAppModel.FlashFFU, whose messages
# have the same form. Here the messages of the UFP class are sent in the order of
# that loop, and then the loop itself is run against a second phone with the
# same answers: its flash messages have to be the same, byte for byte. Only a
# write buffer that is not a whole number of chunks makes them differ.
# ---------------------------------------------------------------------------

# An image with chunks of 4 KiB: the partition table, six chunks of a partition
# further on, and a chunk for the end of the disk.
function SyntheticFfu {
    $chunkSize = 4096
    $pad = { param([string]$Hex) $Hex + (Zero (([Math]::Ceiling((Size $Hex) / $chunkSize) * $chunkSize) - (Size $Hex))) }

    $disk = [byte[]]::new(5 * $chunkSize)
    Put $disk 0x1C2 'EE'
    Put $disk 0x1FE '55AA'
    Put $disk 0x200 ((Hx 'EFI PART') + '00000100' + (L32 0x5C))
    Put $disk 0x218 ((L64 1) + (L64 0x3FF) + (L64 34) + (L64 0x3DE) + (GuidHex '9f8e7d6c-5b4a-4938-a271-605f4e3d2c1b') + (L64 2) + (L32 0x80) + (L32 0x80))
    Put $disk 0x400 ((GuidHex $basicData) + (GuidHex '1a2b3c4d-0007-4000-8000-000000000007') + (L64 0x80) + (L64 0xAF) + (L64 0) + (Hw 'MainOS'))
    $payload = (ConvertTo-Hex $disk) + (Pattern (6 * $chunkSize) 0x35) + (Pattern $chunkSize 0xC1)

    # Three write descriptors: where the chunks go on the disk.
    $descriptors = (L32 1) + (L32 5) + (L32 0) + (L32 0) +
        (L32 1) + (L32 6) + (L32 0) + (L32 16) +
        (L32 1) + (L32 1) + (L32 2) + (L32 1)
    $store = [byte[]]::new(248)
    Put $store 0 ((L32 0) + (L16 1) + (L16 0) + (L16 2) + (L16 0) + (Hx 'Microsoft.MSM8994.P6211'))
    Put $store 204 ((L32 $chunkSize) + (L32 3) + (L32 (Size $descriptors)) + (L32 0) + (L32 0))
    $storeHeader = & $pad ((ConvertTo-Hex $store) + $descriptors)

    $manifest = Hx "[FullFlash]`r`nDescription=Synthetic image`r`nPlatform=Microsoft.MSM8994.P6211`r`n"
    $imageHeader = & $pad ((L32 24) + (Hx 'ImageFlash  ') + (L32 (Size $manifest)) + (L32 $chunkSize) + $manifest)

    $hashed = ((Size $imageHeader) + (Size $storeHeader) + (Size $payload)) / $chunkSize
    $catalog = Pattern 0x180 0x0D
    $hashes = Pattern (32 * $hashed) 0x5A
    $securityHeader = & $pad ((L32 32) + (Hx 'SignedImage ') + (L32 ($chunkSize / 1024)) + (L32 0x800C) + (L32 (Size $catalog)) + (L32 (Size $hashes)) + $catalog + $hashes)

    $securityHeader + $imageHeader + $storeHeader + $payload
}

$ffuBytes = [Convert]::FromHexString((SyntheticFfu))
$ffuBlob = Save-Blob $ffuBytes
$ffuFile = Join-Path $OutDir $ffuBlob
$LumiaModel = 'WPinternals.Models.UEFIApps.Flash.LumiaFlashAppModel'

function FlashInfo([int]$Mask, $WriteBufferSize) {
    $blocks = @((Sub 0x10 ('01' + (B16 $Mask))))
    if ($null -ne $WriteBufferSize) { $blocks += Sub 0x02 (B32 $WriteBufferSize) }
    InfoAnswer 2 $blocks
}

# The loop of LumiaFlashAppModel.FlashFFU, with the messages of the UFP class,
# and with whole chunks in each of them: the phone refuses parts of a chunk.
function Send-Image($ufp, [string]$File, [bool]$ResetAfterwards, [byte]$Options) {
    $ffu = New-Model 'WPinternals.FFU' @($File)
    $info = Invoke-Model $ufp 'ReadPhoneInfo'
    $mask = [int]$info.SecureFfuSupportedProtocolMask
    if (($mask -band 5) -eq 0) { throw [InvalidOperationException]::new('Protocols not supported') }

    $bytes = [IO.File]::ReadAllBytes($File)
    $headerSize = [int](Get-Member2 $ffu 'HeaderSize')
    $chunkSize = [int](Get-Member2 $ffu 'ChunkSize')
    $totalChunks = [int](Get-Member2 $ffu 'TotalChunkCount')
    $progress = [Collections.Generic.List[object]]::new()

    $header = [byte[]]::new($headerSize)
    [Array]::Copy($bytes, 0, $header, 0, $headerSize)
    [void](Invoke-Model $ufp 'SendFfuHeaderV1' @($header, [int]0, $Options))

    $position = $headerSize
    $chunkCount = 0
    $second = ($mask -band 4) -ne 0
    $pieceSize = if ($second) { [int]$info.WriteBufferSize - [int]$info.WriteBufferSize % $chunkSize } else { $chunkSize }
    while ($position -lt $bytes.Length) {
        $size = [Math]::Min($pieceSize, $bytes.Length - $position)
        $piece = [byte[]]::new($size)
        [Array]::Copy($bytes, $position, $piece, 0, $size)
        $chunkCount += if ($second) { [int][Math]::Floor($size / $chunkSize) } else { 1 }
        $percentage = [int][Math]::Floor($chunkCount * 100 / $totalChunks)
        $method = if ($second) { 'SendFfuPayloadV2' } else { 'SendFfuPayloadV1' }
        [void](Invoke-Model $ufp $method @($piece, $percentage, [byte]0))
        $position += $size
        $progress.Add(@($chunkCount, $totalChunks))
    }

    if ($ResetAfterwards) { [void](Invoke-Model $ufp 'ResetPhone') }
    [ordered]@{ progress = $progress.ToArray(); next = $(if ($ResetAfterwards) { 'Reboot' } else { $null }) }
}

# The flash messages and the restart in a transcript.
function Get-FlashWrites([string]$Device) {
    foreach ($event in [MadWizard.WinUSBNet.FakeUsb]::Transcript($Device)) {
        if ($event.Op -ne 'write') { continue }
        $start = [Text.Encoding]::ASCII.GetString($event.Data, 0, [Math]::Min(6, $event.Data.Length))
        if ($start -eq 'NOKXFS' -or $start -eq 'NOKR') { "$($event.Data.Length):$(Get-Sha256 $event.Data)" }
    }
}

# "sent" is the number of flash messages that the phone gets, with the restart.
$compared = 0
foreach ($case in @(
        @{ id = 'flash-ffu-v1'; sent = 14; info = FlashInfo 1 $null; flash = @($accepted) * 13; reset = $true; options = 0 },
        @{ id = 'flash-ffu-v1-options-no-restart'; sent = 13; info = FlashInfo 0x1B 0x8000; flash = @($accepted) * 13; reset = $false; options = 0x0C },
        @{ id = 'flash-ffu-v2'; sent = 5; info = FlashInfo 5 (5 * 4096); flash = @($accepted) * 4; reset = $true; options = 0 },
        @{ id = 'flash-ffu-v2-only'; sent = 4; info = FlashInfo 4 (4 * 4096); flash = @($accepted) * 4; reset = $false; options = 8 },
        # The pieces of the loop of the original are 3.5 chunks.
        @{ id = 'flash-ffu-v2-write-buffer-not-whole-chunks'; sent = 6; info = FlashInfo 0x1F 14336; flash = @($accepted) * 5; reset = $true; options = 0; loop_differs = $true },
        @{ id = 'flash-ffu-v2-write-buffer-larger-than-the-image'; sent = 3; info = FlashInfo 5 0x00200000; flash = @($accepted) * 2; reset = $true; options = 0 },
        @{ id = 'flash-ffu-after-info'; sent = 4; info = FlashInfo 5 (6 * 4096); flash = @($accepted) * 3; reset = $true; options = 0; info_first = $true },
        @{ id = 'flash-ffu-no-common-protocol'; sent = 0; info = FlashInfo 0x1A 0x8000; flash = @(); reset = $true; options = 0; rust_error = 'NoFlashProtocol' },
        @{ id = 'flash-ffu-header-rejected'; sent = 1; info = FlashInfo 1 $null; flash = @((Hx 'NOKXFS') + '1106'); reset = $true; options = 0; rust_error = 'Rejected(0x1106)' },
        @{ id = 'flash-ffu-v1-chunk-rejected'; sent = 4; info = FlashInfo 1 $null; flash = @($accepted, $accepted, $accepted, ((Hx 'NOKXFS') + '1003')); reset = $true; options = 0; rust_error = 'Rejected(0x1003)' },
        @{ id = 'flash-ffu-v2-piece-rejected'; sent = 3; info = FlashInfo 5 (5 * 4096); flash = @($accepted, $accepted, ((Hx 'NOKXFS') + '0004')); reset = $true; options = 0; rust_error = 'Rejected(0x0004)' },
        @{ id = 'flash-ffu-v2-piece-no-answer'; sent = 3; info = FlashInfo 5 (5 * 4096); flash = @($accepted, $accepted); reset = $true; options = 0; rust_error = 'NoAnswer' },
        @{ id = 'flash-ffu-header-no-answer'; sent = 1; info = FlashInfo 5 (5 * 4096); flash = @(); reset = $true; options = 0; rust_error = 'NoAnswer' },
        # Without info the original takes it that the phone offers no protocol.
        @{ id = 'flash-ffu-info-no-answer'; sent = 0; info = $null; flash = @(); reset = $true; options = 0; rust_error = 'NoAnswer' },
        @{ id = 'flash-ffu-info-unknown-command'; sent = 0; info = $Unknown; flash = @(); reset = $true; options = 0; rust_error = 'NotSupported' }
    )) {
    $infoFirst = $case.Contains('info_first')
    $answers = @()
    if ($null -ne $case.info) { $answers += $case.info }
    $answers += $case.flash
    $values = [ordered]@{ ffu = $ffuBlob; header_options = $case.options; reset_afterwards = $case.reset; info_first = $infoFirst }
    $device = Add-UfpScenario -Id $case.id -Operation 'flash_ffu' -With (With $values $case) -Answers $answers -Do {
        param($ufp)
        if ($infoFirst) { [void](Invoke-Model $ufp 'ReadPhoneInfo') }
        Send-Image $ufp $ffuFile $case.reset ([byte]$case.options)
    }

    # The loop of the original, on a phone of its own. Its class asks for the
    # firmware version and the root key hash after the info.
    $lumiaAnswers = @()
    if ($null -ne $case.info) {
        $lumiaAnswers += $case.info
        if ($case.info -ne $Unknown) {
            $lumiaAnswers += ParamAnswer 'FVER' (Hx '01078.00053.16236.35035')
            $lumiaAnswers += ParamAnswer 'RRKH' $rootKeyHash
        }
    }
    $lumiaAnswers += $case.flash
    $lumiaDevice = Register-FakePhone -Reads $lumiaAnswers
    $lumia = New-Model $LumiaModel @($lumiaDevice)
    $updater = $null
    try {
        $ffu = New-Model 'WPinternals.FFU' @([string]$ffuFile)
        $ignore = [Action[int, Nullable[TimeSpan]]] { param($percentage, $remaining) }
        $updater = New-Model 'WPinternals.HelperClasses.ProgressUpdater' @([uint64](Get-Member2 $ffu 'TotalChunkCount'), $ignore)
        try {
            [void](Invoke-Model $lumia 'FlashFFU' @($ffu, $updater, [bool]$case.reset, [byte]$case.options))
            $lumiaFailed = $false
        } catch {
            $lumiaFailed = $true
        }
    } finally {
        $lumia.Dispose()
    }

    $ours = @(Get-FlashWrites $device)
    $theirs = @(Get-FlashWrites $lumiaDevice)
    if ($ours.Count -ne $case.sent) { throw "$($case.id): $($ours.Count) flash messages were sent, not $($case.sent)" }
    $same = ($ours -join ' ') -eq ($theirs -join ' ')
    if ($case.Contains('loop_differs')) {
        if ($same) { throw "$($case.id): the loop of the original sent the same flash messages" }
        continue
    }
    if (-not $same) {
        throw "$($case.id): the loop of the original sent $($theirs.Count) flash messages, the messages of the UFP class were $($ours.Count), or their bytes differ"
    }
    $compared += $ours.Count
    if ($lumiaFailed -ne $case.Contains('rust_error')) { throw "$($case.id): the loop of the original $(if ($lumiaFailed) { 'failed' } else { 'did not fail' })" }
    $record = Get-Content -LiteralPath (Join-Path $OutDir "usb\ms-ufp\$($case.id).json") -Raw | ConvertFrom-Json
    if (-not $lumiaFailed) {
        $counted = [uint64](Get-Member2 $updater 'Progress')
        $last = $record.result.progress[-1][0]
        if ($counted -ne $last) { throw "$($case.id): the original counted $counted chunks, this script $last" }
    }
}

Write-Host "  the $compared flash messages of these images are those of LumiaFlashAppModel.FlashFFU"
