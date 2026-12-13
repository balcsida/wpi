<#
.SYNOPSIS
    Records what the original settings, repository and flashing profile code
    does: the files it writes, how it reads files back, and what its lookups
    answer. The tests of the wpi-repo crate compare the port against this.

.DESCRIPTION
    No phone is involved. The original keeps its settings in
    %ALLUSERSPROFILE%\WPInternals\WPInternals.config; this script points that
    variable at a folder of its own below the output folder and checks that
    the original really writes there before it lets it save anything. The
    registry is not written and no network request is made: the HTTP client of
    the shared profile service gets a handler that answers from memory.

.PARAMETER Assembly
    Path of a built WPinternals.dll. When it was built before the shared
    profile client was added, that client is not recorded, and the record
    shared-not-recorded says so.

.PARAMETER Repository
    Folder with real FFU images and emergency files. It is only read.

.PARAMETER EmergencyFiles
    A folder with one sub-folder of emergency files per product type, as the
    Lumia care tools keep them. It is only read. Without it the records of
    that import are left out. Default: the environment variable
    WPI_EMERGENCY_FILES.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle'),
    [string]$Repository = (Join-Path $env:ALLUSERSPROFILE 'WPinternals\Repository'),
    [string]$EmergencyFiles = $env:WPI_EMERGENCY_FILES
)

. (Join-Path $PSScriptRoot '..\usb-common.ps1')

# The folder with the user's real settings, taken before anything is redirected.
$RealSettingsDir = Join-Path $env:ALLUSERSPROFILE 'WPInternals'

# Tells whether an assembly defines a type, without loading the assembly.
function Test-AssemblyHasType([string]$Path, [string]$Namespace, [string]$Name) {
    $stream = [IO.File]::OpenRead($Path)
    try {
        $pe = [Reflection.PortableExecutable.PEReader]::new($stream)
        $metadata = [Reflection.Metadata.PEReaderExtensions]::GetMetadataReader($pe)
        foreach ($handle in $metadata.TypeDefinitions) {
            $definition = $metadata.GetTypeDefinition($handle)
            if ($metadata.GetString($definition.Name) -eq $Name -and $metadata.GetString($definition.Namespace) -eq $Namespace) {
                return $true
            }
        }
        $false
    } finally {
        $stream.Dispose()
    }
}

$Assembly = [IO.Path]::GetFullPath($Assembly)
# Only the assembly that was given is used. One that was built before the
# shared profile client was added gives no records of it, and says so.
$HasSharedClient = Test-AssemblyHasType $Assembly 'WPinternals.Config' 'SharedFlashProfiles'

Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'wpi-repo'

# A settings folder of this suite alone, so that no other suite sees the
# configs that are written here. Nothing of the original has run yet.
$Sandbox = Join-Path $script:UsbSuiteDir 'sandbox'
$Fixtures = Join-Path $script:UsbSuiteDir 'fixtures'
foreach ($folder in $Sandbox, $Fixtures) {
    if (Test-Path -LiteralPath $folder) { Remove-Item -LiteralPath $folder -Recurse -Force }
    [void](New-Item -ItemType Directory -Force -Path $folder)
}
$env:ALLUSERSPROFILE = $Sandbox
$ConfigDir = Join-Path $Sandbox 'WPInternals'
$ConfigPath = Join-Path $ConfigDir 'WPInternals.config'
$expanded = [Environment]::ExpandEnvironmentVariables('%ALLUSERSPROFILE%\WPInternals\WPInternals.config')
if ($expanded -ne $ConfigPath -or $expanded.StartsWith($RealSettingsDir, [StringComparison]::OrdinalIgnoreCase)) {
    throw "The settings of the original are not redirected: it would write $expanded"
}
[void](New-Item -ItemType Directory -Force -Path $ConfigDir)

$RealConfigPath = Join-Path $RealSettingsDir 'WPInternals.config'
function Get-RealConfigStamp {
    if (Test-Path -LiteralPath $RealConfigPath) { (Get-Item -LiteralPath $RealConfigPath).LastWriteTimeUtc.Ticks } else { 0 }
}
$RealConfigStamp = Get-RealConfigStamp

$ConfigType = 'WPinternals.Config.WPinternalsConfig'
$StoreType = 'WPinternals.Config.FlashProfileStore'
$Utf8 = [Text.UTF8Encoding]::new($false)

# ---------------------------------------------------------------------------
# Turning the objects of the original into JSON data and back
# ---------------------------------------------------------------------------

# A member of the original that builds before the shared profile client do not have: its
# default value there.
function Get-MemberOrDefault($Object, [string]$Name, $Default) {
    try { Get-Member2 $Object $Name } catch { if ($HasSharedClient) { throw } else { $Default } }
}

function Describe-Profile($Profile) {
    if ($null -eq $Profile) { return $null }
    [ordered]@{
        Type = $Profile.Type; PlatformID = $Profile.PlatformID; ProductCode = $Profile.ProductCode
        PhoneFirmware = $Profile.PhoneFirmware; FfuFirmware = $Profile.FfuFirmware
        FillSize = (Get-Member2 $Profile 'FillSize'); HeaderSize = (Get-Member2 $Profile 'HeaderSize')
        Gap = (Get-Member2 $Profile 'AssumeImageHeaderFallsInGap'); Async = (Get-Member2 $Profile 'AllocateAsyncBuffersOnPhone')
        IsBuiltIn = (Get-Member2 $Profile 'IsBuiltIn'); IsShared = (Get-MemberOrDefault $Profile 'IsShared' $false)
        IsConfirmed = (Get-MemberOrDefault $Profile 'IsConfirmed' $false); SharedInstalls = (Get-MemberOrDefault $Profile 'SharedInstalls' 0)
    }
}

function Describe-Profiles($Profiles) {
    if ($null -eq $Profiles) { return , $null }
    $list = [Collections.ArrayList]::new()
    foreach ($profile in $Profiles) { [void]$list.Add((Describe-Profile $profile)) }
    , $list
}

function Describe-Config($Config) {
    if ($null -eq $Config) { return $null }
    $result = [ordered]@{}
    $result.FlashProfiles = Describe-Profiles $Config.FlashProfiles
    if ($null -eq $Config.FFURepository) { $result.FFURepository = $null } else {
        $list = [Collections.ArrayList]::new()
        foreach ($entry in $Config.FFURepository) {
            if ($null -eq $entry) { [void]$list.Add($null) } else {
                [void]$list.Add([ordered]@{ PlatformID = $entry.PlatformID; FirmwareVersion = $entry.FirmwareVersion; OSVersion = $entry.OSVersion; Path = $entry.Path })
            }
        }
        $result.FFURepository = $list
    }
    if ($null -eq $Config.SecWimRepository) { $result.SecWimRepository = $null } else {
        $list = [Collections.ArrayList]::new()
        foreach ($entry in $Config.SecWimRepository) {
            if ($null -eq $entry) { [void]$list.Add($null) } else {
                [void]$list.Add([ordered]@{ FirmwareVersion = $entry.FirmwareVersion; Path = $entry.Path })
            }
        }
        $result.SecWimRepository = $list
    }
    if ($null -eq $Config.EmergencyRepository) { $result.EmergencyRepository = $null } else {
        $list = [Collections.ArrayList]::new()
        foreach ($entry in $Config.EmergencyRepository) {
            if ($null -eq $entry) { [void]$list.Add($null) } else {
                [void]$list.Add([ordered]@{ Type = $entry.Type; RKH = (Get-HexOrNull $entry.RKH); ProgrammerPath = $entry.ProgrammerPath; PayloadPath = $entry.PayloadPath })
            }
        }
        $result.EmergencyRepository = $list
    }
    $result
}

function Get-HexOrNull($Bytes) {
    if ($null -eq $Bytes) { return $null }
    [Convert]::ToHexString([byte[]]$Bytes)
}

# A key of a hashtable, or $null when it is not there.
function Get-Key($Table, [string]$Name) {
    if ($Table.Contains($Name)) { $Table[$Name] } else { $null }
}

function New-Profile($Data) {
    $profile = New-Model 'WPinternals.Config.FlashProfile'
    Set-Strings $profile $Data 'Type', 'PlatformID', 'ProductCode', 'PhoneFirmware', 'FfuFirmware'
    Set-Member2 $profile 'FillSize' ([uint32](Get-Key $Data 'FillSize'))
    Set-Member2 $profile 'HeaderSize' ([uint32](Get-Key $Data 'HeaderSize'))
    Set-Member2 $profile 'AssumeImageHeaderFallsInGap' ([bool](Get-Key $Data 'Gap'))
    Set-Member2 $profile 'AllocateAsyncBuffersOnPhone' ([bool](Get-Key $Data 'Async'))
    $profile
}

function Set-Strings($Object, $Data, [string[]]$Names) {
    foreach ($name in $Names) {
        $value = Get-Key $Data $name
        if ($null -eq $value) { Set-Member2 $Object $name $null } else { Set-Member2 $Object $name ([string]$value) }
    }
}

# Builds a config of the original from data in the shape Describe-Config gives.
function New-Config($Data) {
    $config = New-Model $ConfigType
    foreach ($item in @(Get-Key $Data 'FlashProfiles')) {
        if ($null -ne $item) { $config.FlashProfiles.Add((New-Profile $item)) }
    }
    foreach ($item in @(Get-Key $Data 'FFURepository')) {
        if ($null -eq $item) { continue }
        $entry = New-Model 'WPinternals.Config.FFUEntry'
        Set-Strings $entry $item 'PlatformID', 'FirmwareVersion', 'OSVersion', 'Path'
        $config.FFURepository.Add($entry)
    }
    foreach ($item in @(Get-Key $Data 'SecWimRepository')) {
        if ($null -eq $item) { continue }
        $entry = New-Model 'WPinternals.Config.SecWimEntry'
        Set-Strings $entry $item 'FirmwareVersion', 'Path'
        $config.SecWimRepository.Add($entry)
    }
    foreach ($item in @(Get-Key $Data 'EmergencyRepository')) {
        if ($null -eq $item) { continue }
        $entry = New-Model 'WPinternals.Config.EmergencyFileEntry'
        Set-Strings $entry $item 'Type', 'ProgrammerPath', 'PayloadPath'
        $hex = Get-Key $item 'RKH'
        if ($null -ne $hex) { Set-Member2 $entry 'RKH' ([Convert]::FromHexString([string]$hex)) }
        $config.EmergencyRepository.Add($entry)
    }
    , $config
}

function Get-StaticMember([string]$TypeName, [string]$Name) {
    $type = Get-ModelType $TypeName
    $field = $type.GetField($Name, $script:UsbAll)
    if ($field) { return , $field.GetValue($null) }
    $property = $type.GetProperty($Name, $script:UsbAll)
    if ($property) { return , $property.GetValue($null) }
    throw "No static member $Name on $TypeName"
}

function Set-AppConfig($Config) {
    (Get-ModelType 'WPinternals.App').GetField('Config', $script:UsbAll).SetValue($null, $Config)
}

function Get-AppConfig {
    , (Get-ModelType 'WPinternals.App').GetField('Config', $script:UsbAll).GetValue($null)
}

function Read-Config {
    , (Invoke-Static $ConfigType 'ReadConfig')
}

# The bytes of the settings file as hex, or $null when there is none.
function Get-ConfigHex {
    if (Test-Path -LiteralPath $ConfigPath) { ConvertTo-Hex ([IO.File]::ReadAllBytes($ConfigPath)) } else { $null }
}

# A failed save of the original leaves the file open until the writer is collected.
function Clear-ConfigFile {
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
    Remove-Item -LiteralPath $ConfigPath -Force -ErrorAction Ignore
    if (Test-Path -LiteralPath $ConfigPath) { throw "Cannot delete $ConfigPath" }
}

# Like Invoke-Recorded, with the messages of the inner exceptions as well.
function Invoke-Tried([scriptblock]$Body) {
    try {
        [ordered]@{ ok = $true; value = (& $Body); error = $null }
    } catch {
        $exception = Get-RootException $_
        $messages = [Collections.ArrayList]::new()
        for ($inner = $exception; $inner; $inner = $inner.InnerException) {
            [void]$messages.Add([ordered]@{ type = $inner.GetType().FullName; message = $inner.Message })
        }
        $failure = [ordered]@{ type = $exception.GetType().FullName; message = $exception.Message; chain = $messages }
        if ($exception.GetType().FullName -eq 'WPinternals.WPinternalsException') { $failure.sub_message = Get-Member2 $exception 'SubMessage' }
        [ordered]@{ ok = $false; value = $null; error = $failure }
    }
}

# Writes a record like Save-OracleRecord, as plain ASCII. A text of the original
# can hold half of a surrogate pair, which neither UTF-8 nor the JSON reader of
# the tests takes: such a half is written as U+FFFD.
function Save-Record {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)]$Data
    )
    $file = Join-Path $script:UsbSuiteDir "$Name.json"
    if (Test-Path -LiteralPath $file) { throw "Record name $Name is used twice in suite $($script:UsbSuite)" }
    $json = $Data | ConvertTo-Json -Depth 32 -EscapeHandling EscapeNonAscii
    $high = '\\u[dD][89abAB][0-9a-fA-F]{2}'
    $low = '\\u[dD][c-fC-F][0-9a-fA-F]{2}'
    $replacement = '\u' + 'FFFD'
    $json = [regex]::Replace($json, "(?<!\\)$high(?!$low)", $replacement)
    $json = [regex]::Replace($json, "(?<!$high)(?<!\\)$low", $replacement)
    [IO.File]::WriteAllText($file, $json, [Text.Encoding]::ASCII)
    Write-Host ("  {0}" -f $Name)
}

# ---------------------------------------------------------------------------
# The first save: stop when it does not land in the sandbox
# ---------------------------------------------------------------------------

Clear-ConfigFile
Invoke-Model (New-Model $ConfigType) 'WriteConfig' | Out-Null
if (-not (Test-Path -LiteralPath $ConfigPath)) { throw "The original did not write its settings to $ConfigPath" }
if ((Get-RealConfigStamp) -ne $RealConfigStamp) { throw "The real settings file $RealConfigPath changed while the sandbox was checked" }

# ---------------------------------------------------------------------------
# Flashing profiles: the Base64 form, the validity limits, the matching rules
# ---------------------------------------------------------------------------

function New-KeyedProfile([uint32]$Fill, [uint32]$Header, [bool]$Gap, [bool]$Async) {
    New-Profile @{ PlatformID = 'P'; PhoneFirmware = 'F'; FfuFirmware = 'U'; FillSize = $Fill; HeaderSize = $Header; Gap = $Gap; Async = $Async }
}

$encoded = [Collections.ArrayList]::new()
$fills = [uint32[]]@(0, 1, 0x1000, 0x20000, 0x40000, 0x60000, 0x3FFFFFF, 0x4000000, 0x4000001, 0x7FFFFFFF, 0x80000000u, 0xBEFBEFBEu, 0xFBEFBEFBu, 0xFFFFFFFFu)
$deltas = [int64[]]@(-1, 0, 1, 0x20000, 0xFFFFF, 0x100000, 0x100001)
foreach ($fill in $fills) {
    $headers = [Collections.Generic.List[uint32]]::new()
    foreach ($delta in $deltas) { $headers.Add([uint32](([int64]$fill + $delta + 0x100000000) % 0x100000000)) }
    foreach ($absolute in [uint32[]]@(0, 0xFBEFBEFBu, 0xFFFFFFFFu)) { if (-not $headers.Contains($absolute)) { $headers.Add($absolute) } }
    foreach ($header in $headers) {
        foreach ($flags in 0..3) {
            $profile = New-KeyedProfile $fill $header (($flags -band 1) -ne 0) (($flags -band 2) -ne 0)
            [void]$encoded.Add([ordered]@{
                    fill = $fill; header = $header; gap = (($flags -band 1) -ne 0); async = (($flags -band 2) -ne 0)
                    text = $profile.ProfileAsString; valid = (Invoke-Static $StoreType 'IsValid' @($profile))
                })
        }
    }
}
Save-Record -Name 'profile-encode' -Data ([ordered]@{ kind = 'profile-encode'; cases = $encoded })

$decoded = [Collections.ArrayList]::new()
foreach ($text in @(
        'AQAABAAAAAYAAw==', 'AQAABgAAAAgAAw==', 'AQAAAgAAAAQAAw==', 'AQAAAAAAAAAAAA==', 'Af//////////Aw==',
        'AQAABAAAAAYA/w==', 'AQAABAAAAAYABA==', 'AQAABAAAAAYAAx==', 'AQAABAAAAAYAA/==',
        ' AQAA BAAA' + "`t" + 'AAYA' + "`r`n" + 'Aw== ', "AQAABAAAAAYAAw==`n", 'AQAABAAAAAYAAw= =', 'AQAABAAAAAYAAw' + [char]0xA0 + '==',
        '', ' ', 'A', 'AQ==', 'AQAABAAAAAYAAw', 'AQAABAAAAAYAAw=', 'AQAABAAAAAYAAw===', 'AQAABAAAAAYAAw====',
        'AgAABAAAAAYAAw==', 'AAAABAAAAAYAAw==', 'AQAABAAAAAYA', 'AQAABAAAAAYAAwA=', 'AQAABAAAAAYAAwAA',
        'AQAA-AAAAAYAAw==', 'AQAA_AAAAAYAAw==', 'AQAA*AAAAAYAAw==', 'AQAABAAA=AYAAw==', 'AQAABAAAAAYA=w==', 'AQAABAAAAAYAA===',
        '=QAABAAAAAYAAw==', 'AQAABAAAAAYAAw==AQAABAAAAAYAAw==', ('AQAABAAAAAYAAw' + [char]0xE9 + '='), 'not a profile',
        "AQAABAAAAAYAAw==`0", ([string][char]0xFEFF + 'AQAABAAAAAYAAw==')
    )) {
    $profile = New-Model 'WPinternals.Config.FlashProfile'
    $result = Invoke-Tried { $profile.ProfileAsString = $text; Describe-Profile $profile }
    $entry = [ordered]@{ text = $text; ok = $result.ok; error = $result.error }
    if ($result.ok) {
        $entry.fill = $result.value.FillSize; $entry.header = $result.value.HeaderSize; $entry.gap = $result.value.Gap; $entry.async = $result.value.Async
        $entry.encoded_again = $profile.ProfileAsString
    }
    [void]$decoded.Add($entry)
}
Save-Record -Name 'profile-decode' -Data ([ordered]@{ kind = 'profile-decode'; cases = $decoded })

# Which texts count as missing for a key of a profile.
$blank = [Collections.ArrayList]::new()
$texts = [Collections.ArrayList]::new()
[void]$texts.AddRange(@($null, '', ' ', "`t", "`r`n", 'x', ' x ', '0'))
foreach ($code in 0x00, 0x08, 0x0B, 0x0C, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F, 0x7F, 0x85, 0xA0, 0x1680, 0x180E, 0x2000, 0x200A, 0x200B, 0x2028, 0x2029, 0x202F, 0x205F, 0x2060, 0x3000, 0xFEFF) {
    [void]$texts.Add([string][char]$code)
}
foreach ($text in $texts) {
    $valid = [ordered]@{}
    foreach ($key in 'PlatformID', 'PhoneFirmware', 'FfuFirmware', 'Type', 'ProductCode') {
        $data = @{ Type = 'T'; PlatformID = 'P'; ProductCode = 'C'; PhoneFirmware = 'F'; FfuFirmware = 'U'; FillSize = 0x40000; HeaderSize = 0x60000 }
        $data[$key] = $text
        $valid[$key] = (Invoke-Static $StoreType 'IsValid' @((New-Profile $data)))
    }
    [void]$blank.Add([ordered]@{ text = $text; valid = $valid })
}
Save-Record -Name 'profile-keys' -Data ([ordered]@{ kind = 'profile-keys'; cases = $blank })

