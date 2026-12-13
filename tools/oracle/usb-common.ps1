<#
.SYNOPSIS
    Shared part of the scripts in usb\: runs the original protocol code of
    WPinternals against a scripted phone and records every transfer.

.DESCRIPTION
    Dot-source this file from a suite script, then call Initialize-UsbOracle.

    The original classes reach the phone through WinUSBNet.dll. This script
    compiles fake-winusbnet\FakeWinUsbNet.cs into an assembly of that name and
    loads it before WPinternals.dll, so the original code runs unchanged
    against a phone that exists only in memory. No real device is opened.

    A scenario is one call into the original code. Save-UsbScenario writes it as
    <Out>\usb\<suite>\<name>.json:

        { "kind": "usb", "suite": ..., "name": ..., "call": ..., "args": {...},
          "transcript": [ { "op": "write", "pipe": 1, "hex": "4E4F4B56" },
                          { "op": "read", "pipe": 129, "max": 32768, "hex": "..." }, ... ],
          "result": ..., "error": null | { "type": ..., "message": ... } }

    Data of more than 4096 bytes is stored once in <Out>\blobs\<sha256>.bin and
    the event carries "len", "sha256" and "blob" in place of "hex".

    The Rust tests replay the transcript: they make the same call on a transport
    that expects exactly these writes and hands out exactly these reads.
#>

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3

$script:UsbAll = [Reflection.BindingFlags]'Instance,Static,Public,NonPublic'