# Matching: FlashProfileStore.Matches compares with the rules of the current culture and without case.
$matches = [Collections.ArrayList]::new()
$e = [string][char]0xE9; $E2 = [string][char]0xC9
$pairs = @(
    @('ascii-same', 'Nokia.MSM8974.P6180.2.2', 'Nokia.MSM8974.P6180.2.2'),
    @('ascii-case', 'Nokia.MSM8974.P6180.2.2', 'NOKIA.msm8974.p6180.2.2'),
    @('ascii-different', 'Nokia.MSM8974.P6180.2.2', 'Nokia.MSM8974.P6180.2.3'),
    @('ascii-prefix', 'Nokia.MSM8974.P6180', 'Nokia.MSM8974.P6180.2.2'),
    @('empty-empty', '', ''),
    @('null-null', $null, $null),
    @('null-empty', $null, ''),
    @('empty-null', '', $null),
    @('null-text', $null, 'a'),
    @('trailing-space', 'a', 'a '),
    @('leading-space', 'a', ' a'),
    @('accent-case', "caf$e", "CAF$E2"),
    @('accent-missing', "caf$e", 'cafe'),
    @('hungarian-case', ([string][char]0x151 + [char]0x171), ([string][char]0x150 + [char]0x170)),
    @('composed-decomposed', $e, ('e' + [char]0x301)),
    @('sharp-s-upper', ('stra' + [char]0xDF + 'e'), 'STRASSE'),
    @('sharp-s-lower', ('stra' + [char]0xDF + 'e'), 'strasse'),
    @('dotted-i', 'i', [string][char]0x130),
    @('dotless-i', 'I', [string][char]0x131),
    @('plain-i', 'i', 'I'),
    @('soft-hyphen', ('a' + [char]0xAD + 'b'), 'ab'),
    @('zero-width-joiner', ('a' + [char]0x200D + 'b'), 'ab'),
    @('embedded-nul', "a`0b", 'ab'),
    @('full-width', [string][char]0xFF21, 'A'),
    @('digraph-ccs', 'ccs', 'cscs'),
    @('digraph-case', 'DZS', 'dzs'),
    @('ligature-fi', [string][char]0xFB01, 'fi'),
    @('greek-sigma', [string][char]0x3C3, [string][char]0x3C2),
    @('greek-case', [string][char]0x3A3, [string][char]0x3C3),
    @('cyrillic-case', [string][char]0x416, [string][char]0x436),
    @('kelvin', [string][char]0x212A, 'k'),
    @('astral-case', [char]::ConvertFromUtf32(0x10400), [char]::ConvertFromUtf32(0x10428)),
    @('digits', '02540.00019.14522.26000', '02540.00019.14522.26000'),
    @('digits-different', '02540.00019.14522.26000', '2540.19.14522.26000')
)
foreach ($pair in $pairs) {
    $stored = $pair[1]; $asked = $pair[2]
    $entry = [ordered]@{ name = $pair[0]; stored = $stored; asked = $asked }
    # Once in each of the three keys, with the other two equal.
    $entry.platform = (Invoke-Static $StoreType 'Matches' @((New-Profile @{ PlatformID = $stored; PhoneFirmware = 'F'; FfuFirmware = 'U' }), $asked, 'F', 'U'))
    $entry.phone = (Invoke-Static $StoreType 'Matches' @((New-Profile @{ PlatformID = 'P'; PhoneFirmware = $stored; FfuFirmware = 'U' }), 'P', $asked, 'U'))
    $entry.ffu = (Invoke-Static $StoreType 'Matches' @((New-Profile @{ PlatformID = 'P'; PhoneFirmware = 'F'; FfuFirmware = $stored }), 'P', 'F', $asked))
    # The comparison the original uses for the platform ID of an FFU: the phone's ID starts with it, by code unit and without case.
    if ($null -ne $stored -and $null -ne $asked) { $entry.starts_with = $asked.StartsWith($stored, [StringComparison]::OrdinalIgnoreCase) }
    [void]$matches.Add($entry)
}
Save-Record -Name 'profile-match' -Data ([ordered]@{ kind = 'profile-match'; culture = [Globalization.CultureInfo]::CurrentCulture.Name; cases = $matches })

# The list that comes with the app, and lookups in it.
$builtIn = Get-StaticMember $StoreType 'BuiltIn'
$resource = $script:UsbAsm.GetManifestResourceStream('WPinternals.Assets.FlashProfiles.xml')
$resourceBytes = [byte[]]::new($resource.Length)
[void]$resource.Read($resourceBytes, 0, $resourceBytes.Length)
$resource.Dispose()
$lookups = [Collections.ArrayList]::new()
foreach ($query in @(
        @('Nokia.MSM8974.P6180.2.2', '02540.00019.14522.26000', '02540.00019.14522.26000'),
        @('nokia.msm8974.p6180.2.2', '02540.00019.14522.26000', $null),
        @('Nokia.MSM8974.P6180.2.2', '02540.00019.14522.26000', '02540.00019.14522.26003'),
        @('Nokia.MSM8974.P6180.2.2', '02540.00019.14522.26003', $null),
        @('Nokia.MSM8974.P6180', '02540.00019.14522.26000', $null),
        @('Nokia.MSM8226.P6204.2.0', '02177.00000.15481.38000', '02166.00000.15103.05000'),
        @('Nokia.MSM8226.P6204.2.0', '02177.00000.15481.38000', '02177.00000.15481.38000'),
        @('Nokia.MSM8226.P6204.2.0', '02177.00000.15481.38000', $null),
        @('Microsoft.MSM8992.P6218.1.0', '01078.00053.16236.35000', ''),
        @('Microsoft.MSM8992.P6218.1.0', '01078.00053.16236.35000', $null),
        @('', '', $null),
        @($null, $null, $null)
    )) {
    $found = Invoke-Static $StoreType 'FindBuiltIn' @($query[0], $query[1], $query[2])
    [void]$lookups.Add([ordered]@{ platform = $query[0]; phone = $query[1]; ffu = $query[2]; found = (Describe-Profile $found) })
}
Save-Record -Name 'profile-builtin' -Data ([ordered]@{
        kind = 'profile-builtin'; resource = (ConvertTo-Hex $resourceBytes); profiles = (Describe-Profiles $builtIn); lookups = $lookups
        count_texts = @(0, 1, 2, 11 | ForEach-Object { Invoke-Static $StoreType 'Count' @([int]$_) })
    })

# ---------------------------------------------------------------------------
# Settings files: what the original writes
# ---------------------------------------------------------------------------

$typical = [ordered]@{
    FlashProfiles = @(
        [ordered]@{ Type = 'RM-1045'; PlatformID = 'Nokia.MSM8974.P6180.2.2'; ProductCode = '059X000'; PhoneFirmware = '02540.00019.14522.26000'; FfuFirmware = '02540.00019.14522.26000'; FillSize = 0x40000; HeaderSize = 0x60000; Gap = $true; Async = $true },
        [ordered]@{ Type = 'RM-1077'; PlatformID = 'Nokia.MSM8226.P6204.2.0'; ProductCode = $null; PhoneFirmware = '02177.00000.15481.38000'; FfuFirmware = '02166.00000.15103.05000'; FillSize = 0x60000; HeaderSize = 0x80000; Gap = $false; Async = $true }
    )
    FFURepository = @(
        [ordered]@{ PlatformID = 'Nokia.MSM8974.P6180'; FirmwareVersion = '02540.00019.14522.26000'; OSVersion = '6.3.9651.2'; Path = 'C:\ProgramData\WPinternals\Repository\RM-1045\image.ffu' },
        [ordered]@{ PlatformID = 'Microsoft.MSM8992.P6218'; FirmwareVersion = $null; OSVersion = '10.0.10586.318'; Path = 'D:\Images\RM1104.ffupart' }
    )
    SecWimRepository = @(
        [ordered]@{ FirmwareVersion = '02540.00019.14522.26000'; Path = 'C:\ProgramData\WPinternals\Repository\mmos.secwim' }
    )
    EmergencyRepository = @(
        [ordered]@{ Type = 'RM-1045'; RKH = '800EEB508F7BBDF12A19262621FD837297A3B062FE2A7078C0F3167E57F21217'; ProgrammerPath = 'C:\Repository\RM-1045\MPRG8974_fh.ede'; PayloadPath = 'C:\Repository\RM-1045\RM1045_fh.edp' },
        [ordered]@{ Type = 'RM-1077'; RKH = '831BE6B18E7006372069545885A80F786C33D064904732D39EFBE0EC7019B5D4'; ProgrammerPath = 'C:\Repository\RM-1077\MPRG8x26_fh.ede'; PayloadPath = $null },
        [ordered]@{ Type = 'RM-820'; RKH = $null; ProgrammerPath = 'C:\Repository\RM-820\FAST8960_PHI_ATT.hex'; PayloadPath = 'C:\Repository\RM-820\RM820_msimage_v1.0.mbn' }
    )
}

function New-FfuData([string]$Path) {
    [ordered]@{ FFURepository = @([ordered]@{ PlatformID = 'P'; FirmwareVersion = $null; OSVersion = $null; Path = $Path }) }
}

$writeCases = [ordered]@{
    'empty' = [ordered]@{}
    'typical' = $typical
    'all-null' = [ordered]@{
        FlashProfiles = @([ordered]@{ FillSize = 0; HeaderSize = 0 })
        FFURepository = @([ordered]@{ Path = $null })
        SecWimRepository = @([ordered]@{ Path = $null })
        EmergencyRepository = @([ordered]@{ Type = $null })
    }
    'all-empty-text' = [ordered]@{
        FlashProfiles = @([ordered]@{ Type = ''; PlatformID = ''; ProductCode = ''; PhoneFirmware = ''; FfuFirmware = ''; FillSize = 0xFFFFFFFFu; HeaderSize = 0xFFFFFFFFu; Gap = $true; Async = $false })
        FFURepository = @([ordered]@{ PlatformID = ''; FirmwareVersion = ''; OSVersion = ''; Path = '' })
        SecWimRepository = @([ordered]@{ FirmwareVersion = ''; Path = '' })
        EmergencyRepository = @([ordered]@{ Type = ''; RKH = ''; ProgrammerPath = ''; PayloadPath = '' })
    }
    'rkh-lengths' = [ordered]@{
        EmergencyRepository = @(
            [ordered]@{ Type = 'A'; RKH = '00'; ProgrammerPath = 'a.ede' },
            [ordered]@{ Type = 'B'; RKH = '0001ABFF'; ProgrammerPath = 'b.ede' },
            [ordered]@{ Type = 'C'; RKH = ('F0' * 48); ProgrammerPath = 'c.ede' }
        )
    }
    'markup-characters' = New-FfuData 'a<b>&c"d''e ]]> &amp; <!-- x -->'
    'leading-trailing-space' = New-FfuData ' lead and trail '
    'only-space' = New-FfuData ' '
    'only-tab-and-newline' = New-FfuData "`t`r`n"
    'tab-and-line-ends' = New-FfuData "x`ty`r`nz`nw`rq"
    'non-ascii' = New-FfuData ('C:\Users\D' + [char]0xE1 + 'vid\Let' + [char]0xF6 + 'lt' + [char]0xE9 + 'sek\' + [char]0x150 + [char]0x170 + '.ffu')
    'astral' = New-FfuData ('a' + [char]::ConvertFromUtf32(0x1F600) + 'b')
    'del-nel-line-separator' = New-FfuData ('a' + [char]0x7F + [char]0x85 + [char]0x2028 + [char]0xA0 + 'b')
    'replacement-character' = New-FfuData ('a' + [char]0xFFFD + 'b')
    'control-01' = New-FfuData ('a' + [char]1 + 'b')
    'control-00' = New-FfuData "a`0b"
    'control-1f' = New-FfuData ('a' + [char]0x1F + 'b')
    'control-0b' = New-FfuData ('a' + [char]0x0B + 'b')
    'noncharacter-fffe' = New-FfuData ('a' + [char]0xFFFE + 'b')
    'noncharacter-ffff' = New-FfuData ('a' + [char]0xFFFF + 'b')
    'control-in-profile-type' = [ordered]@{ FlashProfiles = @([ordered]@{ Type = ('RM' + [char]2); PlatformID = 'P'; PhoneFirmware = 'F'; FfuFirmware = 'U'; FillSize = 1; HeaderSize = 2 }) }
    'control-in-second-list' = [ordered]@{
        FFURepository = @([ordered]@{ PlatformID = 'P'; Path = 'good.ffu' })
        EmergencyRepository = @([ordered]@{ Type = 'T'; ProgrammerPath = ('bad' + [char]3) })
    }
}
foreach ($name in $writeCases.Keys) {
    $data = $writeCases[$name]
    Clear-ConfigFile
    $config = New-Config $data
    $write = Invoke-Tried { Invoke-Model $config 'WriteConfig' | Out-Null }
    $record = [ordered]@{ kind = 'write-config'; name = $name; config = (Describe-Config $config); written = $write.ok; error = $write.error }
    if ($write.ok) {
        $record.file = Get-ConfigHex
        $record.read_back = Invoke-Tried { Describe-Config (Read-Config) }
    } else {
        # The original does not close the file when it fails. What it leaves behind is what the next start reads.
        [GC]::Collect(); [GC]::WaitForPendingFinalizers()
        $record.file_left_behind = Get-ConfigHex
    }
    Save-Record -Name "write-config-$name" -Data $record
}

# ---------------------------------------------------------------------------
# Settings files: what the original reads
# ---------------------------------------------------------------------------

$Decl = '<?xml version="1.0" encoding="utf-8"?>'
$Xsi = 'xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"'
function Get-FfuXml([string]$Inner) { "$Decl<WPinternalsConfig><FFURepository><FFUEntry>$Inner</FFUEntry></FFURepository></WPinternalsConfig>" }
function Get-ProfileXml([string]$Inner) { "$Decl<WPinternalsConfig><FlashProfiles><FlashProfile><PlatformID>P</PlatformID>$Inner</FlashProfile></FlashProfiles></WPinternalsConfig>" }
function Get-EmergencyXml([string]$Inner) { "$Decl<WPinternalsConfig><EmergencyRepository><EmergencyFileEntry><Type>T</Type>$Inner</EmergencyFileEntry></EmergencyRepository></WPinternalsConfig>" }
function Get-Preamble([Text.Encoding]$Encoding, [string]$Text) { , [byte[]]($Encoding.GetPreamble() + $Encoding.GetBytes($Text)) }

# A config with an entry that is null and a list that is null, as the original writes them.
Clear-ConfigFile
$withNulls = New-Config $typical
$withNulls.FFURepository.Insert(1, $null)
$withNulls.FlashProfiles.Add($null)
$withNulls.SecWimRepository = $null
Invoke-Model $withNulls 'WriteConfig' | Out-Null
$withNullsBytes = [IO.File]::ReadAllBytes($ConfigPath)

$accented = Get-FfuXml ('<Path>' + [char]0xE9 + [char]0x151 + '</Path>')
$readCases = [ordered]@{
    # Structure
    'root-unknown' = "$Decl<Config/>"
    'root-other-case' = "$Decl<wpinternalsconfig/>"
    'root-in-namespace' = "$Decl<WPinternalsConfig xmlns='urn:x'/>"
    'root-prefixed' = "$Decl<x:WPinternalsConfig xmlns:x='urn:x'/>"
    'root-empty-tag' = "$Decl<WPinternalsConfig/>"
    'root-empty-pair' = "$Decl<WPinternalsConfig></WPinternalsConfig>"
    'root-nil' = "$Decl<WPinternalsConfig $Xsi xsi:nil='true'/>"
    'root-xsi-type' = "$Decl<WPinternalsConfig $Xsi xsi:type='WPinternalsConfig'/>"
    'root-xsi-type-other' = "$Decl<WPinternalsConfig $Xsi xsi:type='FFUEntry'/>"
    'no-declaration' = '<WPinternalsConfig/>'
    'declaration-without-encoding' = '<?xml version="1.0"?><WPinternalsConfig/>'
    'declaration-standalone' = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><WPinternalsConfig/>'
    'declaration-version-1.1' = '<?xml version="1.1"?><WPinternalsConfig/>'
    'declaration-after-space' = " $Decl<WPinternalsConfig/>"
    'newline-before-root' = "`r`n<WPinternalsConfig/>"
    'empty-file' = ''
    'only-space' = '  '
    'only-declaration' = $Decl
    'lists-empty' = "$Decl<WPinternalsConfig><FlashProfiles /><FFURepository></FFURepository><SecWimRepository> </SecWimRepository><EmergencyRepository><!-- none --></EmergencyRepository></WPinternalsConfig>"
    'list-twice' = "$Decl<WPinternalsConfig><FFURepository><FFUEntry><Path>a</Path></FFUEntry></FFURepository><SecWimRepository/><FFURepository><FFUEntry><Path>b</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'lists-in-other-order' = "$Decl<WPinternalsConfig><EmergencyRepository><EmergencyFileEntry><Type>T</Type></EmergencyFileEntry></EmergencyRepository><SecWimRepository><SecWimEntry><Path>s</Path></SecWimEntry></SecWimRepository><FFURepository><FFUEntry><Path>f</Path></FFUEntry></FFURepository><FlashProfiles><FlashProfile><Type>T</Type></FlashProfile></FlashProfiles></WPinternalsConfig>"
    'entries-empty' = "$Decl<WPinternalsConfig><FFURepository><FFUEntry/><FFUEntry></FFUEntry></FFURepository><FlashProfiles><FlashProfile/></FlashProfiles><EmergencyRepository><EmergencyFileEntry/></EmergencyRepository><SecWimRepository><SecWimEntry/></SecWimRepository></WPinternalsConfig>"
    'unknown-elements' = "$Decl<WPinternalsConfig><Other><FFUEntry/></Other><FFURepository><Other>x</Other><FFUEntry><Other><Path>z</Path></Other><Path>a</Path><Extra/></FFUEntry>text<SecWimEntry/></FFURepository><FFUEntry><Path>stray</Path></FFUEntry></WPinternalsConfig>"
    'unknown-attributes' = "$Decl<WPinternalsConfig a='1'><FFURepository b='2'><FFUEntry c='3'><Path d='4'>a</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'wrong-entry-in-list' = "$Decl<WPinternalsConfig><FFURepository><SecWimEntry><Path>a</Path></SecWimEntry><FlashProfile/></FFURepository></WPinternalsConfig>"
    'fields-in-other-order' = Get-FfuXml '<Path>p</Path><OSVersion>o</OSVersion><FirmwareVersion>f</FirmwareVersion><PlatformID>i</PlatformID>'
    'field-twice' = Get-FfuXml '<Path>a</Path><Path>b</Path>'
    'field-other-case' = Get-FfuXml '<path>a</path><PATH>b</PATH>'
    'field-in-namespace' = "$Decl<WPinternalsConfig><FFURepository><FFUEntry><x:Path xmlns:x='urn:x'>a</x:Path><OSVersion xmlns='urn:y'>b</OSVersion></FFUEntry></FFURepository></WPinternalsConfig>"
    'list-in-namespace' = "$Decl<WPinternalsConfig><x:FFURepository xmlns:x='urn:x'><FFUEntry/></x:FFURepository><FFURepository xmlns='urn:y'><FFUEntry/></FFURepository></WPinternalsConfig>"
    'entry-in-default-namespace' = "$Decl<WPinternalsConfig><FFURepository><FFUEntry xmlns='urn:y'><Path>a</Path></FFUEntry><FFUEntry xmlns=''><Path>b</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'prefix-not-declared' = "$Decl<WPinternalsConfig><x:FFURepository/></WPinternalsConfig>"
    'attribute-twice' = "$Decl<WPinternalsConfig a='1' a='2'/>"
    'text-between-elements' = "$Decl<WPinternalsConfig>hello<FFURepository>there<FFUEntry>you<Path>a</Path>text</FFUEntry></FFURepository></WPinternalsConfig>"
    'comments-everywhere' = "$Decl<!--c--><WPinternalsConfig><!--c--><FFURepository><!--c--><FFUEntry><!--c--><Path>a</Path><?pi x?></FFUEntry></FFURepository></WPinternalsConfig><!--c-->"
    'end-tag-mismatch' = "$Decl<WPinternalsConfig><FFURepository></WPinternalsConfig>"
    'not-closed' = "$Decl<WPinternalsConfig><FFURepository>"
    'not-closed-field' = "$Decl<WPinternalsConfig><FFURepository><FFUEntry><Path>a"
    'doctype' = "$Decl<!DOCTYPE WPinternalsConfig><WPinternalsConfig/>"
    'doctype-entity' = "$Decl<!DOCTYPE WPinternalsConfig [<!ENTITY foo 'bar'>]><WPinternalsConfig><FFURepository><FFUEntry><Path>&foo;</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    # After the root element
    'after-root-space' = "$Decl<WPinternalsConfig/>`r`n`r`n"
    'after-root-text' = "$Decl<WPinternalsConfig/>garbage"
    'after-root-element' = "$Decl<WPinternalsConfig/><WPinternalsConfig/>"
    'after-root-broken-tag' = "$Decl<WPinternalsConfig></WPinternalsConfig><broken"
    'after-root-comment-then-text' = "$Decl<WPinternalsConfig/><!--c-->garbage"
    'after-root-comment-then-element' = "$Decl<WPinternalsConfig></WPinternalsConfig> <!--c--><x/>"
    'after-root-pi-then-text' = "$Decl<WPinternalsConfig/><?pi x?>garbage"
    'after-root-space-then-text' = "$Decl<WPinternalsConfig/>  garbage"
    'after-root-cdata' = "$Decl<WPinternalsConfig/><![CDATA[x]]>"
    'after-root-entity' = "$Decl<WPinternalsConfig/>&amp;"
    'after-root-pair-text' = "$Decl<WPinternalsConfig></WPinternalsConfig>garbage"
    'after-root-pair-space-then-text' = "$Decl<WPinternalsConfig></WPinternalsConfig> `r`n garbage"
    'after-root-pair-element' = "$Decl<WPinternalsConfig></WPinternalsConfig><WPinternalsConfig/>"
    'after-root-pair-end-tag' = "$Decl<WPinternalsConfig></WPinternalsConfig></WPinternalsConfig>"
    'after-root-pair-comment-not-closed' = "$Decl<WPinternalsConfig></WPinternalsConfig><!-- never closed"
    'after-root-pair-with-content-text' = "$Decl<WPinternalsConfig><FFURepository/></WPinternalsConfig>garbage"
    'after-root-pair-control-character' = ("$Decl<WPinternalsConfig></WPinternalsConfig>" + [char]1)
    'after-root-comment-then-control-character' = ("$Decl<WPinternalsConfig/><!--c-->" + [char]1)
    'after-root-comment-not-closed' = "$Decl<WPinternalsConfig/><!-- never closed"
    'before-root-text' = "${Decl}garbage<WPinternalsConfig/>"
    'before-root-comment-and-pi' = "$Decl`r`n<!--c--><?pi x?>`r`n<WPinternalsConfig/>"
    'declaration-twice' = "$Decl$Decl<WPinternalsConfig/>"
    'declaration-inside' = "$Decl<WPinternalsConfig>$Decl</WPinternalsConfig>"
    'declaration-without-version' = '<?xml encoding="utf-8"?><WPinternalsConfig/>'
    'declaration-single-quotes' = "<?xml version='1.0' encoding='utf-8'?><WPinternalsConfig/>"
    'declaration-standalone-bad' = '<?xml version="1.0" standalone="maybe"?><WPinternalsConfig/>'
    'declaration-unknown-attribute' = '<?xml version="1.0" other="x"?><WPinternalsConfig/>'
    'declaration-upper-case-target' = '<?XML version="1.0"?><WPinternalsConfig/>'
    # Text of a field
    'text-cdata' = Get-FfuXml '<Path><![CDATA[a<b>&c]]></Path>'
    'text-cdata-mixed' = Get-FfuXml '<Path>x<![CDATA[ y ]]>z</Path>'
    'text-cdata-space' = Get-FfuXml '<Path><![CDATA[ ]]></Path>'
    'text-cdata-empty' = Get-FfuXml '<Path><![CDATA[]]></Path>'
    'text-cdata-between-space' = Get-FfuXml '<Path> <![CDATA[x]]> </Path>'
    'text-cdata-line-ends' = Get-FfuXml "<Path><![CDATA[a`r`nb`rc]]></Path>"
    'text-comment-inside' = Get-FfuXml '<Path>a<!--c-->b</Path>'
    'text-pi-inside' = Get-FfuXml '<Path>a<?pi x?>b</Path>'
    'text-space-comment-text' = Get-FfuXml '<Path> <!--c-->a</Path>'
    'text-text-comment-space' = Get-FfuXml '<Path>a<!--c--> </Path>'
    'text-space-comment-space' = Get-FfuXml '<Path> <!--c--> </Path>'
    'text-element-inside' = Get-FfuXml '<Path><b>x</b></Path>'
    'text-then-element-inside' = Get-FfuXml '<Path>a<b/></Path>'
    'text-entities' = Get-FfuXml '<Path>&amp;&lt;&gt;&apos;&quot;&#65;&#x42;&#x1F600;&#xe9;</Path>'
    'text-entity-unknown' = Get-FfuXml '<Path>&foo;</Path>'
    'text-entity-not-ended' = Get-FfuXml '<Path>a&amp b</Path>'
    'text-ampersand-alone' = Get-FfuXml '<Path>a & b</Path>'
    'text-entity-control' = Get-FfuXml '<Path>a&#x1;b</Path>'
    'text-entity-zero' = Get-FfuXml '<Path>a&#0;b</Path>'
    'text-entity-noncharacter' = Get-FfuXml '<Path>a&#xFFFE;b</Path>'
    'text-entity-surrogate' = Get-FfuXml '<Path>a&#xD800;b</Path>'
    'text-entity-too-large' = Get-FfuXml '<Path>a&#x110000;b</Path>'
    'text-entity-line-ends' = Get-FfuXml '<Path>a&#xD;&#xA;b&#13;c&#9;d</Path>'
    'text-entity-bad-number' = Get-FfuXml '<Path>a&#xZZ;b</Path>'
    'text-entity-empty-number' = Get-FfuXml '<Path>a&#;b</Path>'
    'text-raw-control' = Get-FfuXml ('<Path>a' + [char]1 + 'b</Path>')
    'text-raw-noncharacter' = Get-FfuXml ('<Path>a' + [char]0xFFFE + 'b</Path>')
    'text-cdata-end-raw' = Get-FfuXml '<Path>a]]>b</Path>'
    'text-greater-than-raw' = Get-FfuXml '<Path>a>b</Path>'
    'text-quotes-raw' = Get-FfuXml '<Path>a"b''c</Path>'
    'text-space-only' = Get-FfuXml "<Path> `t`r`n </Path>"
    'text-space-around' = Get-FfuXml "<Path> `t a `r`n b`rc </Path>"
    'text-space-decimal-entity' = Get-FfuXml '<Path>&#32;</Path>'
    'text-space-hex-entity' = Get-FfuXml '<Path>&#x20;</Path>'
    'text-space-mixed-entities' = Get-FfuXml '<Path> &#x20; &#x9;&#10;&#xD;</Path>'
    'text-space-entity-then-text' = Get-FfuXml '<Path>&#x20;a</Path>'
    'text-nbsp-only' = Get-FfuXml ('<Path>' + [char]0xA0 + '</Path>')
    'text-space-preserve' = Get-FfuXml '<Path xml:space="preserve"> </Path>'
    'text-space-preserve-inherited' = "$Decl<WPinternalsConfig xml:space='preserve'><FFURepository><FFUEntry><Path> </Path><OSVersion xml:space='default'> </OSVersion></FFUEntry></FFURepository></WPinternalsConfig>"
    'text-space-preserve-empty' = Get-FfuXml '<Path xml:space="preserve"></Path>'
    'text-space-preserve-other-value' = Get-FfuXml '<Path xml:space="keep"> </Path>'
    # xsi:nil and xsi:type
    'nil-field' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry><Path xsi:nil='true'/><OSVersion xsi:nil='true'>x</OSVersion></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-entry' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry xsi:nil='true'/><FFUEntry xsi:nil='1'><Path>a</Path></FFUEntry><FFUEntry xsi:nil='false'><Path>b</Path></FFUEntry><FFUEntry xsi:nil='0'><Path>c</Path></FFUEntry><FFUEntry xsi:nil=' true '><Path>d</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-entry-bad-value' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry xsi:nil='yes'><Path>a</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-entry-upper-case' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry xsi:nil='TRUE'><Path>a</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-entry-other-namespace' = "$Decl<WPinternalsConfig xmlns:xsi='urn:other'><FFURepository><FFUEntry xsi:nil='true'><Path>a</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-entry-without-prefix' = "$Decl<WPinternalsConfig><FFURepository><FFUEntry nil='true'><Path>a</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-entry-other-prefix' = "$Decl<WPinternalsConfig><FFURepository><FFUEntry d3p1:nil='true' xmlns:d3p1='http://www.w3.org/2001/XMLSchema-instance' /><FFUEntry><Path>a</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-profile' = "$Decl<WPinternalsConfig $Xsi><FlashProfiles><FlashProfile xsi:nil='true'/><FlashProfile><Type>T</Type></FlashProfile></FlashProfiles></WPinternalsConfig>"
    'nil-entry-null-attribute' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry xsi:null='true'><Path>a</Path></FFUEntry><FFUEntry><Path>b</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-entry-older-namespaces' = "$Decl<WPinternalsConfig xmlns:a='http://www.w3.org/2000/10/XMLSchema-instance' xmlns:b='http://www.w3.org/1999/XMLSchema-instance'><FFURepository><FFUEntry a:null='true'><Path>a</Path></FFUEntry><FFUEntry b:null='1'><Path>b</Path></FFUEntry><FFUEntry a:nil='true'><Path>c</Path></FFUEntry><FFUEntry b:nil='true'><Path>d</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-entry-with-content' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry xsi:nil='true'>text<Path>a</Path><Other><Path>b</Path></Other><!--c--></FFUEntry><FFUEntry><Path>after</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-entry-with-broken-content' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry xsi:nil='true'><Path>a</Other></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-entry-false-and-empty' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry xsi:nil='false'/><FFUEntry xsi:nil=''><Path>a</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'nil-list' = "$Decl<WPinternalsConfig $Xsi><FFURepository xsi:nil='true'/></WPinternalsConfig>"
    'nil-list-after-entries' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry><Path>a</Path></FFUEntry></FFURepository><FFURepository xsi:nil='true'><FFUEntry><Path>b</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'xsi-type-same' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry xsi:type='FFUEntry'><Path>a</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'xsi-type-other' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry xsi:type='SecWimEntry'><Path>a</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'xsi-type-on-field' = "$Decl<WPinternalsConfig $Xsi><FFURepository><FFUEntry><Path xsi:type='FFUEntry'>a</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    'xsi-type-on-list' = "$Decl<WPinternalsConfig $Xsi><FFURepository xsi:type='Nothing'><FFUEntry><Path>a</Path></FFUEntry></FFURepository></WPinternalsConfig>"
    # Flashing profiles
    'profile-missing' = Get-ProfileXml ''
    'profile-good' = Get-ProfileXml '<Profile>AQAABAAAAAYAAw==</Profile>'
    'profile-empty' = Get-ProfileXml '<Profile></Profile>'
    'profile-empty-tag' = Get-ProfileXml '<Profile/>'
    'profile-space-only' = Get-ProfileXml '<Profile> </Profile>'
    'profile-with-space' = Get-ProfileXml "<Profile>`r`n  AQAABAAA AAYAAw==`r`n</Profile>"
    'profile-not-base64' = Get-ProfileXml '<Profile>not a profile</Profile>'
    'profile-wrong-length' = Get-ProfileXml '<Profile>AQAABAAAAAYA</Profile>'
    'profile-wrong-version' = Get-ProfileXml '<Profile>AgAABAAAAAYAAw==</Profile>'
    'profile-unknown-flags' = Get-ProfileXml '<Profile>AQAABAAAAAYA/w==</Profile>'
    'profile-twice' = Get-ProfileXml '<Profile>AQAABAAAAAYAAw==</Profile><Profile>AQAABgAAAAgAAw==</Profile>'
    'profile-twice-second-bad' = Get-ProfileXml '<Profile>AQAABAAAAAYAAw==</Profile><Profile>bad</Profile>'
    'profile-ignored-names' = Get-ProfileXml '<FillSize>5</FillSize><HeaderSize>6</HeaderSize><ProfileAsString>AQAABAAAAAYAAw==</ProfileAsString><IsBuiltIn>true</IsBuiltIn>'
    # Root key hashes
    'rkh-missing' = Get-EmergencyXml ''
    'rkh-upper' = Get-EmergencyXml '<RKH>800EEB508F7BBDF12A19262621FD837297A3B062FE2A7078C0F3167E57F21217</RKH>'
    'rkh-lower' = Get-EmergencyXml '<RKH>800eeb508f7bbdf1</RKH>'
    'rkh-empty' = Get-EmergencyXml '<RKH></RKH>'
    'rkh-empty-tag' = Get-EmergencyXml '<RKH/>'
    'rkh-space-only' = Get-EmergencyXml '<RKH> </RKH>'
    'rkh-odd-length' = Get-EmergencyXml '<RKH>ABC</RKH>'
    'rkh-not-hex' = Get-EmergencyXml '<RKH>GZ!~g z0xABq</RKH>'
    'rkh-with-spaces' = Get-EmergencyXml '<RKH> AB CD  </RKH>'
    'rkh-non-ascii' = Get-EmergencyXml ('<RKH>' + [char]0xE9 + [char]0x151 + [char]0xFF21 + '1</RKH>')
    'rkh-astral' = Get-EmergencyXml ('<RKH>' + [char]::ConvertFromUtf32(0x1F600) + '</RKH>')
    'rkh-twice' = Get-EmergencyXml '<RKH>AB</RKH><RKH>CD</RKH>'
    'rkh-ignored-names' = Get-EmergencyXml '<RKHAsString>AB</RKHAsString>'
    # Encodings. The original decodes the file by its byte order mark, hands the text on as UTF-8
    # and lets the XML reader believe the declaration.
    'encoding-declared-latin1' = (Get-FfuXml '<Path>a</Path>').Replace('utf-8', 'iso-8859-1')
    'encoding-declared-latin1-non-ascii' = $accented.Replace('utf-8', 'iso-8859-1')
    'encoding-declared-ascii' = (Get-FfuXml '<Path>a</Path>').Replace('utf-8', 'us-ascii')
    'encoding-declared-ascii-non-ascii' = $accented.Replace('utf-8', 'us-ascii')
    'encoding-declared-utf16' = (Get-FfuXml '<Path>a</Path>').Replace('utf-8', 'utf-16')
    'encoding-declared-unknown' = (Get-FfuXml '<Path>a</Path>').Replace('utf-8', 'bogus')
    'encoding-declared-upper-case' = $accented.Replace('utf-8', 'UTF-8')
    'encoding-declared-utf8-without-hyphen' = $accented.Replace('utf-8', 'utf8')
}
$readBytes = [ordered]@{}
foreach ($name in $readCases.Keys) { $readBytes[$name] = $Utf8.GetBytes([string]$readCases[$name]) }
$readBytes['written-with-nulls'] = $withNullsBytes
$readBytes['encoding-utf8-bom'] = Get-Preamble ([Text.UTF8Encoding]::new($true)) $accented
$readBytes['encoding-utf16le-bom-declared-utf8'] = Get-Preamble ([Text.UnicodeEncoding]::new($false, $true)) $accented
$readBytes['encoding-utf16be-bom-declared-utf8'] = Get-Preamble ([Text.UnicodeEncoding]::new($true, $true)) $accented
$readBytes['encoding-utf16le-bom-declared-utf16'] = Get-Preamble ([Text.UnicodeEncoding]::new($false, $true)) $accented.Replace('utf-8', 'utf-16')
$readBytes['encoding-utf16le-bom-no-declaration'] = Get-Preamble ([Text.UnicodeEncoding]::new($false, $true)) $accented.Replace($Decl, '')
$readBytes['encoding-utf16le-without-bom'] = [Text.UnicodeEncoding]::new($false, $false).GetBytes($accented)
$readBytes['encoding-utf32le-bom'] = Get-Preamble ([Text.UTF32Encoding]::new($false, $true)) $accented
$readBytes['encoding-latin1-bytes'] = [Text.Encoding]::Latin1.GetBytes($accented.Replace([string][char]0x151, 'o'))
$readBytes['encoding-utf8-cut-short'] = [byte[]]($Utf8.GetBytes((Get-FfuXml '<Path>a')) + [byte[]]@(0xC3))
$readBytes['encoding-utf8-overlong'] = [byte[]]($Utf8.GetBytes("$Decl<WPinternalsConfig><FFURepository><FFUEntry><Path>a") + [byte[]]@(0xC0, 0xAF, 0xED, 0xA0, 0x80) + $Utf8.GetBytes('b</Path></FFUEntry></FFURepository></WPinternalsConfig>'))
$readBytes['encoding-bom-twice'] = [byte[]]([byte[]]@(0xEF, 0xBB, 0xBF, 0xEF, 0xBB, 0xBF) + $Utf8.GetBytes($accented))
$readBytes['encoding-nul-byte'] = [byte[]]($Utf8.GetBytes("$Decl<WPinternalsConfig>") + [byte[]]@(0) + $Utf8.GetBytes('</WPinternalsConfig>'))

foreach ($name in $readBytes.Keys) {
    [IO.File]::WriteAllBytes($ConfigPath, [byte[]]$readBytes[$name])
    $result = Invoke-Tried { Describe-Config (Read-Config) }
    Save-Record -Name "read-config-$name" -Data ([ordered]@{ kind = 'read-config'; name = $name; file = (ConvertTo-Hex ([byte[]]$readBytes[$name])); result = $result })
}

# No file at all gives an empty config.
Clear-ConfigFile
Save-Record -Name 'read-config-no-file' -Data ([ordered]@{ kind = 'read-config'; name = 'no-file'; file = $null; result = (Invoke-Tried { Describe-Config (Read-Config) }) })

# The user's own settings file, when there is one: the original reads a copy of it in
# the sandbox and writes it back. Only counts and hashes are recorded, not the content,
# and the copy is deleted again.
if (Test-Path -LiteralPath $RealConfigPath) {
    $realBytes = [IO.File]::ReadAllBytes($RealConfigPath)
    $sha = [Security.Cryptography.SHA256]::Create()
    $real = [ordered]@{ kind = 'real-config'; path = $RealConfigPath; length = $realBytes.Length; sha256 = (ConvertTo-Hex $sha.ComputeHash($realBytes)).ToLowerInvariant() }
    Clear-ConfigFile
    try {
        [IO.File]::WriteAllBytes($ConfigPath, $realBytes)
        $outcome = Invoke-Tried {
            $config = Read-Config
            Clear-ConfigFile
            Invoke-Model $config 'WriteConfig' | Out-Null
            $written = [IO.File]::ReadAllBytes($ConfigPath)
            [ordered]@{
                flash_profiles = $config.FlashProfiles.Count; ffu_entries = $config.FFURepository.Count
                sec_wim_entries = $config.SecWimRepository.Count; emergency_entries = $config.EmergencyRepository.Count
                written_length = $written.Length; written_sha256 = (ConvertTo-Hex $sha.ComputeHash($written)).ToLowerInvariant()
            }
        }
        $real.result = $outcome
    } finally {
        Clear-ConfigFile
    }
    Save-Record -Name 'real-config' -Data $real
} else {
    Write-Host "  note: there is no $RealConfigPath; the check against the user's own settings is left out"
}

# ---------------------------------------------------------------------------
# Scenarios: a run of operations on one config, with the settings after every step
# ---------------------------------------------------------------------------

$LogPath = Join-Path $ConfigDir 'WPInternals.log'

function Open-Log {
    [IO.FileStream]::new($LogPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
}

function Get-LogLength {
    $stream = Open-Log
    try { $stream.Length } finally { $stream.Dispose() }
}

# What the original logged since the log had this length, without the time stamps.
function Get-LogSince([long]$Offset) {
    $stream = Open-Log
    try {
        [void]$stream.Seek($Offset, [IO.SeekOrigin]::Begin)
        $text = [IO.StreamReader]::new($stream, $Utf8).ReadToEnd()
    } finally {
        $stream.Dispose()
    }
    $lines = [Collections.ArrayList]::new()
    foreach ($line in ($text -split "`r?`n")) {
        if ($line -ne '') { [void]$lines.Add(($line -replace '^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3}: ', '')) }
    }
    , $lines
}

# Runs one operation on the config that the original holds in App.Config.
# The settings file is deleted first, so that "written" tells whether the
# operation saved. "file" is the config as the original writes it after the step.
function Add-Step($StepList, [string]$Op, $StepArguments, [scriptblock]$StepBody) {
    Clear-ConfigFile
    $offset = Get-LogLength
    $outcome = Invoke-Tried $StepBody
    $written = Test-Path -LiteralPath $ConfigPath
    $writtenHex = Get-ConfigHex
    $log = Get-LogSince $offset
    Clear-ConfigFile
    Invoke-Model (Get-AppConfig) 'WriteConfig' | Out-Null
    $hex = Get-ConfigHex
    if ($written -and $writtenHex -ne $hex) { throw "Step $Op saved something else than the config it left in memory" }
    [void]$StepList.Add([ordered]@{
            op = $Op; args = $StepArguments; ok = $outcome.ok; value = $outcome.value; error = $outcome.error
            log = $log; written = $written; file = $hex; config = (Describe-Config (Get-AppConfig))
        })
}

function Start-Scenario {
    Clear-ConfigFile
    Set-AppConfig (Read-Config)
    , [Collections.ArrayList]::new()
}

function Step-AddFfu($S, [string]$Path) {
    Add-Step $S 'add_ffu' ([ordered]@{ path = $Path }) { Invoke-Model (Get-AppConfig) 'AddFfuToRepository' @(, $Path) | Out-Null }
}
function Step-AddFfuEntry($S, [string]$Path, $Platform, $Firmware, $Os) {
    Add-Step $S 'add_ffu_entry' ([ordered]@{ path = $Path; platform = $Platform; firmware = $Firmware; os = $Os }) {
        Invoke-Model (Get-AppConfig) 'AddFfuToRepository' @($Path, $Platform, $Firmware, $Os) | Out-Null
    }
}
function Step-RemoveFfu($S, [string]$Path) {
    Add-Step $S 'remove_ffu' ([ordered]@{ path = $Path }) { Invoke-Model (Get-AppConfig) 'RemoveFfuFromRepository' @(, $Path) | Out-Null }
}
function Step-AddSecWim($S, [string]$Path, $Firmware) {
    Add-Step $S 'add_sec_wim' ([ordered]@{ path = $Path; firmware = $Firmware }) { Invoke-Model (Get-AppConfig) 'AddSecWimToRepository' @($Path, $Firmware) | Out-Null }
}
function Step-RemoveSecWim($S, [string]$Path) {
    Add-Step $S 'remove_sec_wim' ([ordered]@{ path = $Path }) { Invoke-Model (Get-AppConfig) 'RemoveSecWimFromRepository' @(, $Path) | Out-Null }
}
function Step-AddEmergency($S, [string]$Type, [string]$Programmer, $Payload) {
    # A path from a cmdlet is wrapped in a PSObject, which reflection does not unwrap.
    if ($null -ne $Payload) { $Payload = ([string]$Payload).ToString() }
    Add-Step $S 'add_emergency' ([ordered]@{ type = $Type; programmer = $Programmer; payload = $Payload }) {
        Invoke-Model (Get-AppConfig) 'AddEmergencyToRepository' @($Type, $Programmer, $Payload) | Out-Null
    }
}
function Step-RemoveEmergency($S, [string]$Programmer) {
    Add-Step $S 'remove_emergency' ([ordered]@{ programmer = $Programmer }) { Invoke-Model (Get-AppConfig) 'RemoveEmergencyFromRepository' @(, $Programmer) | Out-Null }
}
function Step-SetProfile($S, $Type, [string]$Platform, $ProductCode, [string]$Phone, $Ffu, [uint32]$Fill, [uint32]$Header, [bool]$Gap, [bool]$Async) {
    Add-Step $S 'set_profile' ([ordered]@{ type = $Type; platform = $Platform; product_code = $ProductCode; phone = $Phone; ffu = $Ffu; fill = $Fill; header = $Header; gap = $Gap; async = $Async }) {
        Invoke-Model (Get-AppConfig) 'SetProfile' @($Type, $Platform, $ProductCode, $Phone, $Ffu, $Fill, $Header, $Gap, $Async) | Out-Null
    }
}
function Step-GetProfile($S, [string]$Platform, [string]$Phone, $Ffu) {
    Add-Step $S 'get_profile' ([ordered]@{ platform = $Platform; phone = $Phone; ffu = $Ffu }) {
        Describe-Profile (Invoke-Model (Get-AppConfig) 'GetProfile' @($Platform, $Phone, $Ffu))
    }
}
function Step-FindSavedProfile($S, [string]$Platform, [string]$Phone, $Ffu) {
    Add-Step $S 'find_saved_profile' ([ordered]@{ platform = $Platform; phone = $Phone; ffu = $Ffu }) {
        Describe-Profile (Invoke-Model (Get-AppConfig) 'FindSavedProfile' @($Platform, $Phone, $Ffu))
    }
}
# LumiaV2UnlockBootViewModel.GetProgrammerPath
function Step-ProgrammerPath($S, $Rkh, $Type) {
    Add-Step $S 'programmer_path' ([ordered]@{ rkh = $Rkh; type = $Type }) {
        [byte[]]$bytes = $null
        if ($null -ne $Rkh) { $bytes = [Convert]::FromHexString([string]$Rkh) }
        Invoke-Static 'WPinternals.LumiaV2UnlockBootViewModel' 'GetProgrammerPath' @($bytes, $Type)
    }
}

# The FFUs that can serve as the profile FFU of a phone. This is an expression that the
# original repeats where it needs it (CommandLine.cs, the unlock view models):
#   App.Config.FFURepository.Where(e => PlatformID.StartsWith(e.PlatformID, StringComparison.OrdinalIgnoreCase) && e.Exists())
function Select-ProfileFfus([string]$Platform) {
    $found = [Collections.ArrayList]::new()
    foreach ($entry in (Get-AppConfig).FFURepository) {
        if ($null -eq $entry.PlatformID) { throw 'The original throws on an entry without a platform ID' }
        if ($Platform.StartsWith($entry.PlatformID, [StringComparison]::OrdinalIgnoreCase) -and (Invoke-Model $entry 'Exists')) { [void]$found.Add($entry) }
    }
    , $found
}
function Step-ProfileFfus($S, [string]$Platform) {
    Add-Step $S 'profile_ffus' ([ordered]@{ platform = $Platform }) {
        $paths = [Collections.ArrayList]::new()
        foreach ($entry in (Select-ProfileFfus $Platform)) { [void]$paths.Add($entry.Path) }
        , $paths
    }
}
# LumiaV2UnlockBootViewModel.LumiaV2CustomFlash: the first of those FFUs for which a flashing
# profile is known, else the first of them.
function Step-SelectProfileFfu($S, [string]$Platform, [string]$Phone) {
    Add-Step $S 'select_profile_ffu' ([ordered]@{ platform = $Platform; phone = $Phone }) {
        $ffus = Select-ProfileFfus $Platform
        foreach ($entry in $ffus) {
            if ($null -ne (Invoke-Model (Get-AppConfig) 'GetProfile' @($Platform, $Phone, $entry.FirmwareVersion))) { return $entry.Path }
        }
        if ($ffus.Count -gt 0) { return $ffus[0].Path }
        $null
    }
}

# The patch definitions of the original, for the donor FFU search:
#   App.Config.FFURepository.Where(e => App.PatchEngine.PatchDefinitions.First(p => p.Name == Name).TargetVersions.Any(v => v.Description == e.OSVersion))
$patchStream = $script:UsbAsm.GetManifestResourceStream('WPinternals.Assets.PatchDefinitions.xml')
$patchXml = [IO.StreamReader]::new($patchStream).ReadToEnd()
$patchStream.Dispose()
$PatchEngine = New-Model 'WPinternals.PatchEngine' @(, $patchXml)
function Get-PatchTargets([string]$Name) {
    $targets = [Collections.Generic.List[string]]::new()
    foreach ($definition in (Get-Member2 $PatchEngine 'PatchDefinitions')) {
        if ($definition.Name -ceq $Name) {
            foreach ($version in $definition.TargetVersions) { $targets.Add($version.Description) }
            break
        }
    }
    , $targets
}
function Step-DonorFfus($S, [string]$Patch) {
    Add-Step $S 'donor_ffus' ([ordered]@{ patch = $Patch; targets = (Get-PatchTargets $Patch) }) {
        $targets = Get-PatchTargets $Patch
        $paths = [Collections.ArrayList]::new()
        foreach ($entry in (Get-AppConfig).FFURepository) {
            if ($null -ne $entry.OSVersion -and $targets.Contains($entry.OSVersion)) { [void]$paths.Add($entry.Path) }
        }
        , $paths
    }
}
# SwitchModeViewModel: App.Config.SecWimRepository.Find(e => e.FirmwareVersion == Firmware && e.Exists())?.Path
function Step-SecWimPath($S, $Firmware) {
    Add-Step $S 'sec_wim_path' ([ordered]@{ firmware = $Firmware }) {
        foreach ($entry in (Get-AppConfig).SecWimRepository) {
            if ([object]::Equals($entry.FirmwareVersion, $Firmware) -and (Invoke-Model $entry 'Exists')) { return $entry.Path }
        }
        $null
    }
}
function Step-Exists($S) {
    Add-Step $S 'exists' ([ordered]@{}) {
        $config = Get-AppConfig
        $result = [ordered]@{ ffu = [Collections.ArrayList]::new(); sec_wim = [Collections.ArrayList]::new(); programmer = [Collections.ArrayList]::new(); payload = [Collections.ArrayList]::new() }
        foreach ($entry in $config.FFURepository) { [void]$result.ffu.Add((Invoke-Model $entry 'Exists')) }
        foreach ($entry in $config.SecWimRepository) { [void]$result.sec_wim.Add((Invoke-Model $entry 'Exists')) }
        foreach ($entry in $config.EmergencyRepository) {
            [void]$result.programmer.Add((Invoke-Model $entry 'ProgrammerExists'))
            [void]$result.payload.Add((Invoke-Model $entry 'PayloadExists'))
        }
        $result
    }
}
function Step-Export($S, [string]$Path) {
    Add-Step $S 'export_profiles' ([ordered]@{}) {
        $count = Invoke-Static $StoreType 'Export' @(, $Path)
        [ordered]@{ count = $count; file = (ConvertTo-Hex ([IO.File]::ReadAllBytes($Path))) }
    }
    $step = $S[$S.Count - 1]
    $cleaned = [Collections.ArrayList]::new()
    foreach ($line in $step.log) { [void]$cleaned.Add($line.Replace($Path, '<file>')) }
    $step.log = $cleaned
}
function Step-Import($S, [string]$Name, $Bytes) {
    [string]$path = Join-Path $Fixtures "import-$Name.xml"
    $hex = $null
    if ($null -ne $Bytes) { [IO.File]::WriteAllBytes($path, [byte[]]$Bytes); $hex = ConvertTo-Hex ([byte[]]$Bytes) }
    Add-Step $S 'import_profiles' ([ordered]@{ name = $Name; file = $hex }) {
        $result = Invoke-Static $StoreType 'Import' @(, $path)
        [ordered]@{
            added = (Get-Member2 $result 'Added'); already_known = (Get-Member2 $result 'AlreadyKnown'); not_valid = (Get-Member2 $result 'NotValid')
            text = (Invoke-Static $StoreType 'Describe' @(, $result))
        }
    }
    # The log names the file, which is somewhere else when the tests run.
    $step = $S[$S.Count - 1]
    $cleaned = [Collections.ArrayList]::new()
    foreach ($line in $step.log) { [void]$cleaned.Add($line.Replace($path, '<file>')) }
    $step.log = $cleaned
    if ($step.error -and $step.error.Contains('sub_message') -and $step.error.sub_message) { $step.error.sub_message = $step.error.sub_message.Replace($path, '<file>') }
}
function Step-ImportEmergency($S, [string]$Root) {
    Add-Step $S 'import_emergency' ([ordered]@{ root = $Root }) {
        $result = Invoke-Static 'WPinternals.Config.EmergencyFileImporter' 'ImportFolder' @(, $Root)
        $added = [Collections.ArrayList]::new(); foreach ($type in (Get-Member2 $result 'AddedTypes')) { [void]$added.Add($type) }
        $legacy = [Collections.ArrayList]::new(); foreach ($folder in (Get-Member2 $result 'LegacyFolders')) { [void]$legacy.Add($folder) }
        [ordered]@{
            added_types = $added; already_present = (Get-Member2 $result 'AlreadyPresent'); failed = (Get-Member2 $result 'Failed'); legacy_folders = $legacy
            total = (Get-Member2 $result 'Total'); text = (Invoke-Static 'WPinternals.Config.EmergencyFileImporter' 'Describe' @(, $result))
        }
    }
}

function New-File([string]$Path, [byte[]]$Bytes = [byte[]]@(0x57, 0x50, 0x49)) {
    [void](New-Item -ItemType Directory -Force -Path ([IO.Path]::GetDirectoryName($Path)))
    [IO.File]::WriteAllBytes($Path, $Bytes)
    $Path
}

# --- Flashing profiles on a config: saved ones, the built-in ones behind them, export and import

$S = Start-Scenario
$P930 = 'Nokia.MSM8974.P6180.2.2'; $F930 = '02540.00019.14522.26000'
Step-GetProfile $S $P930 $F930 $F930
Step-GetProfile $S $P930 $F930 $null
Step-GetProfile $S $P930 $F930 '02540.00019.14522.26003'
Step-FindSavedProfile $S $P930 $F930 $null
Step-SetProfile $S 'RM-1045' $P930 'CODE-1' $F930 $F930 0x60000 0x80000 $true $true
Step-GetProfile $S $P930 $F930 $F930
Step-GetProfile $S 'NOKIA.msm8974.p6180.2.2' $F930 $null
Step-SetProfile $S 'RM-9999' 'nokia.msm8974.P6180.2.2' 'CODE-2' $F930 $F930 0x40000 0x60000 $false $true
Step-SetProfile $S 'RM-1045' $P930 'CODE-3' $F930 '02540.00019.15236.45004' 0x20000 0x40000 $true $false
Step-SetProfile $S 'RM-1045' $P930 'CODE-4' $F930 $null 0x1000 0x2000 $false $false
Step-GetProfile $S $P930 $F930 $null
Step-GetProfile $S $P930 $F930 '02540.00019.15236.45004'
Step-GetProfile $S $P930 $F930 '02540.00019.99999.99999'
Step-SetProfile $S $null 'Fresh.Platform.1.0' $null '1.0' $null 0x1000 0x2000 $true $true
Step-SetProfile $S 'RM-1' 'Fresh.Platform.1.0' 'CODE-5' '1.0' 'ffu-1' 0x3000 0x4000 $true $true
Step-FindSavedProfile $S 'Fresh.Platform.1.0' '1.0' 'ffu-1'
Step-FindSavedProfile $S 'Fresh.Platform.1.0' '1.0' ''
Step-FindSavedProfile $S 'Fresh.Platform.1.0' '1.0' $null
Step-SetProfile $S 'RM-2' 'Not.Valid.1.0' $null '1.0' '1.0' 0x80000 0x60000 $true $true
Step-SetProfile $S 'RM-3' 'Too.Big.1.0' $null '1.0' '1.0' 0x4000001 0x4000002 $true $true
Step-SetProfile $S 'RM-4' 'Surplus.1.0' $null '1.0' '1.0' 0x1000 0x101001 $true $true
Step-SetProfile $S 'RM-5' ' ' $null '1.0' '1.0' 0x1000 0x2000 $true $true
Step-SetProfile $S '' 'Empty.Type.1.0' '' '1.0' '1.0' 0 1 $false $false
Step-Export $S (Join-Path $Fixtures 'export-1.xml')
$exported = [IO.File]::ReadAllBytes((Join-Path $Fixtures 'export-1.xml'))
Step-Import $S 'own-export' $exported
Save-Record -Name 'scenario-profiles' -Data ([ordered]@{ kind = 'scenario'; name = 'profiles'; steps = $S })

$S = Start-Scenario
Step-Export $S (Join-Path $Fixtures 'export-empty.xml')
Step-Import $S 'own-export' $exported
Step-Import $S 'own-export-again' $exported
$ProfileDecl = '<?xml version="1.0" encoding="utf-8"?>'
function Get-ProfileListXml([string]$Inner) { "$ProfileDecl<FlashProfiles>$Inner</FlashProfiles>" }
function Get-ProfileItem([string]$Platform, [string]$Phone, [string]$Ffu, [string]$Profile, [string]$Extra = '') {
    "<FlashProfile>$Extra<PlatformID>$Platform</PlatformID><PhoneFirmware>$Phone</PhoneFirmware><FfuFirmware>$Ffu</FfuFirmware><Profile>$Profile</Profile></FlashProfile>"
}
$good = 'AQAABAAAAAYAAw=='
$mixed = Get-ProfileListXml (
    (Get-ProfileItem 'New.One.1.0' '1.0' '2.0' $good '<Type>RM-1</Type><ProductCode>SECRET</ProductCode>') +
    (Get-ProfileItem 'NEW.ONE.1.0' '1.0' '2.0' 'AQAABgAAAAgAAw==') +
    (Get-ProfileItem 'New.One.1.0' '1.0' '3.0' 'AQAABgAAAAgAAw==') +
    (Get-ProfileItem 'Header.Below.Fill' '1.0' '2.0' 'AQAABgAAAAQAAw==') +
    (Get-ProfileItem '' '1.0' '2.0' $good) +
    (Get-ProfileItem 'No.Phone.Firmware' ' ' '2.0' $good) +
    '<FlashProfile><PlatformID>No.Ffu.Firmware</PlatformID><PhoneFirmware>1.0</PhoneFirmware><Profile>AQAABAAAAAYAAw==</Profile></FlashProfile>' +
    '<FlashProfile><PlatformID>No.Profile</PlatformID><PhoneFirmware>1.0</PhoneFirmware><FfuFirmware>2.0</FfuFirmware></FlashProfile>' +
    (Get-ProfileItem $P930 $F930 $F930 'AQAAAgAAAAQAAw==') +
    (Get-ProfileItem 'Fresh.Platform.1.0' '1.0' 'FFU-1' $good) +
    '<Other><FlashProfile/></Other>'
)
Step-Import $S 'mixed' ($Utf8.GetBytes($mixed))
Step-Import $S 'one' ($Utf8.GetBytes((Get-ProfileListXml (Get-ProfileItem 'Single.1.0' '1.0' '2.0' $good))))
Step-Import $S 'empty-list' ($Utf8.GetBytes((Get-ProfileListXml '')))
Step-Import $S 'empty-root-tag' ($Utf8.GetBytes("$ProfileDecl<FlashProfiles />"))
Step-Import $S 'all-not-valid' ($Utf8.GetBytes((Get-ProfileListXml ((Get-ProfileItem 'A' '1' '2' 'AQAABgAAAAQAAw==') + '<FlashProfile/>'))))
Step-Import $S 'built-in-list' $resourceBytes
Step-Import $S 'not-xml' ($Utf8.GetBytes('this is not XML'))
Step-Import $S 'empty-file' ([byte[]]@())
Step-Import $S 'missing-file' $null
Step-Import $S 'wrong-root' ($Utf8.GetBytes("$ProfileDecl<WPinternalsConfig><FlashProfiles>$(Get-ProfileItem 'In.Config.1.0' '1.0' '2.0' $good)</FlashProfiles></WPinternalsConfig>"))
Step-Import $S 'list-inside-list' ($Utf8.GetBytes((Get-ProfileListXml "<FlashProfiles>$(Get-ProfileItem 'Nested.1.0' '1.0' '2.0' $good)</FlashProfiles>")))
Step-Import $S 'bad-profile-text' ($Utf8.GetBytes((Get-ProfileListXml ((Get-ProfileItem 'Before.Bad.1.0' '1.0' '2.0' $good) + (Get-ProfileItem 'Bad.1.0' '1.0' '2.0' 'bad')))))
Step-Import $S 'nil-item' ($Utf8.GetBytes("$ProfileDecl<FlashProfiles $Xsi><FlashProfile xsi:nil='true'/>$(Get-ProfileItem 'After.Nil.1.0' '1.0' '2.0' $good)</FlashProfiles>"))
Step-Import $S 'nil-item-with-content' ($Utf8.GetBytes("$ProfileDecl<FlashProfiles $Xsi>" + (Get-ProfileItem 'Nil.Content.1.0' '1.0' '2.0' $good).Replace('<FlashProfile>', "<FlashProfile xsi:nil='true'>") + '</FlashProfiles>'))
Step-Import $S 'utf8-bom' (Get-Preamble ([Text.UTF8Encoding]::new($true)) (Get-ProfileListXml (Get-ProfileItem ('Bom.' + [char]0xE9) '1.0' '2.0' $good)))
Step-Import $S 'utf16-bom-declared-utf16' (Get-Preamble ([Text.UnicodeEncoding]::new($false, $true)) (Get-ProfileListXml (Get-ProfileItem ('Utf16.' + [char]0xE9) '1.0' '2.0' $good)).Replace('utf-8', 'utf-16'))
Step-Import $S 'utf16-bom-declared-utf8' (Get-Preamble ([Text.UnicodeEncoding]::new($false, $true)) (Get-ProfileListXml (Get-ProfileItem ('Utf16As8.' + [char]0xE9) '1.0' '2.0' $good)))
Step-Import $S 'utf16-bom-no-declaration' (Get-Preamble ([Text.UnicodeEncoding]::new($false, $true)) ("<FlashProfiles>$(Get-ProfileItem ('Utf16Plain.' + [char]0xE9) '1.0' '2.0' $good)</FlashProfiles>"))
Step-Import $S 'utf16be-bom-declared-utf16' (Get-Preamble ([Text.UnicodeEncoding]::new($true, $true)) (Get-ProfileListXml (Get-ProfileItem ('Utf16Be.' + [char]0xE9) '1.0' '2.0' $good)).Replace('utf-8', 'utf-16'))
Step-Import $S 'utf16-without-bom-declared-utf16' ([Text.UnicodeEncoding]::new($false, $false).GetBytes((Get-ProfileListXml (Get-ProfileItem ('Utf16NoBom.' + [char]0xE9) '1.0' '2.0' $good)).Replace('utf-8', 'utf-16')))
Step-Import $S 'utf8-declared-utf16' ($Utf8.GetBytes((Get-ProfileListXml (Get-ProfileItem 'Declared16.1.0' '1.0' '2.0' $good)).Replace('utf-8', 'utf-16')))
Step-Import $S 'declared-latin1' ([Text.Encoding]::Latin1.GetBytes((Get-ProfileListXml (Get-ProfileItem ('Latin1.' + [char]0xE9) '1.0' '2.0' $good)).Replace('utf-8', 'iso-8859-1')))
Step-Import $S 'declared-ascii-with-latin1-byte' ([Text.Encoding]::Latin1.GetBytes((Get-ProfileListXml (Get-ProfileItem ('Ascii.' + [char]0xE9) '1.0' '2.0' $good)).Replace('utf-8', 'us-ascii')))
Step-Import $S 'declared-utf8-with-latin1-byte' ([Text.Encoding]::Latin1.GetBytes((Get-ProfileListXml (Get-ProfileItem ('Bad8.' + [char]0xE9) '1.0' '2.0' $good))))
Step-Import $S 'no-declaration-with-latin1-byte' ([Text.Encoding]::Latin1.GetBytes("<FlashProfiles>$(Get-ProfileItem ('Bad8Plain.' + [char]0xE9) '1.0' '2.0' $good)</FlashProfiles>"))
Step-Import $S 'after-root-text' ($Utf8.GetBytes((Get-ProfileListXml (Get-ProfileItem 'Tail.1.0' '1.0' '2.0' $good)) + 'garbage'))
Step-Import $S 'root-xsi-type' ($Utf8.GetBytes("$ProfileDecl<FlashProfiles $Xsi xsi:type='FlashProfileList'>$(Get-ProfileItem 'Typed.1.0' '1.0' '2.0' $good)</FlashProfiles>"))
Step-Import $S 'root-xsi-type-other' ($Utf8.GetBytes("$ProfileDecl<FlashProfiles $Xsi xsi:type='FlashProfiles'>$(Get-ProfileItem 'TypedWrong.1.0' '1.0' '2.0' $good)</FlashProfiles>"))
Step-Import $S 'root-nil' ($Utf8.GetBytes("$ProfileDecl<FlashProfiles $Xsi xsi:nil='true'>$(Get-ProfileItem 'NilRoot.1.0' '1.0' '2.0' $good)</FlashProfiles>"))
Step-Import $S 'text-between-items' ($Utf8.GetBytes((Get-ProfileListXml ("stray text" + (Get-ProfileItem 'Stray.1.0' '1.0' '2.0' $good) + '<!-- c --><![CDATA[x]]>'))))
Step-Import $S 'line-ends-in-values' ($Utf8.GetBytes((Get-ProfileListXml (Get-ProfileItem "Line`r`nEnd.1.0" " 1.0 " "2.0`n" " AQAA`r`nBAAAAAYAAw== "))))
Step-Export $S (Join-Path $Fixtures 'export-2.xml')
Save-Record -Name 'scenario-profile-import' -Data ([ordered]@{ kind = 'scenario'; name = 'profile-import'; steps = $S })

# --- Lookups in a config that is written by hand. The files it names are made here.

$L = Join-Path $Fixtures 'lookup'
foreach ($name in 'a.ffu', 'b.ffu', 'd.ffu', 'e.ffu', 'f.ffu', 'g.ffu', 'h.ffu', 'p1.ede', 'p2.ede', 'p3.ede', 'p5.hex', 'p6.hex', 'p8.ede', 'p9.ede', 'p10.ede', 'p1.edp', 'w1.secwim', 'w3.secwim') {
    New-File (Join-Path $L $name) | Out-Null
}
[void](New-Item -ItemType Directory -Force -Path (Join-Path $L 'folder.ffu'))
function Get-Lookup([string]$Name) { Join-Path $L $Name }
$A = 'AA' * 32; $B = 'BB' * 32; $C = 'CC' * 32; $D = 'DD' * 32; $E3 = 'EE' * 32
$lookupConfig = [ordered]@{
    FlashProfiles = @(
        [ordered]@{ Type = 'RM-1045'; PlatformID = $P930; PhoneFirmware = '02540.00019.15236.45004'; FfuFirmware = '02540.00019.15236.45004'; FillSize = 0x60000; HeaderSize = 0x80000; Gap = $true; Async = $true }
    )
    FFURepository = @(
        [ordered]@{ PlatformID = 'Nokia.MSM8974.P6180'; FirmwareVersion = '02540.00019.14522.26000'; OSVersion = '8.10.14219.341'; Path = (Get-Lookup 'a.ffu') },
        [ordered]@{ PlatformID = 'Nokia.MSM8974.P6180'; FirmwareVersion = '02540.00019.15236.45004'; OSVersion = '10.0.10586.318'; Path = (Get-Lookup 'b.ffu') },
        [ordered]@{ PlatformID = 'Nokia.MSM8974.P6180'; FirmwareVersion = '02540.00019.14522.26000'; OSVersion = '10.0.15063.297'; Path = (Get-Lookup 'missing.ffu') },
        [ordered]@{ PlatformID = 'Microsoft.MSM8992.P6218'; FirmwareVersion = '01078.00053.16236.35000'; OSVersion = '10.0.10586.107'; Path = (Get-Lookup 'd.ffu').ToUpperInvariant() },
        [ordered]@{ PlatformID = ''; FirmwareVersion = 'any'; OSVersion = '10.0.10586.318 '; Path = (Get-Lookup 'e.ffu') },
        [ordered]@{ PlatformID = 'NOKIA.MSM8226.p6204'; FirmwareVersion = $null; OSVersion = $null; Path = (Get-Lookup 'f.ffu') },
        [ordered]@{ PlatformID = 'Nokia.MSM8974.P6180.2.2.9'; FirmwareVersion = '1'; OSVersion = '10.0.15254.158 (dev)'; Path = (Get-Lookup 'g.ffu') },
        [ordered]@{ PlatformID = ('Caf' + [char]0xC9 + '.1'); FirmwareVersion = '1'; OSVersion = ''; Path = (Get-Lookup 'h.ffu') },
        [ordered]@{ PlatformID = 'Folder.Platform'; FirmwareVersion = '1'; OSVersion = '10.0.10240.16384'; Path = (Get-Lookup 'folder.ffu') },
        [ordered]@{ PlatformID = 'No.Path'; FirmwareVersion = '1'; OSVersion = '10.0.10011.16384'; Path = $null },
        [ordered]@{ PlatformID = 'Empty.Path'; FirmwareVersion = '1'; OSVersion = '8.10.12393.890'; Path = '' }
    )
    SecWimRepository = @(
        [ordered]@{ FirmwareVersion = '1.0'; Path = (Get-Lookup 'w1.secwim') },
        [ordered]@{ FirmwareVersion = '2.0'; Path = (Get-Lookup 'missing.secwim') },
        [ordered]@{ FirmwareVersion = '2.0'; Path = (Get-Lookup 'w3.secwim') },
        [ordered]@{ FirmwareVersion = $null; Path = (Get-Lookup 'w1.secwim') }
    )
    EmergencyRepository = @(
        [ordered]@{ Type = 'RM-1045'; RKH = $A; ProgrammerPath = (Get-Lookup 'p1.ede'); PayloadPath = (Get-Lookup 'p1.edp') },
        [ordered]@{ Type = 'RM-1085'; RKH = $B; ProgrammerPath = (Get-Lookup 'p2.ede'); PayloadPath = (Get-Lookup 'missing.edp') },
        [ordered]@{ Type = 'RM-1104'; RKH = $B; ProgrammerPath = (Get-Lookup 'p3.ede'); PayloadPath = $null },
        [ordered]@{ Type = 'RM-1116'; RKH = $B; ProgrammerPath = (Get-Lookup 'missing4.ede'); PayloadPath = $null },
        [ordered]@{ Type = 'RM-820'; RKH = $null; ProgrammerPath = (Get-Lookup 'p5.hex'); PayloadPath = '' },
        [ordered]@{ Type = 'RM-821'; RKH = $null; ProgrammerPath = (Get-Lookup 'p6.hex'); PayloadPath = $null },
        [ordered]@{ Type = 'RM-999'; RKH = $C; ProgrammerPath = (Get-Lookup 'missing7.ede'); PayloadPath = $null },
        [ordered]@{ Type = 'RM-999'; RKH = $D; ProgrammerPath = (Get-Lookup 'p8.ede'); PayloadPath = $null },
        [ordered]@{ Type = 'RM-1045'; RKH = $E3; ProgrammerPath = (Get-Lookup 'p9.ede'); PayloadPath = $null },
        [ordered]@{ Type = $null; RKH = ''; ProgrammerPath = (Get-Lookup 'p10.ede'); PayloadPath = $null },
        [ordered]@{ Type = 'RM-0'; RKH = 'AA'; ProgrammerPath = $null; PayloadPath = $null }
    )
}
Clear-ConfigFile
Invoke-Model (New-Config $lookupConfig) 'WriteConfig' | Out-Null
$lookupFile = Get-ConfigHex
Set-AppConfig (Read-Config)
$S = [Collections.ArrayList]::new()
Step-Exists $S
foreach ($query in @(
        @($A, 'RM-1045'), @($A, 'RM-1'), @($A.ToLowerInvariant(), 'RM-1045'), @($A, $null),
        @($B, 'RM-1104'), @($B, 'RM-1085'), @($B, 'RM-1116'), @($B, 'rm-1104'), @($B, 'RM-1045'), @($B, $null),
        @($C, 'RM-999'), @($C, 'RM-1'), @($C, 'RM-1116'),
        @($D, 'RM-1'), @($E3, 'RM-1045'),
        @($null, 'RM-821'), @($null, 'RM-820'), @($null, 'RM-1'), @($null, $null),
        @(('FF' * 32), 'RM-1045'), @(('FF' * 32), 'RM-999'), @(('FF' * 32), 'RM-1116'), @(('FF' * 32), 'RM-1'), @(('FF' * 32), $null), @(('FF' * 32), 'rm-1045'),
        @('', 'RM-1'), @('', $null), @('AA', 'RM-0'), @(('AA' * 31), 'RM-1'), @(('AA' * 33), 'RM-1')
    )) {
    Step-ProgrammerPath $S $query[0] $query[1]
}
foreach ($platform in $P930, 'NOKIA.MSM8974.P6180.2.2', 'Nokia.MSM8974.P6180', 'Nokia.MSM8974.P618', 'Nokia.MSM8974.P6180.2.2.9', 'Nokia.MSM8974.P6180.2.2.9.1',
    'Microsoft.MSM8992.P6218.1.0', 'Nokia.MSM8226.P6204.2.0', ('caf' + [char]0xE9 + '.1.2'), ('CAF' + [char]0xC9 + '.1.2'), 'cafe.1.2', 'Folder.Platform.1', 'No.Path.1', 'Empty.Path.1', 'Unknown.Platform', '') {
    Step-ProfileFfus $S $platform
}
foreach ($query in @(
        @($P930, '02540.00019.15236.45004'), @($P930, '02540.00019.14522.26000'), @($P930, '0'),
        @('Nokia.MSM8226.P6204.2.0', '02177.00000.15481.38000'), @('Nokia.MSM8226.P6204.2.0', '0'),
        @('Microsoft.MSM8992.P6218.1.0', '01078.00053.16236.35000'), @('Unknown.Platform', '1'), @('Nokia.MSM8974.P6180.2.2.9', '1')
    )) {
    Step-SelectProfileFfu $S $query[0] $query[1]
}
Step-DonorFfus $S 'SecureBootHack-V2-EFIESP'
Step-DonorFfus $S 'SecureBootHack-V1.1-EFIESP'
Step-DonorFfus $S 'SecureBootHack-V1-EFIESP'
Step-DonorFfus $S 'RootAccess-MainOS'
foreach ($firmware in '1.0', '2.0', '3.0', $null, '') { Step-SecWimPath $S $firmware }
Step-RemoveFfu $S (Get-Lookup 'D.FFU')
Step-RemoveSecWim $S (Get-Lookup 'W1.SECWIM')
Step-RemoveEmergency $S (Get-Lookup 'P9.EDE')
Step-RemoveEmergency $S ''
Step-RemoveFfu $S ''
Save-Record -Name 'scenario-lookups' -Data ([ordered]@{ kind = 'scenario'; name = 'lookups'; start = $lookupFile; steps = $S })

# --- Entries without files behind them: adding, adding again, removing

$S = Start-Scenario
Step-AddFfuEntry $S 'X:\Images\One.ffu' 'Some.Platform' $null $null
Step-AddFfuEntry $S 'X:\Images\One.ffu' 'Some.Platform' $null $null
Step-AddFfuEntry $S 'X:\Images\One.ffu' 'Some.Platform' '1.2.3' $null
Step-AddFfuEntry $S 'x:\images\ONE.FFU' 'Some.Platform' '1.2.3' '10.0.1.2'
Step-AddFfuEntry $S 'X:\Images\One.ffu' 'some.platform' '1.2.3' $null
Step-AddFfuEntry $S 'X:\Images\One.ffu' 'Some.Platform' '1.2.3 ' $null
Step-AddFfuEntry $S 'X:/Images/One.ffu' 'Some.Platform' '1.2.3' $null
Step-AddFfuEntry $S ('X:\K' + [char]0xE9 + 'pek\' + [char]0x150 + '.ffu') 'Some.Platform' '1' '2'
Step-AddFfuEntry $S ('x:\k' + [char]0xC9 + 'PEK\' + [char]0x151 + '.FFU') 'Some.Platform' '1' '2'
Step-AddFfuEntry $S 'X:\Images\Two.ffu' $null $null $null
Step-AddFfuEntry $S 'X:\Images\Two.ffu' $null $null $null
Step-AddFfuEntry $S 'X:\Images\Two.ffu' '' '' ''
Step-RemoveFfu $S 'X:\IMAGES\one.FFU'
Step-RemoveFfu $S 'X:\IMAGES\one.FFU'
Step-RemoveFfu $S ('X:\k' + [char]0xE9 + 'pek\' + [char]0x151 + '.ffu')
Step-RemoveFfu $S 'X:\Images\Two.ffu '
Step-AddSecWim $S 'X:\Images\mmos.secwim' '1.0'
Step-AddSecWim $S 'X:\Images\MMOS.secwim' '1.0'
Step-AddSecWim $S 'X:\Images\mmos.secwim' '2.0'
Step-AddSecWim $S 'X:\Images\mmos.secwim' $null
Step-AddSecWim $S 'X:\Images\mmos.secwim' $null
Step-AddSecWim $S 'X:\Images\other.secwim' ''
Step-RemoveSecWim $S 'x:\images\MMOS.SECWIM'
Step-RemoveSecWim $S 'x:\images\MMOS.SECWIM'
Step-AddEmergency $S 'RM-1' 'X:\Images\missing.ede' $null
Step-AddEmergency $S 'RM-1' 'X:\Images\missing.ede' 'X:\Images\missing.edp'
Step-RemoveEmergency $S 'X:\Images\missing.ede'
Step-RemoveFfu $S 'X:\Images\Two.ffu'
Step-RemoveSecWim $S 'X:\Images\other.secwim'
Save-Record -Name 'scenario-entries' -Data ([ordered]@{ kind = 'scenario'; name = 'entries'; steps = $S })

# --- The same with real images and real emergency files

$images = @()
$programmers = @()
if (Test-Path -LiteralPath $Repository) {
    $images = @(Get-ChildItem -LiteralPath $Repository -Recurse -File | Where-Object { $_.Extension -in '.ffu', '.ffupart' } | Sort-Object FullName | ForEach-Object FullName)
    $programmers = @(Get-ChildItem -LiteralPath $Repository -Recurse -File -Filter '*.ede' | Sort-Object FullName | ForEach-Object FullName)
}
if ($images.Count -gt 0 -and $programmers.Count -gt 0) {
    $S = Start-Scenario
    foreach ($image in $images) { Step-AddFfu $S $image }
    Step-AddFfu $S $images[0]
    Step-AddFfu $S $images[0].ToUpperInvariant()
    Step-AddFfu $S (Join-Path $Repository 'no-such-image.ffu')
    Step-AddFfu $S $programmers[0]
    Step-AddFfu $S ''
    Step-AddFfu $S $Repository
    Step-Exists $S
    foreach ($platform in $P930, 'Nokia.MSM8226.P6204.2.0', 'Microsoft.MSM8992.P6218.1.0', 'Nokia.MSM8974', 'Unknown.Platform') { Step-ProfileFfus $S $platform }
    Step-SelectProfileFfu $S $P930 $F930
    Step-SelectProfileFfu $S 'Nokia.MSM8226.P6204.2.0' '02177.00000.15481.38000'
    Step-SelectProfileFfu $S 'Microsoft.MSM8992.P6218.1.0' '01078.00053.16236.35000'
    Step-DonorFfus $S 'SecureBootHack-V2-EFIESP'
    Step-DonorFfus $S 'SecureBootHack-V1.1-EFIESP'
    foreach ($programmer in $programmers) {
        $folder = [IO.Path]::GetDirectoryName($programmer)
        $type = [IO.Path]::GetFileName($folder)
        $payload = @(Get-ChildItem -LiteralPath $folder -File -Filter '*.edp' | ForEach-Object FullName)
        Step-AddEmergency $S $type $programmer $(if ($payload.Count -gt 0) { $payload[0] } else { $null })
    }
    $firstType = [IO.Path]::GetFileName([IO.Path]::GetDirectoryName($programmers[0]))
    Step-AddEmergency $S $firstType $programmers[0] $null
    Step-AddEmergency $S $firstType $programmers[0].ToUpperInvariant() 'X:\Other\payload.edp'
    Step-AddEmergency $S $firstType $programmers[0] 'x:\other\PAYLOAD.edp'
    Step-AddEmergency $S 'RM-0000' $programmers[0] $null
    Step-AddEmergency $S 'RM-0001' (Join-Path $Repository 'no-such-programmer.ede') $null
    foreach ($other in @(Get-ChildItem -LiteralPath $Repository -Recurse -File | Where-Object { $_.Extension -in '.edp', '.xml', '.zip' } | Sort-Object FullName | ForEach-Object FullName)) {
        Step-AddEmergency $S 'RM-0002' $other $null
    }
    Step-AddEmergency $S 'RM-0003' (New-File (Join-Path $Fixtures 'three-bytes.ede')) $null
    Step-AddEmergency $S 'RM-0004' (New-File (Join-Path $Fixtures 'empty.ede') ([byte[]]@())) $null
    Step-AddEmergency $S 'RM-0005' (New-File (Join-Path $Fixtures 'zeros.ede') ([byte[]]::new(4096))) $null
    Step-Exists $S
    foreach ($entry in @((Get-AppConfig).EmergencyRepository)) {
        $rkh = Get-HexOrNull $entry.RKH
        Step-ProgrammerPath $S $rkh $entry.Type
        Step-ProgrammerPath $S $rkh 'RM-none'
    }
    Step-ProgrammerPath $S ('00' * 32) 'RM-0000'
    Step-RemoveEmergency $S $programmers[0].ToLowerInvariant()
    Step-RemoveFfu $S $images[0].ToLowerInvariant()
    Step-RemoveFfu $S $images[0]
    Save-Record -Name 'scenario-real-files' -Data ([ordered]@{ kind = 'scenario'; name = 'real-files'; steps = $S })
} else {
    Write-Host "  note: no images and emergency files in $Repository; the scenario with real files is left out"
}

# ---------------------------------------------------------------------------
# Importing emergency files from folders
# ---------------------------------------------------------------------------

$productTypes = [Collections.ArrayList]::new()
foreach ($name in $null, '', 'RM-1085', 'RM1085_fh.edp', 'rm-1085', 'Rm1085', 'RM-820', 'RM-82', 'RM-12345', 'RM-1234x', 'RM--1085', 'RM 1085', ' RM-1085', 'XRM-1085', 'RM-1085-RM-1104',
    'RM-1085.zip', 'RM1104_fh.edp', 'RM-0001', 'RM-001', 'RM1', ('RM-' + [char]0x661 + [char]0x662 + [char]0x663), ('RM-' + [char]0xFF11 + [char]0xFF12 + [char]0xFF13), ('RM-1234' + [char]0x665),
    ('R' + [char]0x4D + '-1085'), ('R' + [char]0x1E3F + '-1085'), ([string][char]0x211B + 'M-1085'), "RM-1085`n", "`nRM-1085", 'RM-123', 'RM-1234', 'RM-12', 'RM-', 'RM') {
    [void]$productTypes.Add([ordered]@{ name = $name; type = ((Get-ModelType 'WPinternals.Config.EmergencyFileImporter').GetMethod('GetProductType', $script:UsbAll).Invoke($null, @($name))) })
}
Save-Record -Name 'emergency-product-type' -Data ([ordered]@{ kind = 'emergency-product-type'; cases = $productTypes })

$describeCases = [Collections.ArrayList]::new()
$resultType = Get-ModelType 'WPinternals.Config.EmergencyImportResult'
foreach ($case in @(
        @(0, 0, 0, 0), @(1, 0, 0, 0), @(2, 0, 0, 0), @(0, 1, 0, 0), @(0, 0, 1, 0), @(0, 0, 0, 1), @(0, 0, 0, 2), @(0, 0, 2, 0),
        @(1, 1, 1, 1), @(3, 2, 2, 2), @(0, 5, 0, 3), @(1, 0, 1, 0), @(12, 0, 0, 1)
    )) {
    $result = New-Model 'WPinternals.Config.EmergencyImportResult'
    for ($i = 0; $i -lt $case[0]; $i++) { (Get-Member2 $result 'AddedTypes').Add("RM-$i") }
    Set-Member2 $result 'AlreadyPresent' ([int]$case[1])
    Set-Member2 $result 'Failed' ([int]$case[2])
    for ($i = 0; $i -lt $case[3]; $i++) { (Get-Member2 $result 'LegacyFolders').Add("folder-$i") }
    [void]$describeCases.Add([ordered]@{
            added = $case[0]; already_present = $case[1]; failed = $case[2]; legacy = $case[3]
            total = (Get-Member2 $result 'Total'); text = (Invoke-Static 'WPinternals.Config.EmergencyFileImporter' 'Describe' @(, $result))
        })
}
Save-Record -Name 'emergency-describe' -Data ([ordered]@{ kind = 'emergency-describe'; cases = $describeCases })

$importDescribe = [Collections.ArrayList]::new()
foreach ($case in @(@(0, 0, 0), @(1, 0, 0), @(2, 0, 0), @(0, 1, 0), @(0, 0, 1), @(0, 3, 2), @(1, 1, 1), @(5, 2, 0), @(0, 0, 7))) {
    $result = New-Model 'WPinternals.Config.FlashProfileImportResult'
    Set-Member2 $result 'Added' ([int]$case[0]); Set-Member2 $result 'AlreadyKnown' ([int]$case[1]); Set-Member2 $result 'NotValid' ([int]$case[2])
    [void]$importDescribe.Add([ordered]@{ added = $case[0]; already_known = $case[1]; not_valid = $case[2]; text = (Invoke-Static $StoreType 'Describe' @(, $result)) })
}
Save-Record -Name 'profile-import-describe' -Data ([ordered]@{ kind = 'profile-import-describe'; cases = $importDescribe })

if ($programmers.Count -gt 0) {
    $signed = [IO.File]::ReadAllBytes($programmers[0])
    $other = [IO.File]::ReadAllBytes($programmers[$programmers.Count - 1])
    $T = Join-Path $Fixtures 'emergency'
    $bom = [Text.UTF8Encoding]::new($true)
    function New-Text([string]$Path, [string]$Text) { New-File $Path (Get-Preamble $bom $Text) | Out-Null }
    function Get-EmergencyConfig([string]$Inner) { "<?xml version=`"1.0`" encoding=`"utf-8`"?>`r`n<emergency_flash_config>`r`n$Inner`r`n</emergency_flash_config>" }

    New-File "$T\RM-1045\MPRG8974_fh.ede" $signed | Out-Null
    New-File "$T\RM-1045\RM1045_fh.edp" | Out-Null
    New-File "$T\RM-1045\notes.txt" | Out-Null

    New-Text "$T\Configured\RM-1104\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_images><first_boot_image image_id="13" image_path="MPRG.ede" programmer="true" /></first_boot_images><second_boot_firehose_single_image><firehose_image image_partition="EMERGENCY" image_path="payload.edp" signed="true" /></second_boot_firehose_single_image>')
    New-File "$T\Configured\RM-1104\MPRG.ede" $other | Out-Null
    New-File "$T\Configured\RM-1104\payload.edp" | Out-Null
    New-File "$T\Configured\RM-1104\ignored.ede" $signed | Out-Null

    New-Text "$T\Configured\RM-1105\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_image image_path="first.ede" programmer="false" /><first_boot_image image_path="second.ede" programmer="true" />')
    New-File "$T\Configured\RM-1105\first.ede" $other | Out-Null
    New-File "$T\Configured\RM-1105\second.ede" $signed | Out-Null

    New-Text "$T\Configured\RM-1106\emergency_flash_config.xml" (Get-EmergencyConfig '<a><b><first_boot_image image_path="first.ede" /><first_boot_image image_path="second.ede" programmer="TRUE" /></b></a><firehose_image /><firehose_image image_path="late.edp" />')
    New-File "$T\Configured\RM-1106\first.ede" $signed | Out-Null
    New-File "$T\Configured\RM-1106\second.ede" $other | Out-Null
    New-File "$T\Configured\RM-1106\late.edp" | Out-Null

    New-Text "$T\Configured\RM-1107\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_image image_path="gone.ede" programmer="true" />')
    New-Text "$T\Configured\RM-1108\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_image image_path="here.ede" programmer="true" /><firehose_image image_path="gone.edp" />')
    New-File "$T\Configured\RM-1108\here.ede" $signed | Out-Null
    New-Text "$T\Configured\RM-1109\emergency_flash_config.xml" (Get-EmergencyConfig '<something_else image_path="x.ede" />')
    New-File "$T\Configured\RM-1109\x.ede" $signed | Out-Null
    New-Text "$T\Configured\RM-1110\emergency_flash_config.xml" '<emergency_flash_config><first_boot_image image_path="x.ede">'
    New-File "$T\Configured\RM-1110\x.ede" $signed | Out-Null
    New-Text "$T\Configured\RM-1111\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_image programmer="true" /><first_boot_image image_path="named.ede" />')
    New-File "$T\Configured\RM-1111\named.ede" $signed | Out-Null
    New-Text "$T\Configured\RM-1112\emergency_flash_config.xml" (Get-EmergencyConfig '<x:first_boot_image xmlns:x="urn:x" image_path="prefixed.ede" programmer="true" /><first_boot_image image_path="sub\plain.ede" programmer=" true" /><x:firehose_image xmlns:x="urn:x" image_path="prefixed.edp" />')
    New-File "$T\Configured\RM-1112\prefixed.ede" $other | Out-Null
    New-File "$T\Configured\RM-1112\sub\plain.ede" $signed | Out-Null
    New-Text "$T\Configured\NoType\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_image image_path="x.ede" programmer="true" /><firehose_image image_path="RM1113_fh.edp" />')
    New-File "$T\Configured\NoType\x.ede" $signed | Out-Null
    New-File "$T\Configured\NoType\RM1113_fh.edp" | Out-Null
    New-Text "$T\Configured\rm-1114\EMERGENCY_FLASH_CONFIG.XML" (Get-EmergencyConfig '<first_boot_image image_path="X.EDE" programmer="true" /><firehose_image image_path="&#x52;M1114&amp;.edp" />')
    New-File "$T\Configured\rm-1114\x.ede" $signed | Out-Null
    New-File "$T\Configured\rm-1114\RM1114&.edp" | Out-Null
    New-Text "$T\Configured\RM-1115\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_image image_path="x.ede" programmer="true" /><firehose_image image_path="" />')
    New-File "$T\Configured\RM-1115\x.ede" $signed | Out-Null
    New-Text "$T\Configured\RM-1116\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_image image_path="" programmer="true" />')
    New-Text "$T\Configured\RM-1117\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_image image_path="unsigned.ede" programmer="true" />')
    New-File "$T\Configured\RM-1117\unsigned.ede" ([byte[]]::new(4096)) | Out-Null
    New-Text "$T\Configured\RM-1118\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_image image_path="..\RM-1117\..\RM-1118\x.ede" programmer="true" /><firehose_image image_path="./y.edp" />')
    New-File "$T\Configured\RM-1118\x.ede" $signed | Out-Null
    New-File "$T\Configured\RM-1118\y.edp" | Out-Null
    New-Text "$T\Configured\RM-1119\emergency_flash_config.xml" (Get-EmergencyConfig "<first_boot_image image_path=`"$T\Configured\RM-1118\x.ede`" programmer=`"true`" />")
    New-File "$T\Configured\RM-1120\emergency_flash_config.xml" ($Utf8.GetBytes('<emergency_flash_config xmlns="urn:other"><first_boot_image image_path="x.ede" programmer="true" /></emergency_flash_config>')) | Out-Null
    New-File "$T\Configured\RM-1120\x.ede" $signed | Out-Null
    New-File "$T\Configured\RM-1121\emergency_flash_config.xml" ($Utf8.GetBytes('<first_boot_image image_path="x.ede" programmer="true"><first_boot_image image_path="inner.ede" /><firehose_image image_path="inner.edp"/></first_boot_image>')) | Out-Null
    New-File "$T\Configured\RM-1121\x.ede" $signed | Out-Null
    New-File "$T\Configured\RM-1121\inner.ede" $other | Out-Null
    New-File "$T\Configured\RM-1121\inner.edp" | Out-Null
    New-File "$T\Configured\RM-1122\emergency_flash_config.xml" ([byte[]]@()) | Out-Null
    New-File "$T\Configured\RM-1122\x.ede" $signed | Out-Null
    New-File "$T\Configured\RM-1123\emergency_flash_config.xml" (Get-Preamble ([Text.UnicodeEncoding]::new($false, $true)) (Get-EmergencyConfig '<first_boot_image image_path="x.ede" programmer="true" />').Replace('utf-8', 'utf-16')) | Out-Null
    New-File "$T\Configured\RM-1123\x.ede" $signed | Out-Null
    New-Text "$T\Configured\RM-1124\emergency_flash_config.xml" ('<!DOCTYPE emergency_flash_config [<!ENTITY name "x.ede">]>' + "`r`n" + '<emergency_flash_config><first_boot_image image_path="&name;" programmer="true" /></emergency_flash_config>')
    New-File "$T\Configured\RM-1124\x.ede" $signed | Out-Null
    New-Text "$T\Configured\RM-1125\emergency_flash_config.xml" ((Get-EmergencyConfig '<first_boot_image image_path="x.ede" programmer="true" />') + '<trailing/>')
    New-File "$T\Configured\RM-1125\x.ede" $signed | Out-Null
    New-Text "$T\Configured\RM-1126\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_image image_path="x.ede" programmer="true" /><firehose_image image_path="y.edp" />')
    New-File "$T\Configured\RM-1126\x.ede" $signed | Out-Null
    [void](New-Item -ItemType Directory -Force -Path "$T\Configured\RM-1126\y.edp")

    New-Text "$T\Legacy\RM-820\emergency_flash_config.xml" (Get-EmergencyConfig "`t<hex_flasher image_path=`"FAST8960.hex`" />`r`n`t<mbn_image image_path=`"RM820_msimage.mbn`" />")
    New-File "$T\Legacy\RM-820\FAST8960.hex" | Out-Null
    New-File "$T\Legacy\RM-820\RM820_msimage.mbn" | Out-Null
    New-File "$T\Legacy\RM-821\a.hex" | Out-Null
    New-File "$T\Legacy\RM-821\b.mbn" | Out-Null
    New-File "$T\Legacy\RM-822\only.hex" | Out-Null
    New-File "$T\Legacy\RM-823\a.hex" | Out-Null
    New-File "$T\Legacy\RM-823\b.mbn" | Out-Null
    New-File "$T\Legacy\RM-823\c.ede" $signed | Out-Null
    New-File "$T\Legacy\RM-823\c.edp" | Out-Null
    New-File "$T\Legacy\Unnamed\a.HEX" | Out-Null
    New-File "$T\Legacy\Unnamed\b.MBN" | Out-Null
    New-File "$T\Legacy\RM-824\a.hex" | Out-Null
    New-File "$T\Legacy\RM-824\hidden.mbn" | Out-Null
    [IO.File]::SetAttributes("$T\Legacy\RM-824\hidden.mbn", [IO.FileAttributes]::Hidden)
    New-File "$T\Legacy\RM-825\hidden.hex" | Out-Null
    New-File "$T\Legacy\RM-825\b.mbn" | Out-Null
    [IO.File]::SetAttributes("$T\Legacy\RM-825\hidden.hex", [IO.FileAttributes]::Hidden)

    New-File "$T\Loose\NoType\x.ede" $signed | Out-Null
    New-File "$T\Loose\NoType\y.edp" | Out-Null
    New-File "$T\Loose\FromPayload\x.ede" $signed | Out-Null
    New-File "$T\Loose\FromPayload\RM1085_fh.edp" | Out-Null
    New-File "$T\Loose\rm1090_extra\x.ede" $other | Out-Null
    New-File "$T\Loose\RM-12345\x.ede" $signed | Out-Null
    New-File "$T\Loose\RM-1091\one.ede" $signed | Out-Null
    New-File "$T\Loose\RM-1091\two.ede" $other | Out-Null
    New-File "$T\Loose\RM-1092\x.ede" $signed | Out-Null
    New-File "$T\Loose\RM-1092\one.edp" | Out-Null
    New-File "$T\Loose\RM-1092\two.edp" | Out-Null
    New-File "$T\Loose\RM-1093\zeros.ede" ([byte[]]::new(4096)) | Out-Null
    New-File "$T\Loose\RM-1094\tiny.ede" | Out-Null
    New-File "$T\Loose\RM-1094b\empty.ede" ([byte[]]@()) | Out-Null
    New-File "$T\Deep\a\b\RM-1095\x.ede" $signed | Out-Null
    New-File "$T\Deep\a\b\RM-1095\RM1095_fh.edp" | Out-Null
    New-File "$T\Hidden\RM-1096\x.ede" $signed | Out-Null
    [IO.File]::SetAttributes("$T\Hidden\RM-1096", [IO.FileAttributes]'Directory,Hidden')
    New-File "$T\Loose\RM-1097\hidden.ede" $signed | Out-Null
    [IO.File]::SetAttributes("$T\Loose\RM-1097\hidden.ede", [IO.FileAttributes]::Hidden)
    New-File "$T\Loose\RM-1098\seen.ede" $signed | Out-Null
    New-File "$T\Loose\RM-1098\hidden.ede" $other | Out-Null
    [IO.File]::SetAttributes("$T\Loose\RM-1098\hidden.ede", [IO.FileAttributes]::Hidden)
    New-File "$T\Loose\RM-1099\X.EDE" $signed | Out-Null
    New-File "$T\Loose\RM-1099\Y.EDP" | Out-Null
    New-File "$T\Loose\RM-1100\x.ede" $signed | Out-Null
    New-File "$T\Loose\RM-1100\system.edp" | Out-Null
    [IO.File]::SetAttributes("$T\Loose\RM-1100\system.edp", [IO.FileAttributes]::System)
    New-File "$T\Loose\RM-1101\x.ede" $signed | Out-Null
    New-File "$T\Loose\RM-1101\x.edp.bak" | Out-Null
    New-File "$T\Loose\RM-1101\x.edex" | Out-Null
    New-File "$T\Loose\RM-1101\ede" | Out-Null
    New-File "$T\Loose\RM-1102.ede\x.ede" $signed | Out-Null
    [void](New-Item -ItemType Directory -Force -Path "$T\Loose\RM-1102.ede\folder.ede")
    New-File "$T\Loose\RM-1103\.ede" $signed | Out-Null
    New-Text "$T\Hidden\RM-1103\emergency_flash_config.xml" (Get-EmergencyConfig '<first_boot_image image_path="x.ede" programmer="true" />')
    New-File "$T\Hidden\RM-1103\x.ede" $signed | Out-Null
    [IO.File]::SetAttributes("$T\Hidden\RM-1103\emergency_flash_config.xml", [IO.FileAttributes]::Hidden)
    New-File "$T\Order\b\RM-1130\x.ede" $signed | Out-Null
    New-File "$T\Order\B.a\RM-1131\x.ede" $signed | Out-Null
    New-File "$T\Order\a_\RM-1132\x.ede" $signed | Out-Null
    New-File "$T\Order\A-\RM-1133\x.ede" $signed | Out-Null
    New-File "$T\Order\a\RM-1134\x.ede" $signed | Out-Null
    New-File "$T\Order\a b\RM-1135\x.ede" $signed | Out-Null
    New-File ("$T\Order\" + [char]0xE9 + "\RM-1136\x.ede") $signed | Out-Null
    New-File "$T\Order\Z\RM-1137\x.ede" $signed | Out-Null
    New-File "$T\Order\a\RM-1134\sub\RM-1138\x.ede" $signed | Out-Null
    New-File "$T\Order\a.b\RM-1139\x.ede" $signed | Out-Null

    # Entries that are there before the import, each with something else than what the folder holds now
    New-File "$T\Loose\RM-1140\x.ede" $signed | Out-Null
    New-File "$T\Loose\RM-1140\new.edp" | Out-Null
    New-File "$T\Loose\RM-1141\x.ede" $signed | Out-Null
    New-File "$T\Loose\RM-1142\x.ede" $signed | Out-Null
    New-File "$T\Loose\RM-1143\x.ede" $signed | Out-Null
    New-File "$T\Loose\RM-1143\same.edp" | Out-Null

    $S = Start-Scenario
    Step-AddEmergency $S 'RM-1140' "$T\Loose\RM-1140\x.ede" "$T\Loose\RM-1140\old.edp"
    Step-AddEmergency $S 'RM-1141' "$T\Loose\RM-1141\x.ede" "$T\Loose\RM-1141\gone.edp"
    Step-AddEmergency $S 'RM-9142' "$T\Loose\RM-1142\x.ede" $null
    Step-AddEmergency $S 'RM-1143' "$T\LOOSE\rm-1143\X.EDE" "$T\LOOSE\rm-1143\SAME.EDP"
    Step-ImportEmergency $S $T
    Step-Exists $S
    Step-ImportEmergency $S $T
    Step-ImportEmergency $S "$T\Loose\RM-1099"
    Step-ImportEmergency $S "$T\Deep\"
    Step-ImportEmergency $S ($T.Replace('\', '/') + '/Configured/RM-1104')
    Step-ImportEmergency $S "$T\Loose\RM-1102.ede\x.ede"
    Step-ImportEmergency $S "$T\no-such-folder"
    Step-ImportEmergency $S "$T\Legacy"
    Step-ImportEmergency $S "$T\RM-1045\..\Loose\.\RM-1099"
    Step-ImportEmergency $S ''
    Save-Record -Name 'scenario-emergency-import' -Data ([ordered]@{ kind = 'scenario'; name = 'emergency-import'; root = $T; signed = $programmers[0]; other = $programmers[$programmers.Count - 1]; steps = $S })

    $S = Start-Scenario
    Step-ImportEmergency $S $Repository
    Step-ImportEmergency $S $Repository
    Save-Record -Name 'scenario-emergency-import-repository' -Data ([ordered]@{ kind = 'scenario'; name = 'emergency-import-repository'; steps = $S })
}

if ($EmergencyFiles -and (Test-Path -LiteralPath $EmergencyFiles)) {
    $S = Start-Scenario
    Step-ImportEmergency $S $EmergencyFiles
    Step-ImportEmergency $S $EmergencyFiles
    $seen = @{}
    foreach ($entry in @((Get-AppConfig).EmergencyRepository)) {
        $rkh = Get-HexOrNull $entry.RKH
        if (-not $seen.ContainsKey($rkh)) {
            $seen[$rkh] = $true
            Step-ProgrammerPath $S $rkh 'RM-none'
        }
        Step-ProgrammerPath $S $rkh $entry.Type
    }
    Step-ProgrammerPath $S ('00' * 32) 'RM-1085'
    Step-ProgrammerPath $S ('00' * 32) 'RM-820'
    # The older loader sets are not imported. Adding one by hand shows what the original makes of a hex file.
    $hexFiles = @(Get-ChildItem -LiteralPath $EmergencyFiles -Recurse -File -Filter '*.hex' | Sort-Object FullName | Select-Object -First 2 | ForEach-Object FullName)
    foreach ($file in $hexFiles) {
        $folder = [IO.Path]::GetDirectoryName($file)
        $image = @(Get-ChildItem -LiteralPath $folder -File -Filter '*.mbn' | ForEach-Object FullName)
        Step-AddEmergency $S ([IO.Path]::GetFileName($folder)) $file $(if ($image.Count -gt 0) { $image[0] } else { $null })
    }
    Step-ProgrammerPath $S $null 'RM-none'
    Save-Record -Name 'scenario-emergency-files' -Data ([ordered]@{ kind = 'scenario'; name = 'emergency-files'; steps = $S })
} else {
    Write-Host '  note: no folder with emergency files was given (-EmergencyFiles or WPI_EMERGENCY_FILES); that import is left out'
}

# ---------------------------------------------------------------------------
# The client of the shared profiles service
# ---------------------------------------------------------------------------
#
# Nothing here reaches the network: the handler inside the HttpClient of the original is
# replaced by one that records the request and gives a prepared answer. The original's
# Report is not called, because it reads the user's consent from the registry and writes
# an install ID there. What Report sends is made here in the same way: the same anonymous
# type of the original, sent by the same client with the same call.

if (-not $HasSharedClient) {
    # The User-Agent of the downloads is in the older builds too, and the client sends the same.
    $userAgent = (Get-ModelType 'WPinternals.Models.Lumia.LumiaDB.LumiaDbModel').GetField('UserAgent', $script:UsbAll)
    Save-Record -Name 'shared-not-recorded' -Data ([ordered]@{
            kind = 'shared-not-recorded'; assembly = $Assembly; app_version = $script:UsbAsm.GetName().Version.ToString()
            user_agent = $(if ($userAgent) { $userAgent.GetValue($null) } else { $null })
        })
    Write-Host "  note: $Assembly has no shared profile client; it is not recorded"
} else {

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Net;
using System.Net.Http;
using System.Text;
using System.Threading;
using System.Threading.Tasks;

namespace WpiRepoOracle
{
    public sealed class CannedHandler : HttpMessageHandler
    {
        public int Status = 200;
        public byte[] Body = Array.Empty<byte>();
        public string ContentType = "application/json";
        public string Failure;
        public int Requests;
        public string Method;
        public string Url;
        public string Version;
        public List<string> Headers = new List<string>();
        public List<string> ContentHeaders = new List<string>();
        public byte[] Content;

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            Requests++;
            Method = request.Method.Method;
            Url = request.RequestUri.AbsoluteUri;
            Version = request.Version.ToString();
            Headers.Clear();
            ContentHeaders.Clear();
            // The text form of the headers is what goes on the wire, one header per line.
            Headers.AddRange(request.Headers.ToString().Split("\r\n", StringSplitOptions.RemoveEmptyEntries));

            Content = null;
            if (request.Content != null)
            {
                Content = await request.Content.ReadAsByteArrayAsync();
                ContentHeaders.AddRange(request.Content.Headers.ToString().Split("\r\n", StringSplitOptions.RemoveEmptyEntries));
            }

            if (Failure == "request") throw new HttpRequestException("No such host is known.");
            if (Failure == "timeout") throw new TaskCanceledException("The request was canceled due to the configured HttpClient.Timeout of 10 seconds elapsing.");

            var response = new HttpResponseMessage((HttpStatusCode)Status) { RequestMessage = request };
            if (Body != null)
            {
                response.Content = new ByteArrayContent(Body);
                if (ContentType != null) response.Content.Headers.TryAddWithoutValidation("Content-Type", ContentType);
            }

            return response;
        }
    }
}
'@

$SharedType = 'WPinternals.Config.SharedFlashProfiles'
$client = (Get-ModelType $SharedType).GetField('Client', $script:UsbAll).GetValue($null)
$handlerField = [Net.Http.HttpMessageInvoker].GetField('_handler', [Reflection.BindingFlags]'Instance,NonPublic')
if (-not $handlerField) { throw 'This runtime keeps the handler of an HttpClient somewhere else; the shared profile client cannot be recorded without the network' }
$Canned = [WpiRepoOracle.CannedHandler]::new()
$handlerField.SetValue($client, $Canned)
if (-not [object]::ReferenceEquals($handlerField.GetValue($client), $Canned)) { throw 'The handler of the original HttpClient was not replaced' }

function Invoke-Find($Type, $Platform, $Phone, $Ffu) {
    $offset = Get-LogLength
    $before = $Canned.Requests
    $outcome = Invoke-Tried {
        $task = (Get-ModelType $SharedType).GetMethod('Find', $script:UsbAll).Invoke($null, @($Type, $Platform, $Phone, $Ffu))
        Describe-Profile $task.GetAwaiter().GetResult()
    }
    $sent = $Canned.Requests - $before
    [ordered]@{
        requests = $sent
        method = $(if ($sent) { $Canned.Method } else { $null })
        url = $(if ($sent) { $Canned.Url } else { $null })
        headers = $(if ($sent) { , @($Canned.Headers) } else { $null })
        has_content = ($sent -and $null -ne $Canned.Content)
        ok = $outcome.ok; value = $outcome.value; error = $outcome.error; log = (Get-LogSince $offset)
    }
}

$sharedBase = [ordered]@{
    kind = 'shared-client'
    service_url = (Get-ModelType $SharedType).GetField('ServiceUrl', $script:UsbAll).GetValue($null)
    base_address = $client.BaseAddress.AbsoluteUri
    timeout_seconds = $client.Timeout.TotalSeconds
    user_agent = (Get-ModelType 'WPinternals.Models.Lumia.LumiaDB.LumiaDbModel').GetField('UserAgent', $script:UsbAll).GetValue($null)
    app_version = $script:UsbAsm.GetName().Version.ToString()
    share_question = (Get-ModelType $SharedType).GetField('ShareQuestion', $script:UsbAll).GetValue($null)
}
Save-Record -Name 'shared-client' -Data $sharedBase

# What is asked for: the query for many values, with one good answer
$goodAnswer = '{"profiles":[{"profile":"AQAABgAAAAgAAw==","installs":3,"networks":2,"failures":0,"maxChunks":2048,"confirmed":true}]}'
$queries = [Collections.ArrayList]::new()
$Canned.Status = 200; $Canned.ContentType = 'application/json'; $Canned.Failure = $null
$Canned.Body = $Utf8.GetBytes($goodAnswer)
foreach ($query in @(
        @('RM-1045', 'Nokia.MSM8974.P6180.2.2', '02540.00019.14522.26000', '02540.00019.15236.45004'),
        @($null, 'Nokia.MSM8974.P6180.2.2', '1', '2'),
        @('', 'A.B-C_D~E', 'a b', 'c+d'),
        @('RM-1', 'P&Q=R?S#T', '1/2\3', '%41%zz'),
        @('RM-1', 'p!*''();:@$,[]', '<>"{}|^`', ' '),
        @('RM-1', ('Caf' + [char]0xE9), ([string][char]0x151 + [char]0x20AC), ([char]::ConvertFromUtf32(0x1F600))),
        @('RM-1', "tab`there", "line`r`nend", ([string][char]0x7F + [char]0xA0)),
        @('RM-1', $null, '1', '2'), @('RM-1', '', '1', '2'), @('RM-1', 'P', $null, '2'), @('RM-1', 'P', '', '2'), @('RM-1', 'P', '1', $null), @('RM-1', 'P', '1', ''),
        @('RM-1', ' ', '1', '2')
    )) {
    $entry = [ordered]@{ type = $query[0]; platform = $query[1]; phone = $query[2]; ffu = $query[3] }
    $entry.result = Invoke-Find $query[0] $query[1] $query[2] $query[3]
    [void]$queries.Add($entry)
}
Save-Record -Name 'shared-find-queries' -Data ([ordered]@{ kind = 'shared-find-queries'; answer = $goodAnswer; cases = $queries })

# What is made of the answer
function Get-SharedItem([string]$Profile, [string]$Rest = '"installs":1,"networks":1,"failures":0,"maxChunks":5,"confirmed":false') { '{"profile":"' + $Profile + '",' + $Rest + '}' }
$valid1 = 'AQAABgAAAAgAAw=='; $valid2 = 'AQAAAgAAAAQAAQ=='; $notValid = 'AQAABgAAAAQAAw=='
$answers = [ordered]@{
    'one' = $goodAnswer
    'empty-list' = '{"profiles":[]}'
    'two-first-wins' = '{"profiles":[' + (Get-SharedItem $valid2) + ',' + (Get-SharedItem $valid1) + ']}'
    'first-not-valid' = '{"profiles":[' + (Get-SharedItem $notValid) + ',' + (Get-SharedItem $valid1) + ']}'
    'first-bad-format' = '{"profiles":[' + (Get-SharedItem 'AQID') + ',' + (Get-SharedItem 'not base64!') + ',' + (Get-SharedItem '') + ',' + (Get-SharedItem $valid2) + ']}'
    'all-not-valid' = '{"profiles":[' + (Get-SharedItem $notValid) + ',' + (Get-SharedItem 'AQID') + ']}'
    'profile-null-first' = '{"profiles":[{"profile":null,"installs":1,"networks":1,"failures":0,"maxChunks":5,"confirmed":false},' + (Get-SharedItem $valid1) + ']}'
    'profile-missing-first' = '{"profiles":[{"installs":1},' + (Get-SharedItem $valid1) + ']}'
    'item-null-first' = '{"profiles":[null,' + (Get-SharedItem $valid1) + ']}'
    'only-profile' = '{"profiles":[{"profile":"' + $valid1 + '"}]}'
    'unknown-flag-bits' = '{"profiles":[' + (Get-SharedItem 'AQAABgAAAAgA/w==') + ']}'
    'profile-with-spaces' = '{"profiles":[' + (Get-SharedItem ' AQAABgAA AAgAAw== ') + ']}'
    'profile-with-escapes' = '{"profiles":[' + (Get-SharedItem '\u0041QAABgAAAAg\u0041Aw=\u003d') + ']}'
    'profile-as-number' = '{"profiles":[{"profile":5}]}'
    'unknown-members' = '{"extra":{"a":[1,2,{"b":null}]},"profiles":[{"other":"x","profile":"' + $valid1 + '","installs":7,"confirmed":true,"nested":{"profile":"bad"}}],"more":1}'
    'member-names-other-case' = '{"PROFILES":[{"Profile":"' + $valid1 + '","INSTALLS":4,"Confirmed":true,"MaxChunks":1}]}'
    'duplicate-members' = '{"profiles":[{"profile":"' + $valid2 + '","profile":"' + $valid1 + '","installs":1,"installs":9,"Installs":8}]}'
    'duplicate-list' = '{"profiles":[' + (Get-SharedItem $valid1) + '],"profiles":[' + (Get-SharedItem $valid2) + ']}'
    'duplicate-list-second-null' = '{"profiles":[' + (Get-SharedItem $valid1) + '],"profiles":null}'
    'numbers-as-strings' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"6","networks":"2","failures":"0","maxChunks":"99","confirmed":true}]}'
    'number-string-with-space' = '{"profiles":[{"profile":"' + $valid1 + '","installs":" 6"}]}'
    'number-string-empty' = '{"profiles":[{"profile":"' + $valid1 + '","installs":""}]}'
    'number-string-not-a-number' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"many"}]}'
    'number-string-nan' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"NaN"}]}'
    'number-string-plus' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"+6"}]}'
    'number-string-leading-zeros' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"006","maxChunks":"-007"}]}'
    'number-string-negative-zero' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"-0"}]}'
    'number-string-fraction' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"6.0"}]}'
    'number-string-exponent' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"1e1"}]}'
    'number-string-hex' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"0x10"}]}'
    'number-string-escaped' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"\u0036"}]}'
    'number-string-other-digits' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"\u0666"}]}'
    'number-string-trailing-space' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"6 "}]}'
    'number-string-only-sign' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"-"}]}'
    'number-string-too-big' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"2147483648"}]}'
    'number-string-smallest' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"-2147483648","maxChunks":"-9223372036854775808"}]}'
    'number-string-below-smallest' = '{"profiles":[{"profile":"' + $valid1 + '","installs":"-2147483649"}]}'
    'number-minus-only' = '{"profiles":[{"profile":"' + $valid1 + '","installs":-}]}'
    'number-ends-with-dot' = '{"profiles":[{"profile":"' + $valid1 + '","other":1.}]}'
    'number-ends-with-exponent' = '{"profiles":[{"profile":"' + $valid1 + '","other":1e}]}'
    'number-skipped-with-fraction' = '{"profiles":[{"profile":"' + $valid1 + '","other":-0.5E+3}]}'
    'valid-then-null-item' = '{"profiles":[' + (Get-SharedItem $valid1) + ',null]}'
    'valid-then-null-profile' = '{"profiles":[' + (Get-SharedItem $valid1) + ',{"profile":null}]}'
    'not-valid-then-null-profile' = '{"profiles":[' + (Get-SharedItem $notValid) + ',{"profile":null}]}'
    'bad-format-then-null-item' = '{"profiles":[' + (Get-SharedItem 'AQID') + ',null]}'
    'literal-in-other-case' = '{"profiles":[{"profile":"' + $valid1 + '","confirmed":True}]}'
    'literal-cut-short' = '{"profiles":[{"profile":"' + $valid1 + '","other":nul}]}'
    'member-without-value' = '{"profiles":[{"profile":"' + $valid1 + '","other":}]}'
    'member-without-colon' = '{"profiles":[{"profile":"' + $valid1 + '","other"}]}'
    'member-name-not-string' = '{"profiles":[{"profile":"' + $valid1 + '",5:1}]}'
    'missing-comma' = '{"profiles":[{"profile":"' + $valid1 + '" "installs":1}]}'
    'unterminated-string' = '{"profiles":[{"profile":"' + $valid1 + '}]}'
    'surrogate-pair-in-skipped-string' = '{"profiles":[{"profile":"' + $valid1 + '","note":"\ud83d\ude00 \/ \b\f\n\r\t \u00e9"}]}'
    'lone-surrogate-in-profile' = '{"profiles":[{"profile":"\ud800"}]}'
    'lone-low-surrogate-in-profile' = '{"profiles":[{"profile":"\udc00"}]}'
    'short-unicode-escape' = '{"profiles":[{"profile":"' + $valid1 + '","note":"\u12"}]}'
    'depth-64' = '{"profiles":[{"profile":"' + $valid1 + '","other":' + ('[' * 61) + (']' * 61) + '}]}'
    'depth-65' = '{"profiles":[{"profile":"' + $valid1 + '","other":' + ('[' * 62) + (']' * 62) + '}]}'
    'depth-65-objects' = '{"profiles":[{"profile":"' + $valid1 + '","other":' + ('{"a":' * 62) + '1' + ('}' * 62) + '}]}'
    'vertical-tab-as-whitespace' = '{"profiles":' + [char]11 + '[]}'
    'form-feed-as-whitespace' = '{"profiles":' + [char]12 + '[]}'
    'no-break-space-as-whitespace' = '{"profiles":' + [char]0xA0 + '[]}'
    'nul-after-root' = '{"profiles":[]}' + [char]0
    'del-in-string' = '{"profiles":[{"profile":"' + $valid1 + '","note":"' + [char]0x7F + '"}]}'
    'number-with-fraction' = '{"profiles":[{"profile":"' + $valid1 + '","installs":2.0}]}'
    'number-with-exponent' = '{"profiles":[{"profile":"' + $valid1 + '","installs":2e0}]}'
    'number-negative' = '{"profiles":[{"profile":"' + $valid1 + '","installs":-3,"maxChunks":-1}]}'
    'number-negative-zero' = '{"profiles":[{"profile":"' + $valid1 + '","installs":-0}]}'
    'number-too-big-for-int' = '{"profiles":[{"profile":"' + $valid1 + '","installs":2147483648}]}'
    'number-biggest-int' = '{"profiles":[{"profile":"' + $valid1 + '","installs":2147483647,"networks":-2147483648,"maxChunks":9223372036854775807}]}'
    'number-too-big-for-long' = '{"profiles":[{"profile":"' + $valid1 + '","maxChunks":9223372036854775808}]}'
    'number-null' = '{"profiles":[{"profile":"' + $valid1 + '","installs":null}]}'
    'number-as-bool' = '{"profiles":[{"profile":"' + $valid1 + '","installs":true}]}'
    'confirmed-as-string' = '{"profiles":[{"profile":"' + $valid1 + '","confirmed":"true"}]}'
    'confirmed-as-number' = '{"profiles":[{"profile":"' + $valid1 + '","confirmed":1}]}'
    'confirmed-null' = '{"profiles":[{"profile":"' + $valid1 + '","confirmed":null}]}'
    'list-null' = '{"profiles":null}'
    'list-missing' = '{}'
    'list-is-object' = '{"profiles":{}}'
    'list-is-string' = '{"profiles":"none"}'
    'item-is-string' = '{"profiles":["' + $valid1 + '"]}'
    'item-is-list' = '{"profiles":[[]]}'
    'root-null' = 'null'
    'root-list' = '[]'
    'root-string' = '"profiles"'
    'root-number' = '5'
    'empty-body' = ''
    'spaces-only' = '   '
    'not-json' = 'Service unavailable'
    'html' = '<html><body>blocked</body></html>'
    'truncated' = '{"profiles":[{"profile":"AQAABgAAAAgAAw=="'
    'trailing-comma' = '{"profiles":[' + (Get-SharedItem $valid1) + ',]}'
    'trailing-comma-in-object' = '{"profiles":[{"profile":"' + $valid1 + '",}]}'
    'comment' = '{"profiles":[/* c */' + (Get-SharedItem $valid1) + ']}'
    'single-quotes' = "{'profiles':[]}"
    'text-after-root' = '{"profiles":[' + (Get-SharedItem $valid1) + ']} extra'
    'second-root' = '{"profiles":[' + (Get-SharedItem $valid1) + ']}{"profiles":[]}'
    'whitespace-around' = " `r`n`t" + '{ "profiles" : [ ' + (Get-SharedItem $valid1) + ' ] }' + " `n"
    'error-shape-with-200' = '{"error":"platform, phoneFirmware and ffuFirmware are required"}'
    'escaped-member-name' = '{"profiles":[{"\u0070rofile":"' + $valid1 + '","\u0069nstalls":2,"confirme\u0064":true}]}'
    'lone-surrogate-in-skipped-name' = '{"profiles":[{"profile":"' + $valid1 + '","\ud800":1}]}'
    'long-s-in-member-name' = '{"profiles":[{"profile":"' + $valid1 + '","in\u017ftalls":5}]}'
    'dotless-i-in-member-name' = '{"profiles":[{"profile":"' + $valid1 + '","\u0131nstalls":5}]}'
    'control-character-in-string' = '{"profiles":[{"profile":"' + $valid1 + '","note":"a' + [char]9 + 'b"}]}'
    'bad-escape-in-skipped-string' = '{"profiles":[{"profile":"' + $valid1 + '","note":"\x"}]}'
    'lone-surrogate-in-skipped-string' = '{"profiles":[{"profile":"' + $valid1 + '","note":"\ud800"}]}'
    'leading-zero-number' = '{"profiles":[{"profile":"' + $valid1 + '","installs":01}]}'
    'plus-number' = '{"profiles":[{"profile":"' + $valid1 + '","installs":+1}]}'
    'big-skipped-number' = '{"profiles":[{"profile":"' + $valid1 + '","other":1e999,"more":123456789012345678901234567890}]}'
    'deep-skipped-value' = '{"profiles":[{"profile":"' + $valid1 + '","other":' + ('[' * 60) + (']' * 60) + '}]}'
    'too-deep-skipped-value' = '{"profiles":[{"profile":"' + $valid1 + '","other":' + ('[' * 70) + (']' * 70) + '}]}'
}
$answerCases = [Collections.ArrayList]::new()
$Canned.Status = 200; $Canned.ContentType = 'application/json'; $Canned.Failure = $null
foreach ($name in $answers.Keys) {
    $bytes = $Utf8.GetBytes([string]$answers[$name])
    $Canned.Body = $bytes
    [void]$answerCases.Add([ordered]@{ name = $name; status = 200; content_type = 'application/json'; body = (ConvertTo-Hex $bytes); result = (Invoke-Find 'RM-1' 'P.1.0' '1.0' '2.0') })
}
# Bodies that are not plain UTF-8 text, other content types, other statuses, no answer
$goodBytes = $Utf8.GetBytes($goodAnswer)
$binaryCases = @(
    @('utf8-bom', 200, 'application/json', [byte[]](@(0xEF, 0xBB, 0xBF) + $goodBytes), $null),
    @('invalid-utf8-in-profile', 200, 'application/json', [byte[]]($Utf8.GetBytes('{"profiles":[{"profile":"') + @(0xFF) + $Utf8.GetBytes('"}]}')), $null),
    @('invalid-utf8-in-skipped-string', 200, 'application/json', [byte[]]($Utf8.GetBytes('{"profiles":[{"profile":"' + $valid1 + '","note":"') + @(0xC3, 0x28) + $Utf8.GetBytes('"}]}')), $null),
    @('invalid-utf8-in-skipped-name', 200, 'application/json', [byte[]]($Utf8.GetBytes('{"profiles":[{"profile":"' + $valid1 + '","') + @(0xC3, 0x28) + $Utf8.GetBytes('":1}]}')), $null),
    @('utf16-body-declared-utf8', 200, 'application/json; charset=utf-8', [Text.Encoding]::Unicode.GetBytes($goodAnswer), $null),
    @('utf16-body-declared-utf16', 200, 'application/json; charset=utf-16', [Text.Encoding]::Unicode.GetBytes($goodAnswer), $null),
    @('latin1-declared', 200, 'application/json; charset=iso-8859-1', $goodBytes, $null),
    @('content-type-text', 200, 'text/plain', $goodBytes, $null),
    @('content-type-html', 200, 'text/html; charset=utf-8', $goodBytes, $null),
    @('content-type-none', 200, $null, $goodBytes, $null),
    @('no-content', 200, 'application/json', $null, $null),
    @('status-201', 201, 'application/json', $goodBytes, $null),
    @('status-204', 204, 'application/json', [byte[]]@(), $null),
    @('status-299', 299, 'application/json', $goodBytes, $null),
    @('status-304', 304, 'application/json', $goodBytes, $null),
    @('status-400', 400, 'application/json', $Utf8.GetBytes('{"error":"platform, phoneFirmware and ffuFirmware are required"}'), $null),
    @('status-404', 404, 'application/json', $Utf8.GetBytes('{"error":"Not found"}'), $null),
    @('status-404-with-profiles', 404, 'application/json', $goodBytes, $null),
    @('status-405', 405, 'application/json', $Utf8.GetBytes('{"error":"Use GET"}'), $null),
    @('status-429', 429, 'application/json', $Utf8.GetBytes('{"error":"Too many requests"}'), $null),
    @('status-500', 500, 'text/plain', $Utf8.GetBytes('Internal error'), $null),
    @('status-503-with-profiles', 503, 'application/json', $goodBytes, $null),
    @('status-199', 199, 'application/json', $goodBytes, $null),
    @('status-300', 300, 'application/json', $goodBytes, $null),
    @('request-fails', 200, 'application/json', $goodBytes, 'request'),
    @('timeout', 200, 'application/json', $goodBytes, 'timeout')
)
foreach ($case in $binaryCases) {
    $Canned.Status = [int]$case[1]; $Canned.ContentType = $case[2]; $Canned.Body = $case[3]; $Canned.Failure = $case[4]
    [void]$answerCases.Add([ordered]@{
            name = $case[0]; status = $case[1]; content_type = $case[2]; body = $(if ($null -eq $case[3]) { $null } else { ConvertTo-Hex ([byte[]]$case[3]) }); failure = $case[4]
            result = (Invoke-Find 'RM-1' 'P.1.0' '1.0' '2.0')
        })
}
$Canned.Failure = $null
Save-Record -Name 'shared-find-answers' -Data ([ordered]@{ kind = 'shared-find-answers'; type = 'RM-1'; platform = 'P.1.0'; phone = '1.0'; ffu = '2.0'; cases = $answerCases })