# Compiles the stand-in with the compiler that comes with PowerShell. Add-Type
# cannot be used: it gives the assembly a random name, and the original binds to
# the name WinUSBNet.
function Build-FakeWinUsbNet([string]$Source, [string]$Target) {
    Add-Type -AssemblyName Microsoft.CodeAnalysis, Microsoft.CodeAnalysis.CSharp
    $tree = [Microsoft.CodeAnalysis.CSharp.CSharpSyntaxTree]::ParseText(
        [IO.File]::ReadAllText($Source), $null, $Source, [Text.Encoding]::UTF8)
    $references = [Collections.Generic.List[Microsoft.CodeAnalysis.MetadataReference]]::new()
    $referenceDir = Join-Path $PSHOME 'ref'
    if (-not (Test-Path -LiteralPath $referenceDir)) { $referenceDir = [Runtime.InteropServices.RuntimeEnvironment]::GetRuntimeDirectory() }
    foreach ($file in Get-ChildItem -LiteralPath $referenceDir -Filter '*.dll') {
        try {
            [void][Reflection.AssemblyName]::GetAssemblyName($file.FullName)
            $references.Add([Microsoft.CodeAnalysis.MetadataReference]::CreateFromFile($file.FullName))
        } catch {
            # Not a managed assembly.
        }
    }
    $options = [Microsoft.CodeAnalysis.CSharp.CSharpCompilationOptions]::new(
        [Microsoft.CodeAnalysis.OutputKind]::DynamicallyLinkedLibrary)
    $trees = [Microsoft.CodeAnalysis.SyntaxTree[]]@($tree)
    $compilation = [Microsoft.CodeAnalysis.CSharp.CSharpCompilation]::Create('WinUSBNet', $trees, $references, $options)
    $stream = [IO.File]::Create($Target)
    try {
        $result = $compilation.Emit($stream)
    } finally {
        $stream.Dispose()
    }
    if (-not $result.Success) {
        Remove-Item -LiteralPath $Target -Force -ErrorAction Ignore
        $errors = $result.Diagnostics | Where-Object Severity -EQ 'Error' | ForEach-Object ToString
        throw "The stand-in for WinUSBNet.dll does not compile:`n$($errors -join "`n")"
    }
}

function Initialize-UsbOracle {
    param(
        [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
        [string]$Out = (Join-Path $PSScriptRoot '..\..\target\oracle'),
        [Parameter(Mandatory)][string]$Suite
    )

    $script:UsbOut = [IO.Path]::GetFullPath($Out)
    $script:UsbSuite = $Suite
    $script:UsbSuiteDir = Join-Path $script:UsbOut "usb\$Suite"
    $script:UsbBlobDir = Join-Path $script:UsbOut 'blobs'
    [void](New-Item -ItemType Directory -Force -Path $script:UsbSuiteDir, $script:UsbBlobDir)
    Get-ChildItem -LiteralPath $script:UsbSuiteDir -Filter '*.json' | Remove-Item -Force

    # Keep the log file of the original code out of the real application folder.
    $sandbox = Join-Path $script:UsbOut 'sandbox'
    [void](New-Item -ItemType Directory -Force -Path $sandbox)
    $env:ALLUSERSPROFILE = $sandbox

    # Build the stand-in for WinUSBNet.dll when its source is newer than the last build.
    $source = Join-Path $PSScriptRoot 'fake-winusbnet\FakeWinUsbNet.cs'
    $binDir = Join-Path $script:UsbOut 'usb\bin'
    [void](New-Item -ItemType Directory -Force -Path $binDir)
    $fake = Join-Path $binDir 'WinUSBNet.dll'
    $stale = -not (Test-Path -LiteralPath $fake) -or
        ((Get-Item -LiteralPath $fake).LastWriteTimeUtc -lt (Get-Item -LiteralPath $source).LastWriteTimeUtc)
    if ($stale) {
        $buildDir = Join-Path $binDir ("build-{0}" -f [Guid]::NewGuid().ToString('N'))
        [void](New-Item -ItemType Directory -Force -Path $buildDir)
        $built = Join-Path $buildDir 'WinUSBNet.dll'
        Build-FakeWinUsbNet $source $built
        try {
            Move-Item -LiteralPath $built -Destination $fake -Force
        } catch {
            # Another suite has it loaded. Use the fresh build from where it is.
            $fake = $built
        }
        if ($fake -ne $built) { Remove-Item -LiteralPath $buildDir -Recurse -Force -ErrorAction Ignore }
    }

    $script:UsbFake = [Reflection.Assembly]::LoadFrom($fake)
    $script:UsbAsm = [Reflection.Assembly]::LoadFrom([IO.Path]::GetFullPath($Assembly))

    $bound = $script:UsbAsm.GetReferencedAssemblies() | Where-Object Name -EQ 'WinUSBNet'
    $loaded = [AppDomain]::CurrentDomain.GetAssemblies() | Where-Object { $_.GetName().Name -eq 'WinUSBNet' }
    if (-not $bound -or @($loaded).Count -ne 1 -or $loaded.Location -ne $fake) {
        throw "The stand-in for WinUSBNet.dll is not the only one loaded: $(@($loaded).Location -join ', ')"
    }
}

function Get-ModelType([string]$Name) {
    $type = $script:UsbAsm.GetType($Name)
    if (-not $type) { throw "Type $Name is not in the original assembly" }
    $type
}

function Find-ModelType([string]$Pattern) {
    $script:UsbAsm.GetTypes() | Where-Object FullName -Match $Pattern | ForEach-Object FullName | Sort-Object
}

function New-Model([string]$TypeName, [object[]]$Arguments = @(), [type[]]$Signature) {
    $type = Get-ModelType $TypeName
    if ($Signature) {
        $constructor = $type.GetConstructor($script:UsbAll, $null, $Signature, $null)
        if (-not $constructor) { throw "No such constructor on $TypeName" }
        return $constructor.Invoke($Arguments)
    }
    [Activator]::CreateInstance($type, $script:UsbAll, $null, $Arguments, $null)
}

function Find-Method([type]$Type, [string]$Name, [type[]]$Signature, [int]$Count) {
    for ($current = $Type; $current; $current = $current.BaseType) {
        $flags = $script:UsbAll -bor [Reflection.BindingFlags]::DeclaredOnly
        if ($Signature) {
            $method = $current.GetMethod($Name, $flags, $null, $Signature, $null)
            if ($method) { return $method }
        } else {
            $found = @($current.GetMethods($flags) | Where-Object { $_.Name -eq $Name -and $_.GetParameters().Count -eq $Count })
            if ($found.Count -eq 1) { return $found[0] }
            if ($found.Count -gt 1) { throw "$Name with $Count arguments is ambiguous on $($current.FullName); pass -Signature" }
        }
    }
    throw "No method $Name on $($Type.FullName)"
}

# Calls a method of any visibility. Exceptions of the original code come out unwrapped.
function Invoke-Model($Object, [string]$Name, [object[]]$Arguments = @(), [type[]]$Signature) {
    $method = Find-Method $Object.GetType() $Name $Signature $Arguments.Count
    try {
        , $method.Invoke($Object, $Arguments)
    } catch [Reflection.TargetInvocationException] {
        throw $_.Exception.InnerException
    }
}

function Invoke-Static([string]$TypeName, [string]$Name, [object[]]$Arguments = @(), [type[]]$Signature) {
    $method = Find-Method (Get-ModelType $TypeName) $Name $Signature $Arguments.Count
    try {
        , $method.Invoke($null, $Arguments)
    } catch [Reflection.TargetInvocationException] {
        throw $_.Exception.InnerException
    }
}

# Reads a field or property of any visibility.
function Get-Member2($Object, [string]$Name) {
    for ($type = $Object.GetType(); $type; $type = $type.BaseType) {
        $flags = $script:UsbAll -bor [Reflection.BindingFlags]::DeclaredOnly
        $field = $type.GetField($Name, $flags)
        if ($field) { return , $field.GetValue($Object) }
        $property = $type.GetProperty($Name, $flags)
        if ($property) { return , $property.GetValue($Object) }
    }
    throw "No member $Name on $($Object.GetType().FullName)"
}

function Set-Member2($Object, [string]$Name, $Value) {
    for ($type = $Object.GetType(); $type; $type = $type.BaseType) {
        $flags = $script:UsbAll -bor [Reflection.BindingFlags]::DeclaredOnly
        $field = $type.GetField($Name, $flags)
        if ($field) { $field.SetValue($Object, $Value); return }
        $property = $type.GetProperty($Name, $flags)
        if ($property) { $property.SetValue($Object, $Value); return }
    }
    throw "No member $Name on $($Object.GetType().FullName)"
}

function ConvertTo-Hex([byte[]]$Bytes) {
    if ($null -eq $Bytes) { return $null }
    [Convert]::ToHexString($Bytes)
}

function ConvertFrom-Hex([string]$Hex) {
    , [Convert]::FromHexString(($Hex -replace '[\s-]', ''))
}

function Get-Sha256([byte[]]$Bytes) {
    [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Bytes)).ToLowerInvariant()
}

function Save-Blob([byte[]]$Bytes) {
    $hash = Get-Sha256 $Bytes
    $path = Join-Path $script:UsbBlobDir "$hash.bin"
    if (-not (Test-Path -LiteralPath $path)) { [IO.File]::WriteAllBytes($path, $Bytes) }
    "blobs/$hash.bin"
}

# Bytes as they are stored in a record: inline, or as a blob when they are long.
function ConvertTo-Payload([byte[]]$Bytes) {
    if ($Bytes.Length -le 4096) { return [ordered]@{ hex = ConvertTo-Hex $Bytes } }
    [ordered]@{ len = $Bytes.Length; sha256 = Get-Sha256 $Bytes; blob = Save-Blob $Bytes }
}

$script:UsbPhoneCounter = 0

# Makes a fake phone appear and returns its device path.
#   -Reads     the answers of a scripted phone, in order: hex strings or byte arrays;
#              $null is a read that times out. Prefer hex strings: PowerShell unrolls
#              a byte array that passes through an expression into single bytes.
#   -Phone     any object that implements MadWizard.WinUSBNet.IFakePhone, in place of -Reads
#   -Pipes     endpoint addresses; by default one IN (0x81) and one OUT (0x01)
function Register-FakePhone {
    param(
        [object[]]$Reads = @(),
        $Phone,
        [string]$Path,
        [Guid]$InterfaceGuid = [Guid]::Empty,
        [string]$BusName = '',
        [byte[]]$Pipes
    )
    if (-not $Phone) {
        $Phone = [MadWizard.WinUSBNet.ScriptedPhone]::new()
        foreach ($read in $Reads) {
            if ($null -eq $read) { $Phone.Enqueue($null) }
            elseif ($read -is [string]) { $Phone.Enqueue((ConvertFrom-Hex $read)) }
            elseif ($read -is [byte[]]) { $Phone.Enqueue($read) }
            else { throw "An answer of a scripted phone is a $($read.GetType().Name), not a hex string or a byte array" }
        }
    }
    if (-not $Path) {
        $script:UsbPhoneCounter++
        $guid = if ($InterfaceGuid -eq [Guid]::Empty) { '{9e3bd5f7-9690-4fcc-8810-3e2650cd6ecc}' } else { $InterfaceGuid.ToString('B') }
        $Path = "\\?\usb#vid_0421&pid_066e#fake$($script:UsbPhoneCounter)#$guid"
    }
    [void][MadWizard.WinUSBNet.FakeUsb]::Register($Path, $Phone, $InterfaceGuid, $BusName, $Pipes)
    $Path
}

function Get-UsbTranscript([string]$Path) {
    foreach ($event in [MadWizard.WinUSBNet.FakeUsb]::Transcript($Path)) {
        $entry = [ordered]@{ op = $event.Op }
        switch ($event.Op) {
            'write' { $entry.pipe = [int]$event.Pipe; foreach ($p in (ConvertTo-Payload $event.Data).GetEnumerator()) { $entry[$p.Key] = $p.Value } }
            'read' { $entry.pipe = [int]$event.Pipe; $entry.max = $event.Max; foreach ($p in (ConvertTo-Payload $event.Data).GetEnumerator()) { $entry[$p.Key] = $p.Value } }
            'timeout' { $entry.pipe = [int]$event.Pipe; $entry.max = $event.Max }
            'control' {
                $entry.request_type = $event.A; $entry.request = $event.B; $entry.value = $event.C; $entry.index = $event.D
                $entry.hex = ConvertTo-Hex $event.Data
            }
            'set_timeout' { $entry.pipe = [int]$event.Pipe; $entry.ms = $event.A }
            'control_timeout' { $entry.ms = $event.A }
            { $_ -in 'flush', 'abort', 'reset' } { $entry.pipe = [int]$event.Pipe }
        }
        $entry
    }
}

function Get-RootException($ErrorRecord) {
    $exception = $ErrorRecord.Exception
    while ($exception.InnerException -and
        ($exception -is [Reflection.TargetInvocationException] -or
        $exception -is [Management.Automation.MethodInvocationException] -or
        $exception -is [AggregateException])) {
        $exception = $exception.InnerException
    }
    $exception
}

# Runs one call of the original code and writes the scenario.
#   -Name   file name of the scenario, unique in the suite
#   -Call   what the Rust test has to call; the tests dispatch on this string
#   -Args   the arguments of that call, as JSON data
#   -Path   device path of the fake phone, from Register-FakePhone
#   -Body   script block that makes the call and returns the result as JSON data
# An exception of the original code is recorded, not rethrown.
function Save-UsbScenario {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][string]$Call,
        $Arguments = @{},
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][scriptblock]$Body
    )
    $record = [ordered]@{ kind = 'usb'; suite = $script:UsbSuite; name = $Name; call = $Call; args = $Arguments }
    $result = $null
    $failure = $null
    try {
        $result = & $Body
    } catch {
        $exception = Get-RootException $_
        $failure = [ordered]@{ type = $exception.GetType().FullName; message = $exception.Message }
    }
    $record.transcript = @(Get-UsbTranscript $Path)
    $record.result = $result
    $record.error = $failure
    $file = Join-Path $script:UsbSuiteDir "$Name.json"
    if (Test-Path -LiteralPath $file) { throw "Scenario name $Name is used twice in suite $($script:UsbSuite)" }
    [IO.File]::WriteAllText($file, ($record | ConvertTo-Json -Depth 32))
    $state = if ($failure) { "throws $($failure.type)" } else { 'ok' }
    Write-Host ("  {0,-48} {1,4} transfers  {2}" -f $Name, $record.transcript.Count, $state)
}

# Writes one record of a suite that is not a conversation with a phone: the
# result of calling pure code of the original (image builders, encoders and so
# on). The Rust tests read these with Oracle::suite("usb/<suite>").
#   -Name   file name of the record, unique in the suite
#   -Data   the record, as JSON data (bytes as hex strings, long data via Save-Blob)
function Save-OracleRecord {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)]$Data
    )
    $file = Join-Path $script:UsbSuiteDir "$Name.json"
    if (Test-Path -LiteralPath $file) { throw "Record name $Name is used twice in suite $($script:UsbSuite)" }
    [IO.File]::WriteAllText($file, ($Data | ConvertTo-Json -Depth 32))
    Write-Host ("  {0}" -f $Name)
}

# Runs a script block and returns @{ ok; value; error } instead of throwing, for
# records of calls that the original may refuse.
function Invoke-Recorded([scriptblock]$Body) {
    try {
        [ordered]@{ ok = $true; value = (& $Body); error = $null }
    } catch {
        $exception = Get-RootException $_
        [ordered]@{ ok = $false; value = $null; error = [ordered]@{ type = $exception.GetType().FullName; message = $exception.Message } }
    }
}