# What Report sends. The values are put together as Report does it (see the source):
#   appVersion = version of the assembly, type = Type ?? "", profile = the settings as text,
#   outcome = Succeeded ? "success" : "failed", chunksTotal = Math.Max(ChunksTotal, ChunksDone)
$bodyType = $null
foreach ($candidate in $script:UsbAsm.GetTypes()) {
    if (-not $candidate.Name.StartsWith('<>f__AnonymousType')) { continue }
    $names = @($candidate.GetProperties() | ForEach-Object Name)
    if (($names -join ',') -eq 'installId,appVersion,type,platformId,phoneFirmware,ffuFirmware,profile,origin,outcome,chunksDone,chunksTotal') { $bodyType = $candidate }
}
if (-not $bodyType) { throw 'The type of the report body was not found in the original' }
$bodyType = $bodyType.MakeGenericType(@([string], [string], [string], [string], [string], [string], [string], [string], [string], [long], [long]))
$postMethod = $null
foreach ($candidate in [Net.Http.Json.HttpClientJsonExtensions].GetMethods()) {
    if ($candidate.Name -ne 'PostAsJsonAsync') { continue }
    $parameters = $candidate.GetParameters()
    if ($parameters.Count -eq 3 -and $parameters[1].ParameterType -eq [string] -and $parameters[2].ParameterType -eq [Threading.CancellationToken]) { continue }
    if ($parameters.Count -eq 4 -and $parameters[1].ParameterType -eq [string] -and $parameters[3].ParameterType -eq [Threading.CancellationToken] -and $parameters[2].ParameterType.IsGenericParameter) { $postMethod = $candidate }
}
if (-not $postMethod) {
    foreach ($candidate in [Net.Http.Json.HttpClientJsonExtensions].GetMethods()) {
        $parameters = $candidate.GetParameters()
        if ($candidate.Name -eq 'PostAsJsonAsync' -and $parameters.Count -eq 5 -and $parameters[1].ParameterType -eq [string]) { $postMethod = $candidate }
    }
}
if (-not $postMethod) { throw 'PostAsJsonAsync(HttpClient, string, TValue, ...) was not found' }
$postMethod = $postMethod.MakeGenericMethod($bodyType)

function Send-Report($Report) {
    $settings = New-Profile @{ FillSize = $Report.fill; HeaderSize = $Report.header; Gap = $Report.gap; Async = $Report.async }
    $chunksTotal = [Math]::Max([long]$Report.chunks_total, [long]$Report.chunks_done)
    $type = if ($null -eq $Report.type) { '' } else { [string]$Report.type }
    $body = $bodyType.GetConstructors()[0].Invoke(@(
            [string]$Report.install_id, $script:UsbAsm.GetName().Version.ToString(), $type, $Report.platform, $Report.phone, $Report.ffu,
            $settings.ProfileAsString, $Report.origin, $(if ($Report.succeeded) { 'success' } else { 'failed' }), [long]$Report.chunks_done, $chunksTotal))
    $offset = Get-LogLength
    $before = $Canned.Requests
    $arguments = [object[]]::new($postMethod.GetParameters().Count)
    $arguments[0] = $client; $arguments[1] = '/v1/reports'; $arguments[2] = $body
    for ($i = 3; $i -lt $arguments.Count; $i++) { $arguments[$i] = if ($postMethod.GetParameters()[$i].ParameterType -eq [Threading.CancellationToken]) { [Threading.CancellationToken]::None } else { $null } }
    $outcome = Invoke-Tried {
        $response = $postMethod.Invoke($null, $arguments).GetAwaiter().GetResult()
        $text = $response.Content.ReadAsStringAsync().GetAwaiter().GetResult()
        # What Report logs when the service refuses
        $line = if ($response.IsSuccessStatusCode) { $null } else { 'Flashing result was not shared: ' + [int]$response.StatusCode + ' ' + $text }
        [ordered]@{ status = [int]$response.StatusCode; success = $response.IsSuccessStatusCode; log_line = $line }
    }
    $sent = $Canned.Requests - $before
    [ordered]@{
        requests = $sent; method = $Canned.Method; url = $Canned.Url; headers = @($Canned.Headers); content_headers = @($Canned.ContentHeaders)
        content = (ConvertTo-Hex $Canned.Content); content_text = $Utf8.GetString($Canned.Content)
        ok = $outcome.ok; value = $outcome.value; error = $outcome.error
    }
}

$reportCases = [Collections.ArrayList]::new()
$Canned.Status = 204; $Canned.ContentType = $null; $Canned.Body = $null; $Canned.Failure = $null
$installId = '0f8fad5b-d9cb-469f-a165-70867728950e'
$reports = @(
    [ordered]@{ install_id = $installId; type = 'RM-1045'; platform = 'Nokia.MSM8974.P6180.2.2'; phone = '02540.00019.14522.26000'; ffu = '02540.00019.15236.45004'; fill = 0x60000; header = 0x80000; gap = $true; async = $true; origin = 'scan'; succeeded = $true; chunks_done = 2048; chunks_total = 2048 },
    [ordered]@{ install_id = $installId; type = $null; platform = 'P.1.0'; phone = '1.0'; ffu = '2.0'; fill = 0; header = 1; gap = $false; async = $false; origin = 'saved'; succeeded = $false; chunks_done = 0; chunks_total = 0 },
    [ordered]@{ install_id = $installId; type = ''; platform = 'P.1.0'; phone = '1.0'; ffu = '2.0'; fill = 0x4000000; header = 0x4100000; gap = $true; async = $false; origin = 'builtin'; succeeded = $false; chunks_done = 17; chunks_total = 5 },
    [ordered]@{ install_id = $installId.ToUpperInvariant(); type = 'RM-1104'; platform = 'P.1.0'; phone = '1.0'; ffu = '2.0'; fill = 0x20000; header = 0x40000; gap = $false; async = $true; origin = 'shared'; succeeded = $true; chunks_done = 3; chunks_total = 9000000000 },
    [ordered]@{ install_id = $installId; type = 'RM-1'; platform = 'P.1.0'; phone = '1.0'; ffu = '2.0'; fill = 1; header = 2; gap = $true; async = $true; origin = 'scan'; succeeded = $true; chunks_done = -5; chunks_total = -9 },
    [ordered]@{ install_id = $installId; type = ('T"<>&''+\/' + [char]0xE9); platform = ("P`t`r`n" + [char]0x7F + [char]0x1F + [char]8 + [char]12); phone = ([string][char]0x151 + [char]0x2028 + [char]::ConvertFromUtf32(0x1F600)); ffu = '`~!@#$%^*()-_=[]{}|;:,.?'; fill = 0xFFFFFFFFu; header = 0; gap = $false; async = $true; origin = 'other'; succeeded = $true; chunks_done = 9223372036854775807; chunks_total = 1 },
    [ordered]@{ install_id = $installId; type = 'RM-1'; platform = $null; phone = $null; ffu = $null; fill = 1; header = 2; gap = $true; async = $true; origin = $null; succeeded = $true; chunks_done = 1; chunks_total = 2 }
)
foreach ($report in $reports) {
    [void]$reportCases.Add([ordered]@{ report = $report; status = 204; body = $null; sent = (Send-Report $report) })
}
foreach ($case in @(
        @(400, '{"error":"profile is not a valid flashing profile"}'), @(413, '{"error":"Report is too large"}'), @(429, '{"error":"Too many reports from this network today"}'),
        @(405, '{"error":"Use POST"}'), @(500, 'Internal error'), @(200, ''), @(201, '{"ok":true}'), @(302, '')
    )) {
    $Canned.Status = [int]$case[0]; $Canned.ContentType = 'application/json'; $Canned.Body = $Utf8.GetBytes([string]$case[1])
    [void]$reportCases.Add([ordered]@{ report = $reports[0]; status = $case[0]; body = (ConvertTo-Hex $Canned.Body); sent = (Send-Report $reports[0]) })
}
$Canned.Failure = 'request'
[void]$reportCases.Add([ordered]@{ report = $reports[0]; status = $null; body = $null; failure = 'request'; sent = (Send-Report $reports[0]) })
$Canned.Failure = $null
Save-Record -Name 'shared-report' -Data ([ordered]@{ kind = 'shared-report'; cases = $reportCases })

$origins = [Collections.ArrayList]::new()
foreach ($case in @($null, @{}, @{ IsShared = $true }, @{ IsBuiltIn = $true }, @{ IsShared = $true; IsBuiltIn = $true }, @{ IsConfirmed = $true })) {
    $profile = $null
    if ($null -ne $case) {
        $profile = New-Profile @{}
        foreach ($name in $case.Keys) { Set-Member2 $profile $name $case[$name] }
    }
    $origin = (Get-ModelType $SharedType).GetMethod('OriginOf', $script:UsbAll).Invoke($null, @($profile))
    [void]$origins.Add([ordered]@{
            profile = $(if ($null -eq $case) { $null } else { [ordered]@{ is_shared = [bool]$case['IsShared']; is_built_in = [bool]$case['IsBuiltIn']; is_confirmed = [bool]$case['IsConfirmed'] } })
            origin = $origin
        })
}
Save-Record -Name 'shared-origin' -Data ([ordered]@{ kind = 'shared-origin'; cases = $origins })

if ($Canned.Requests -eq 0) { throw 'The prepared handler was never called' }
}

if ((Get-RealConfigStamp) -ne $RealConfigStamp) {
    Write-Warning "The real settings file $RealConfigPath changed during this run. This suite writes only below $Sandbox; check what else is running."
}
