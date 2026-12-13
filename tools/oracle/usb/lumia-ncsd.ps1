<#
.SYNOPSIS
    Records how the original code talks to a running Lumia (normal mode and
    label mode): JSON-RPC requests and their answers.

.DESCRIPTION
    A scenario is one call of NokiaCareSuiteModel, or a session of several
    calls on one connection. The arguments name the call the way the Rust port
    names it:

        execute, execute_result, execute_string, execute_integer, execute_bytes,
        execute_boolean, execute_single_value, execute_single_boolean,
        execute_string_list, send    the generic functions
        async_token, async_string, async_boolean, async_bytes, async_integer
                                     the functions of the original that answer
                                     through a callback
        product_code and the like    the requests of the application; they are
                                     made here with the generic functions of the
                                     original, in the way the application makes them
        session                      several of the above, one after the other

    In the text of an answer "%u" stands for the start of a \u escape.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle')
)

. (Join-Path $PSScriptRoot '..\usb-common.ps1')
Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'lumia-ncsd'

$Ncsd = 'WPinternals.Models.Lumia.NCSd.NokiaCareSuiteModel'

# The callbacks of the original run on the thread pool, where PowerShell cannot
# run a script block. This class takes them. An exception that the original
# lets escape from a callback would end the process; it is kept here instead.
Add-Type -TypeDefinition @'
using System;
using System.Collections.Concurrent;
using System.Text.Json;
using System.Threading;

public sealed class NcsdSink
{
    public readonly ManualResetEvent Done = new ManualResetEvent(false);
    public int Calls;
    public object State;
    public string Text;
    public bool Flag;
    public byte[] Bytes;
    public int Number;
    public bool IsNull;

    private void Finish(object state)
    {
        State = state;
        Interlocked.Increment(ref Calls);
        Done.Set();
    }

    public void OnString(object state, string result) { Text = result; IsNull = result == null; Finish(state); }
    public void OnBoolean(object state, bool result) { Flag = result; Finish(state); }
    public void OnBytes(object state, byte[] result) { Bytes = result; IsNull = result == null; Finish(state); }
    public void OnInteger(object state, int result) { Number = result; Finish(state); }
    public void OnToken(object state, JsonElement? result)
    {
        IsNull = result == null;
        Text = result == null ? null : result.Value.GetRawText();
        Finish(state);
    }

    public Delegate Bind(Type delegateType, string method)
    {
        return Delegate.CreateDelegate(delegateType, this, method);
    }
}

public static class NcsdUnhandled
{
    public static readonly ConcurrentQueue<Exception> Seen = new ConcurrentQueue<Exception>();
    public static readonly AutoResetEvent Raised = new AutoResetEvent(false);

    public static void Install()
    {
        System.Runtime.ExceptionServices.ExceptionHandling.SetUnhandledExceptionHandler(exception =>
        {
            Seen.Enqueue(exception);
            Raised.Set();
            return true;
        });
    }
}
'@
[NcsdUnhandled]::Install()

# ----------------------------------------------------------------------
# Helpers
# ----------------------------------------------------------------------

# An answer of the phone as a hex string: a text, "hex:" and raw bytes, or
# $null for a read that times out.
function ConvertTo-Read($Reply) {
    if ($null -eq $Reply) { return $null }
    if ($Reply.StartsWith('hex:')) { return $Reply.Substring(4) }
    ConvertTo-Hex ([Text.Encoding]::ASCII.GetBytes($Reply.Replace('%u', '\u')))
}

function Register-NcsdPhone([object[]]$Replies, [byte[]]$Pipes) {
    $reads = [Collections.Generic.List[object]]::new()
    foreach ($reply in $Replies) { $reads.Add((ConvertTo-Read $reply)) }
    if ($Pipes) { Register-FakePhone -Reads $reads.ToArray() -Pipes $Pipes } else { Register-FakePhone -Reads $reads.ToArray() }
}

# An answer with this result.
function Reply([string]$Result, $Id = 0) { '{"jsonrpc":"2.0","id":' + $Id + ',"result":' + $Result + '}' }

$MethodNotFound = '{"jsonrpc":"2.0","id":0,"error":{"code":-32601,"message":"Method not found"}}'

# Parameters are described as a list of @{ name; int | long | text | bytes (hex) | bool }.
function New-NcsdParams($Spec) {
    $dictionary = [Collections.Generic.Dictionary[string, object]]::new()
    foreach ($parameter in $Spec) {
        if ($parameter.Contains('int')) { $dictionary.Add($parameter['name'], [int]$parameter['int']) }
        elseif ($parameter.Contains('long')) { $dictionary.Add($parameter['name'], [long]$parameter['long']) }
        elseif ($parameter.Contains('text')) { $dictionary.Add($parameter['name'], [string]$parameter['text']) }
        elseif ($parameter.Contains('bytes')) { $dictionary.Add($parameter['name'], [byte[]](ConvertFrom-Hex $parameter['bytes'])) }
        elseif ($parameter.Contains('bool')) { $dictionary.Add($parameter['name'], [bool]$parameter['bool']) }
        else { throw "Parameter $($parameter['name']) has no value" }
    }
    $dictionary
}

function Arg([string]$Name, [string]$Kind, $Value) { [ordered]@{ name = $Name; $Kind = $Value } }

# The value of a member of a result, or $null when the member is not there.
function Get-JsonMember($Element, [string]$Name) {
    $member = [Text.Json.JsonElement]::new()
    if ($null -ne $Element -and $Element.TryGetProperty($Name, [ref]$member)) { return $member }
    $null
}

# What the application sends with a terminal challenge.
$TerminalParams = @(
    (Arg 'AsskMask' 'bytes' '01001004000000000000000000000040'),
    (Arg 'Challenge' 'bytes' ('00' * 0x88)),
    (Arg 'AsicIndex' 'int' 0)
)

# The requests of the application that are one call of a generic function.
$Plain = @{
    operator_name                = @('execute_string', 'ReadOperatorName', 'OperatorName')
    manufacturer_model_name      = @('execute_string', 'ReadManufacturerModelName', 'ManufacturerModelName')
    product_code                 = @('execute_string', 'ReadProductCode', 'ProductCode')
    firmware_version             = @('execute_string', 'ReadSwVersion', 'SwVersion')
    hardware_version             = @('execute_string', 'ReadHwVersion', 'HWVersion')
    public_id                    = @('execute_bytes', 'ReadPublicId', 'PublicId')
    bluetooth_address            = @('execute_bytes', 'ReadBtId', 'BtId')
    production_done              = @('execute_boolean', 'ReadProductionDoneState', 'ProductionDone')
    security_mode                = @('execute_string', 'GetSecurityMode', 'SecMode')
    simlock_active               = @('execute_boolean', 'ReadSimlockActive', 'SimLockActive')
    product_type                 = @('execute_single_value', 'ReadTypeDesignator', $null)
    platform_secure_boot_enabled = @('execute_single_boolean', 'ReadPlatformSecureBootEnabled', $null)
    secure_ffu_enabled           = @('execute_single_boolean', 'ReadSecureFfuEnabled', $null)
    debug_disabled               = @('execute_single_boolean', 'ReadDebugDisabled', $null)
    shk_enabled                  = @('execute_single_boolean', 'ReadSHKEnabled', $null)
    test_mode_boot_methods       = @('execute_string_list', 'ReadSupportedTestModeBootMethods', 'BootMethod')
    supported_log_files          = @('execute_string_list', 'GetSupportedLogFiles', 'SupportedLogFiles')
}

function Wait-NcsdCallback($Sink, [bool]$FailureFollows) {
    $handles = [Threading.WaitHandle[]]@($Sink.Done, [NcsdUnhandled]::Raised)
    $first = [Threading.WaitHandle]::WaitAny($handles, 20000)
    if ($first -eq [Threading.WaitHandle]::WaitTimeout) { throw 'Neither a callback nor an exception came' }
    $failure = $null
    $exception = $null
    if ($first -eq 1 -or [NcsdUnhandled]::Raised.WaitOne($(if ($FailureFollows) { 20000 } else { 250 }))) {
        if (-not [NcsdUnhandled]::Seen.TryDequeue([ref]$exception)) { throw 'An exception was announced but is not there' }
        while ($exception.InnerException -and ($exception -is [Reflection.TargetInvocationException] -or $exception -is [AggregateException])) {
            $exception = $exception.InnerException
        }
        $failure = $exception.GetType().FullName
    }
    $failure
}

# Makes one call of the original and returns its result as JSON data.
function Invoke-NcsdCall($Model, [Collections.IDictionary]$Step, [object[]]$Replies) {
    $call = $Step['call']
    if ($Plain.ContainsKey($call)) {
        $plain = $Plain[$call]
        $Step = [ordered]@{ call = $plain[0]; method = $plain[1]; element = $plain[2] }
        $call = $plain[0]
    }
    $method = $Step['method']
    $element = $Step['element']
    $hasParams = $Step.Contains('params')
    $params = if ($hasParams) { New-NcsdParams $Step['params'] } else { $null }

    switch ($call) {
        'execute' {
            [void](Invoke-Model $Model 'ExecuteJsonMethod' @($method, $params))
            return $null
        }
        # ExecuteJsonMethodAsync(string) is not asynchronous: it calls ExecuteJsonMethod.
        'execute_async_without_params' {
            [void](Invoke-Model $Model 'ExecuteJsonMethodAsync' @($method))
            return $null
        }
        'send' {
            [void](Invoke-Model $Model 'ExecuteJsonMethodAsync' @($method, $params))
            return $null
        }
        'execute_result' {
            $result = Invoke-Model $Model 'ExecuteJsonMethodAsResult' @($method, $params)
            if ($null -eq $result) { return $null }
            return $result.GetRawText()
        }
        'execute_string' {
            if ($hasParams) { return Invoke-Model $Model 'ExecuteJsonMethodAsString' @($method, $params, $element) }
            return Invoke-Model $Model 'ExecuteJsonMethodAsString' @($method, $element)
        }
        'execute_integer' {
            $value = if ($hasParams) { Invoke-Model $Model 'ExecuteJsonMethodAsInteger' @($method, $params, $element) }
            else { Invoke-Model $Model 'ExecuteJsonMethodAsInteger' @($method, $element) }
            # The original returns 0 when the value is not there. Ask a second phone
            # with the same answers whether it was.
            $present = $null
            if ($null -ne $Replies) {
                $shadow = New-Model $Ncsd @((Register-NcsdPhone $Replies))
                try { $present = $null -ne (Invoke-Model $shadow 'ExecuteJsonMethodAsJsonToken' @($method, $params, $element)) }
                finally { $shadow.Dispose() }
            }
            return [ordered]@{ value = $value; present = $present }
        }
        'execute_bytes' {
            $bytes = if ($hasParams) { Invoke-Model $Model 'ExecuteJsonMethodAsBytes' @($method, $params, $element) }
            else { Invoke-Model $Model 'ExecuteJsonMethodAsBytes' @($method, $element) }
            if ($null -eq $bytes) { return $null }
            return [ordered]@{ hex = (ConvertTo-Hex $bytes) }
        }
        'execute_boolean' { return Invoke-Model $Model 'ExecuteJsonMethodAsBoolean' @($method, $element) }
        'execute_single_value' { return Invoke-Model $Model 'ExecuteJsonMethodAsSingleValue' @($method, $params) }
        'execute_single_boolean' { return Invoke-Model $Model 'ExecuteJsonMethodAsSingleBoolean' @($method, $params) }
        'execute_string_list' {
            $list = Invoke-Model $Model 'ExecuteJsonMethodAsStringList' @($method, $element)
            if ($null -eq $list) { return $null }
            return [ordered]@{ list = [string[]]$list }
        }

        { $_ -in 'async_token', 'async_string', 'async_boolean', 'async_bytes', 'async_integer' } {
            $kind = (Get-Culture).TextInfo.ToTitleCase($call.Substring(6))
            $sink = [NcsdSink]::new()
            $callback = $sink.Bind((Get-ModelType "$Ncsd+JsonMethodCallback$kind"), "On$kind")
            $state = [object]::new()
            $leftover = $null
            while ([NcsdUnhandled]::Seen.TryDequeue([ref]$leftover)) { }
            [void][NcsdUnhandled]::Raised.WaitOne(0)
            if ($hasParams) { [void](Invoke-Model $Model "ExecuteJsonMethodAs${kind}Async" @($method, $params, $element, $state, $callback)) }
            else { [void](Invoke-Model $Model "ExecuteJsonMethodAs${kind}Async" @($method, $element, $state, $callback)) }
            # Without the name of a value the original calls back with nothing and then fails.
            $failure = Wait-NcsdCallback $sink ($null -eq $element)
            $value = $null
            if ($sink.Calls -gt 0 -and -not $sink.IsNull) {
                $value = switch ($kind) {
                    'Token' { $sink.Text }
                    'String' { $sink.Text }
                    'Boolean' { $sink.Flag }
                    'Bytes' { ConvertTo-Hex $sink.Bytes }
                    'Integer' { $sink.Number }
                }
            }
            return [ordered]@{
                callbacks      = $sink.Calls
                value          = $value
                state_returned = ($sink.Calls -gt 0 -and [object]::ReferenceEquals($sink.State, $state))
                failure        = $failure
            }
        }

        # --- the requests of the application ---

        'serial_number' {
            if ($null -eq $Step['subscription']) { return Invoke-Model $Model 'ExecuteJsonMethodAsString' @('ReadSerialNumber', 'SerialNumber') }
            $params = New-NcsdParams @((Arg 'SubscriptionId' 'int' $Step['subscription']))
            return Invoke-Model $Model 'ExecuteJsonMethodAsString' @('ReadSerialNumber', $params, 'SerialNumber')
        }
        'wlan_mac_address' {
            $bytes = Invoke-Model $Model 'ExecuteJsonMethodAsBytes' @('ReadWlanMacAddress', "WlanMacAddress$($Step['number'])")
            if ($null -eq $bytes) { return $null }
            return [ordered]@{ hex = (ConvertTo-Hex $bytes) }
        }
        'certificate_available' {
            $params = New-NcsdParams @((Arg 'CertName' 'text' $Step['name']))
            return Invoke-Model $Model 'ExecuteJsonMethodAsSingleBoolean' @('ReadCertificateAvailable', $params)
        }
        'bootloader_security_enabled' {
            # The application asks for the production state a second time when it got one; the port does not.
            $done = Invoke-Model $Model 'ExecuteJsonMethodAsBoolean' @('ReadProductionDoneState', 'ProductionDone')
            $mode = Invoke-Model $Model 'ExecuteJsonMethodAsString' @('GetSecurityMode', 'SecMode')
            return $mode.Contains('Restricted', [StringComparison]::OrdinalIgnoreCase) -and ($null -eq $done -or $done)
        }
        'uefi_certificate_status' {
            # The application makes this request once for each value; the port makes it once.
            $result = Invoke-Model $Model 'ExecuteJsonMethodAsResult' @('GetUefiCertificateStatus', $null)
            if ($null -eq $result) { return $null }
            $status = [ordered]@{}
            foreach ($name in 'BootPolicy', 'Db', 'Dbx', 'Kek', 'Pk') {
                $member = Get-JsonMember $result $name
                $status[$name] = if ($null -eq $member) { $null } else { $member.GetString() }
            }
            return $status
        }
        'log_file_size' {
            $params = New-NcsdParams @((Arg 'LogFile' 'text' $Step['name']))
            $size = Get-JsonMember (Invoke-Model $Model 'ExecuteJsonMethodAsResult' @('ReadLogFileSize', $params)) 'LogSize'
            if ($null -eq $size) { return $null }
            return $size.GetInt32()
        }
        'read_log_file_part' {
            $params = New-NcsdParams @((Arg 'LogFile' 'text' $Step['name']), (Arg 'ReadOffset' 'int' $Step['offset']), (Arg 'ReadSize' 'int' $Step['size']))
            $log = Get-JsonMember (Invoke-Model $Model 'ExecuteJsonMethodAsResult' @('ReadLogFile', $params)) 'Log'
            if ($null -eq $log) { return [ordered]@{ reported = $false; hex = '' } }
            $text = $log.GetString()
            if ($null -eq $text) { $text = '' }
            return [ordered]@{ reported = $true; hex = (ConvertTo-Hex ([Convert]::FromBase64String($text))) }
        }
        'read_log_file' {
            # The loop of NokiaNormalViewModel.SaveDeviceLogs.
            $name = $Step['name']
            $params = New-NcsdParams @((Arg 'LogFile' 'text' $name))
            $sizeElement = Get-JsonMember (Invoke-Model $Model 'ExecuteJsonMethodAsResult' @('ReadLogFileSize', $params)) 'LogSize'
            if ($null -eq $sizeElement) { return $null }
            $size = $sizeElement.GetInt32()
            $content = [IO.MemoryStream]::new()
            $complete = $true
            while ($content.Length -lt $size) {
                $params = New-NcsdParams @(
                    (Arg 'LogFile' 'text' $name),
                    (Arg 'ReadOffset' 'int' ([int]$content.Length)),
                    (Arg 'ReadSize' 'int' ([Math]::Min(0x1000, $size - [int]$content.Length))))
                $log = Get-JsonMember (Invoke-Model $Model 'ExecuteJsonMethodAsResult' @('ReadLogFile', $params)) 'Log'
                $data = [byte[]]@()
                if ($null -ne $log) {
                    $text = $log.GetString()
                    if ($null -eq $text) { $text = '' }
                    $data = [Convert]::FromBase64String($text)
                }
                if ($data.Length -eq 0) { $complete = $false; break }
                $content.Write($data, 0, $data.Length)
            }
            return [ordered]@{ size = $size; complete = $complete; length = $content.Length; sha256 = (Get-Sha256 $content.ToArray()) }
        }
        'terminal_challenge' {
            $bytes = Invoke-Model $Model 'ExecuteJsonMethodAsBytes' @('TerminalChallenge', (New-NcsdParams $TerminalParams), 'TerminalResponse')
            if ($null -eq $bytes) { return $null }
            $response = Invoke-Static 'WPinternals.Terminal.Terminal' 'Parse' @($bytes, 0)
            $entries = foreach ($entry in (Get-Member2 $response 'RawEntries').GetEnumerator()) {
                [ordered]@{ number = $entry.Key; hex = (ConvertTo-Hex $entry.Value) }
            }
            return [ordered]@{
                public_id     = ConvertTo-Hex (Get-Member2 $response 'PublicId')
                root_key_hash = ConvertTo-Hex (Get-Member2 $response 'RootKeyHash')
                entries       = @($entries)
            }
        }
        'write_nv_data' {
            $params = New-NcsdParams @((Arg 'ID' 'int' $Step['id']), (Arg 'NVData' 'bytes' $Step['data']))
            [void](Invoke-Model $Model 'ExecuteJsonMethod' @('WriteNVData', $params))
            return $null
        }
        'read_nv_data' {
            $params = New-NcsdParams @((Arg 'ID' 'int' $Step['id']))
            $bytes = Invoke-Model $Model 'ExecuteJsonMethodAsBytes' @('ReadNVData', $params, 'NVData')
            if ($null -eq $bytes) { return $null }
            return [ordered]@{ hex = (ConvertTo-Hex $bytes) }
        }
        { $_ -in 'set_device_mode', 'switch_to_flash_mode', 'reboot', 'power_off' } {
            $mode = switch ($call) { 'switch_to_flash_mode' { 'Flash' } 'reboot' { 'Normal' } 'power_off' { 'PowerOff' } default { $Step['mode'] } }
            $params = New-NcsdParams @((Arg 'DeviceMode' 'text' $mode), (Arg 'ResetMethod' 'text' 'HwReset'))
            [void](Invoke-Model $Model 'ExecuteJsonMethodAsync' @('SetDeviceMode', $params))
            return $null
        }

        # --- the part that comes from NokiaPhoneModel ---

        'set_transfer_timeout' {
            [void](Invoke-Model $Model 'SetTransferTimeout' @([int]$Step['ms']))
            return $null
        }
        'set_transfer_timeouts' {
            [void](Invoke-Model $Model 'SetTransferTimeout' @([int]$Step['read_ms'], [int]$Step['write_ms']))
            return $null
        }
        'reset_pipes' {
            [void](Invoke-Model $Model 'ResetDevice')
            return $null
        }
        default { throw "No such call: $call" }
    }
}

# One call on a fresh connection.
function Add-Ncsd([string]$Name, [Collections.IDictionary]$Step, [object[]]$Replies = @()) {
    $path = Register-NcsdPhone $Replies
    Save-UsbScenario -Name $Name -Call $Step['call'] -Arguments $Step -Path $path -Body {
        $model = New-Model $Ncsd @($path)
        try { Invoke-NcsdCall $model $Step $Replies } finally { $model.Dispose() }
    }
}

# Several calls on one connection. The outcome of every step is recorded.
function Add-NcsdSession([string]$Name, [object[]]$Steps, [object[]]$Replies = @(), [byte[]]$Pipes, $FirstId) {
    $path = Register-NcsdPhone $Replies $Pipes
    $arguments = [ordered]@{ steps = $Steps; first_id = $FirstId }
    Save-UsbScenario -Name $Name -Call 'session' -Arguments $arguments -Path $path -Body {
        $model = New-Model $Ncsd @($path)
        if ($null -ne $FirstId) { Set-Member2 $model 'MessageId' ([int]$FirstId) }
        try {
            $outcomes = foreach ($step in $Steps) {
                try {
                    [ordered]@{ result = (Invoke-NcsdCall $model $step $null); error = $null }
                } catch {
                    [ordered]@{ result = $null; error = (Get-RootException $_).GetType().FullName }
                }
            }
            [ordered]@{ steps = @($outcomes) }
        } finally {
            $model.Dispose()
        }
    }
}

function Step([string]$Call, [string]$Method, $Element, $Params) {
    $step = [ordered]@{ call = $Call; method = $Method }
    if ($null -ne $Element) { $step.element = $Element }
    if ($null -ne $Params) { $step.params = @($Params) }
    $step
}

# ----------------------------------------------------------------------
# The generic functions, each with every kind of answer
# ----------------------------------------------------------------------

# Answers that are no result. They are given to every generic function.
$NoValue = [ordered]@{
    'error-answer'        = $MethodNotFound
    'error-as-text'       = '{"jsonrpc":"2.0","id":0,"error":"Error: 150"}'
    'no-result'           = '{"jsonrpc":"2.0","id":0}'
    'result-null'         = (Reply 'null')
    'result-number'       = (Reply '5')
    'result-text'         = (Reply '"x"')
    'result-list'         = (Reply '[{"Value":1}]')
    'root-list'           = '[{"result":{"Value":1}}]'
    'root-number'         = '5'
    'root-text'           = '"result"'
    'root-null'           = 'null'
    'not-json-html'       = '<html><body>busy</body></html>'
    'not-json-cut-off'    = '{"jsonrpc":"2.0","id":0,"result":{"Value":"059'
    'not-json-nul-ended'  = 'hex:' + (ConvertTo-Hex ([Text.Encoding]::ASCII.GetBytes((Reply '{"Value":1}')))) + '00'
    'not-json-two-values' = (Reply '{"Value":1}') + (Reply '{"Value":2}')
    'empty-answer'        = ''
}

$Generic = [ordered]@{
    'string'         = (Step 'execute_string' 'ReadProductCode' 'Value')
    'integer'        = (Step 'execute_integer' 'ReadLogFileSize' 'Value')
    'bytes'          = (Step 'execute_bytes' 'ReadPublicId' 'Value')
    'boolean'        = (Step 'execute_boolean' 'ReadSimlockActive' 'Value')
    'result'         = (Step 'execute_result' 'GetUefiCertificateStatus')
    'single-value'   = (Step 'execute_single_value' 'ReadTypeDesignator')
    'single-boolean' = (Step 'execute_single_boolean' 'ReadSecureFfuEnabled')
    'string-list'    = (Step 'execute_string_list' 'GetSupportedLogFiles' 'Value')
    'void'           = (Step 'execute' 'WriteNVData')
}

foreach ($function in $Generic.GetEnumerator()) {
    foreach ($answer in $NoValue.GetEnumerator()) {
        Add-Ncsd "$($function.Key)-$($answer.Key)" $function.Value @($answer.Value)
    }
    Add-Ncsd "$($function.Key)-no-answer" $function.Value
}

# Values of every kind, asked for as every kind.
$Values = [ordered]@{
    'text'             = '"059Q9D7"'
    'text-empty'       = '""'
    'text-true'        = '"true"'
    'text-true-upper'  = '"TRUE"'
    'text-true-spaces' = '" True "'
    'text-false'       = '"false"'
    'text-false-mixed' = '"False"'
    'text-yes'         = '"yes"'
    'text-one'         = '"1"'
    'text-zero'        = '"0"'
    'text-escapes'     = '"a%u0041\n\"\\\/\b\f\r\t%u00e9%uD83D%uDE00"'
    'text-half-pair'   = '"a%uD83D"'
    'true'             = 'true'
    'false'            = 'false'
    'null'             = 'null'
    'zero'             = '0'
    'one'              = '1'
    'two'              = '2'
    'minus-zero'       = '-0'
    'minus-one'        = '-1'
    'number'           = '4096'
    'int-max'          = '2147483647'
    'int-min'          = '-2147483648'
    'int-too-large'    = '2147483648'
    'fraction'         = '1.0'
    'fraction-text'    = '1.50'
    'exponent'         = '1e2'
    'bytes'            = '[165,229,0,255,16,32,48,64,80,96,112,128,144,160,176,192,208,224,240,1]'
    'bytes-none'       = '[]'
    'bytes-spaced'     = '[ 1 , 2,  3 ]'
    'bytes-too-large'  = '[1,256]'
    'bytes-negative'   = '[1,-1]'
    'bytes-minus-zero' = '[-0]'
    'bytes-fraction'   = '[1.0]'
    'bytes-text'       = '["1","2"]'
    'bytes-nested'     = '[[1],[2]]'
    'texts'            = '["a.log","b.txt"]'
    'mixed-list'       = '["a", 1, true, null, {"x": 1}, [2], 1.50]'
    'list-half-pair'   = '["a","%uDC00"]'
    'object'           = '{"x": 1}'
}

foreach ($function in 'string', 'integer', 'bytes', 'boolean', 'single-value', 'single-boolean', 'string-list') {
    foreach ($value in $Values.GetEnumerator()) {
        Add-Ncsd "$function-of-$($value.Key)" $Generic[$function] @((Reply ('{"Value":' + $value.Value + '}')))
    }
    Add-Ncsd "$function-value-missing" $Generic[$function] @((Reply '{"Other":1}'))
    Add-Ncsd "$function-result-empty" $Generic[$function] @((Reply '{}'))
}

# The whole result.
Add-Ncsd 'result-object' $Generic['result'] @((Reply '{"BootPolicy":"Retail","Db":"Production"}'))
Add-Ncsd 'result-object-empty' $Generic['result'] @((Reply '{}'))
Add-Ncsd 'result-object-spaced' $Generic['result'] @("{ `"jsonrpc`" : `"2.0`",`r`n  `"id`" : 0,`r`n  `"result`" : { `"A`" : [ 1, 2 ],`t`"B`" : null }`r`n}`r`n")
Add-Ncsd 'result-with-params' (Step 'execute_result' 'ReadLogFileSize' $null (Arg 'LogFile' 'text' 'pmic.log')) @((Reply '{"LogSize":4096}'))
Add-Ncsd 'void-good' $Generic['void'] @((Reply '{}'))
Add-Ncsd 'void-with-params' (Step 'execute' 'WriteNVData' $null @((Arg 'ID' 'int' 3534), (Arg 'NVData' 'bytes' '00'))) @((Reply '{}'))

# How an answer is read.
$Reading = [ordered]@{
    'second-value-of-two'      = (Reply '{"MessageVersion":0,"Value":"second"}')
    'first-value-of-two'       = (Reply '{"Value":"first","MessageVersion":0}')
    'value-twice'              = (Reply '{"Value":"one","Value":"two"}')
    'result-twice'             = '{"result":{"Value":"one"},"id":0,"result":{"Value":"two"}}'
    'result-and-error'         = '{"id":0,"error":{"code":1,"message":"x"},"result":{"Value":"kept"}}'
    'escaped-names'            = '{"res%u0075lt":{"V%u0061lue":"found"}}'
    'name-in-other-case'       = (Reply '{"value":"lower"}')
    'spaces-and-line-breaks'   = "`r`n { `"result`" :`t{ `"Value`" : `"spaced`" } } `r`n"
    'bytes-outside-ascii'      = 'hex:' + (ConvertTo-Hex ([Text.Encoding]::ASCII.GetBytes('{"result":{"Value":"caf'))) + 'C3A9' + (ConvertTo-Hex ([Text.Encoding]::ASCII.GetBytes('"}}')))
    'byte-order-mark'          = 'hex:EFBBBF' + (ConvertTo-Hex ([Text.Encoding]::ASCII.GetBytes((Reply '{"Value":"x"}'))))
    'nested-64-deep'           = '{"result":{"Value":"deep","Nest":' + ('[' * 62) + (']' * 62) + '}}'
    'nested-65-deep'           = '{"result":{"Value":"deep","Nest":' + ('[' * 63) + (']' * 63) + '}}'
    'trailing-comma'           = '{"result":{"Value":"x",}}'
    'trailing-comma-in-list'   = '{"result":{"Value":"x","L":[1,]}}'
    'comment'                  = '{"result":{"Value":"x"}} // done'
    'single-quotes'            = "{'result':{'Value':'x'}}"
    'unquoted-name'            = '{result:{"Value":"x"}}'
    'leading-zero'             = '{"result":{"Value":"x","N":012}}'
    'plus-sign'                = '{"result":{"Value":"x","N":+1}}'
    'bare-fraction'            = '{"result":{"Value":"x","N":.5}}'
    'number-without-digits'    = '{"result":{"Value":"x","N":1.}}'
    'exponent-without-digits'  = '{"result":{"Value":"x","N":1e}}'
    'capital-literal'          = '{"result":{"Value":"x","N":True}}'
    'unknown-escape'           = '{"result":{"Value":"a\x41"}}'
    'short-unicode-escape'     = '{"result":{"Value":"a\u12"}}'
    'control-character'        = "{`"result`":{`"Value`":`"a`tb`"}}"
    'string-without-end'       = '{"result":{"Value":"x}}'
    'missing-colon'            = '{"result":{"Value" "x"}}'
    'missing-comma'            = '{"result":{"Value":"x" "Other":1}}'
    'only-spaces'              = '   '
}
foreach ($answer in $Reading.GetEnumerator()) {
    Add-Ncsd "reading-$($answer.Key)" $Generic['string'] @($answer.Value)
}
Add-Ncsd 'reading-first-value-twice' $Generic['single-value'] @((Reply '{"Value":"one","Value":"two"}'))
Add-Ncsd 'reading-single-value-with-version-first' $Generic['single-value'] @((Reply '{"MessageVersion":0,"TypeDesignator":"RM-821"}'))
Add-Ncsd 'reading-single-value-with-version-last' $Generic['single-value'] @((Reply '{"TypeDesignator":"RM-821","MessageVersion":0}'))

# An answer has to fit one read of 64 KiB.
$long = 'x' * (0x10000 - (Reply '{"Value":""}').Length)
Add-Ncsd 'answer-of-64-kib' $Generic['string'] @((Reply ('{"Value":"' + $long + '"}')))
Add-NcsdSession 'answer-longer-than-64-kib' @($Generic['string'], $Generic['string']) @((Reply ('{"Value":"' + $long + 'yz"}')))

# ----------------------------------------------------------------------
# Requests
# ----------------------------------------------------------------------

$ascii = -join (0..127 | ForEach-Object { [char]$_ })
$beyond = [string][char]0xE9 + [char]0x20AC + [char]::ConvertFromUtf32(0x1F600)
Add-Ncsd 'request-text-of-every-ascii-character' (Step 'execute_string' 'ReadX' 'Value' (Arg 'Text' 'text' $ascii)) @((Reply '{"Value":"y"}'))
Add-Ncsd 'request-text-outside-ascii' (Step 'execute_string' 'ReadX' 'Value' (Arg 'Text' 'text' $beyond)) @((Reply '{"Value":"y"}'))
Add-Ncsd 'request-method-with-special-characters' (Step 'execute_string' ("Read`"<&'+>``\/" + $beyond + "`n") 'Value' @()) @((Reply '{"Value":"y"}'))
Add-Ncsd 'request-names-with-special-characters' (Step 'execute_string' 'ReadX' 'Value' @((Arg ("K`"e<y\" + $beyond) 'int' 1), (Arg '' 'int' 2))) @((Reply '{"Value":"y"}'))
Add-Ncsd 'request-numbers' (Step 'execute_string' 'ReadX' 'Value' @(
        (Arg 'Zero' 'int' 0), (Arg 'Negative' 'int' (-7)), (Arg 'Max' 'int' 2147483647), (Arg 'Min' 'int' (-2147483648)),
        (Arg 'Long' 'long' 1234567890123), (Arg 'LongMin' 'long' ([long]::MinValue)))) @((Reply '{"Value":"y"}'))
Add-Ncsd 'request-bytes' (Step 'execute_string' 'ReadX' 'Value' @(
        (Arg 'None' 'bytes' ''), (Arg 'One' 'bytes' '00'), (Arg 'All' 'bytes' (ConvertTo-Hex ([byte[]](0..255)))))) @((Reply '{"Value":"y"}'))
Add-Ncsd 'request-flags' (Step 'execute_string' 'ReadX' 'Value' @((Arg 'Yes' 'bool' $true), (Arg 'No' 'bool' $false))) @((Reply '{"Value":"y"}'))
Add-Ncsd 'request-empty-params' (Step 'execute_string' 'ReadX' 'Value' @()) @((Reply '{"Value":"y"}'))
Add-Ncsd 'request-params-for-every-function' (Step 'execute_integer' 'ReadX' 'Value' (Arg 'A' 'int' 1)) @((Reply '{"Value":7}'))
Add-Ncsd 'request-params-for-bytes' (Step 'execute_bytes' 'ReadX' 'Value' (Arg 'A' 'int' 1)) @((Reply '{"Value":[7]}'))
Add-Ncsd 'request-params-for-single-value' (Step 'execute_single_value' 'ReadX' $null (Arg 'A' 'int' 1)) @((Reply '{"Value":7}'))
Add-Ncsd 'request-params-for-single-boolean' (Step 'execute_single_boolean' 'ReadX' $null (Arg 'A' 'int' 1)) @((Reply '{"Value":1}'))

# The original adds MessageVersion itself and fails when the caller has it
# already. The number of the request is used up by then.
Add-NcsdSession 'request-with-reserved-name' @(
    (Step 'execute_string' 'ReadX' 'Value' (Arg 'MessageVersion' 'int' 1)),
    (Step 'send' 'SetX' $null (Arg 'MessageVersion' 'int' 1)),
    (Step 'execute_string' 'ReadY' 'Value')
) @((Reply '{"Value":"y"}' 2))

# Every request gets the next number, whatever kind it is and however it ends.
Add-NcsdSession 'numbers-count-up' @(
    (Step 'execute_string' 'ReadA' 'Value'),
    (Step 'send' 'SetB' $null (Arg 'DeviceMode' 'text' 'Test')),
    (Step 'execute' 'WriteC' $null (Arg 'ID' 'int' 1)),
    (Step 'execute_async_without_params' 'DoD'),
    (Step 'execute_bytes' 'ReadE' 'Value'),
    (Step 'execute_string' 'ReadF' 'Value'),
    (Step 'execute_string' 'ReadG' 'Value'),
    (Step 'execute_result' 'ReadH'),
    (Step 'execute_integer' 'ReadI' 'Value')
) @((Reply '{"Value":"a"}' 0), (Reply '{}' 2), (Reply '{}' 3), $MethodNotFound, '<not json>', $null, (Reply '{"Value":"h"}' 7), (Reply '{"Value":8}' 8))
Add-NcsdSession 'numbers-wrap-around' @(
    (Step 'execute_string' 'ReadA' 'Value'),
    (Step 'execute_string' 'ReadB' 'Value'),
    (Step 'send' 'SetC')
) @((Reply '{"Value":"a"}' 2147483647), (Reply '{"Value":"b"}' (-2147483648))) -FirstId 2147483647
Add-NcsdSession 'numbers-negative' @((Step 'execute_string' 'ReadA' 'Value'), (Step 'execute_string' 'ReadB' 'Value')) @((Reply '{"Value":"a"}' (-1)), (Reply '{"Value":"b"}' 0)) -FirstId (-1)

# Requests that are sent without waiting for an answer.
Add-Ncsd 'send-without-params' (Step 'send' 'Ping')
Add-Ncsd 'send-with-params' (Step 'send' 'SetDeviceMode' $null @((Arg 'DeviceMode' 'text' 'Flash'), (Arg 'ResetMethod' 'text' 'HwReset')))
Add-Ncsd 'send-leaves-the-answer-unread' (Step 'send' 'Ping') @((Reply '{}'))
Add-Ncsd 'async-without-params-waits-for-the-answer' (Step 'execute_async_without_params' 'Ping') @((Reply '{}'))
Add-Ncsd 'async-without-params-no-answer' (Step 'execute_async_without_params' 'Ping')

# ----------------------------------------------------------------------
# The functions that answer through a callback
# ----------------------------------------------------------------------

Add-Ncsd 'callback-token' (Step 'async_token' 'ReadX' 'Value') @((Reply '{"Value": {"a": [1, 2]} }'))
Add-Ncsd 'callback-token-with-params' (Step 'async_token' 'ReadX' 'Value' (Arg 'A' 'int' 1)) @((Reply '{"Value":"text"}'))
Add-Ncsd 'callback-token-value-missing' (Step 'async_token' 'ReadX' 'Value') @((Reply '{"Other":1}'))
Add-Ncsd 'callback-token-error-answer' (Step 'async_token' 'ReadX' 'Value') @($MethodNotFound)
Add-Ncsd 'callback-token-result-null' (Step 'async_token' 'ReadX' 'Value') @((Reply 'null'))
Add-Ncsd 'callback-token-root-list' (Step 'async_token' 'ReadX' 'Value') @('[1]')
Add-Ncsd 'callback-token-not-json' (Step 'async_token' 'ReadX' 'Value') @('<html>')
Add-Ncsd 'callback-token-empty-answer' (Step 'async_token' 'ReadX' 'Value') @('')
Add-Ncsd 'callback-token-no-answer' (Step 'async_token' 'ReadX' 'Value')
Add-Ncsd 'callback-token-without-a-name' (Step 'async_token' 'ReadX') @((Reply '{"Value":1}'))
Add-Ncsd 'callback-string' (Step 'async_string' 'ReadProductCode' 'Value') @((Reply '{"Value":"059Q9D7"}'))
Add-Ncsd 'callback-string-with-params' (Step 'async_string' 'ReadX' 'Value' (Arg 'A' 'int' 1)) @((Reply '{"Value":"a%u0041\n"}'))
Add-Ncsd 'callback-string-of-number' (Step 'async_string' 'ReadX' 'Value') @((Reply '{"Value": 1.50 }'))
Add-Ncsd 'callback-string-value-missing' (Step 'async_string' 'ReadX' 'Value') @((Reply '{}'))
Add-Ncsd 'callback-string-no-answer' (Step 'async_string' 'ReadX' 'Value')
Add-Ncsd 'callback-boolean' (Step 'async_boolean' 'ReadSimlockActive' 'Value') @((Reply '{"Value":true}'))
Add-Ncsd 'callback-boolean-false-with-params' (Step 'async_boolean' 'ReadX' 'Value' (Arg 'A' 'int' 1)) @((Reply '{"Value":false}'))
Add-Ncsd 'callback-boolean-of-text' (Step 'async_boolean' 'ReadX' 'Value') @((Reply '{"Value":"true"}'))
Add-Ncsd 'callback-boolean-of-number' (Step 'async_boolean' 'ReadX' 'Value') @((Reply '{"Value":1}'))
Add-Ncsd 'callback-boolean-error-answer' (Step 'async_boolean' 'ReadX' 'Value') @($MethodNotFound)
Add-Ncsd 'callback-bytes' (Step 'async_bytes' 'ReadPublicId' 'Value') @((Reply '{"Value":[165,229,0,255]}'))
Add-Ncsd 'callback-bytes-none-with-params' (Step 'async_bytes' 'ReadX' 'Value' (Arg 'A' 'int' 1)) @((Reply '{"Value":[]}'))
Add-Ncsd 'callback-bytes-too-large' (Step 'async_bytes' 'ReadX' 'Value') @((Reply '{"Value":[256]}'))
Add-Ncsd 'callback-bytes-of-text' (Step 'async_bytes' 'ReadX' 'Value') @((Reply '{"Value":"a5e5"}'))
Add-Ncsd 'callback-bytes-not-json' (Step 'async_bytes' 'ReadX' 'Value') @('{"result":')
Add-Ncsd 'callback-integer' (Step 'async_integer' 'ReadLogFileSize' 'Value') @((Reply '{"Value":4096}'))
Add-Ncsd 'callback-integer-negative-with-params' (Step 'async_integer' 'ReadX' 'Value' (Arg 'A' 'int' 1)) @((Reply '{"Value":-5}'))
Add-Ncsd 'callback-integer-of-fraction' (Step 'async_integer' 'ReadX' 'Value') @((Reply '{"Value":1.5}'))
Add-Ncsd 'callback-integer-of-text' (Step 'async_integer' 'ReadX' 'Value') @((Reply '{"Value":"5"}'))
Add-Ncsd 'callback-integer-no-answer' (Step 'async_integer' 'ReadX' 'Value')

# ----------------------------------------------------------------------
# The requests of the application
# ----------------------------------------------------------------------

function Call([string]$Call) { [ordered]@{ call = $Call } }

$Application = [ordered]@{
    operator_name                = (Reply '{"OperatorName":"000-NL"}')
    manufacturer_model_name      = (Reply '{"ManufacturerModelName":"RM-821_eu_denmark_251"}')
    product_code                 = (Reply '{"ProductCode":"059Q9D7"}')
    firmware_version             = (Reply '{"SwVersion":"3051.40000.1349.0007"}')
    hardware_version             = (Reply '{"HWVersion":"1002"}')
    public_id                    = (Reply '{"PublicId":[165,229,18,52,86,120,154,188,222,240,1,35,69,103,137,171,205,239,16,50]}')
    bluetooth_address            = (Reply '{"BtId":[188,198,219,18,52,86]}')
    production_done              = (Reply '{"ProductionDone":true}')
    security_mode                = (Reply '{"SecMode":"Restricted"}')
    simlock_active               = (Reply '{"SimLockActive":false}')
    product_type                 = (Reply '{"TypeDesignator":"RM-821"}')
    platform_secure_boot_enabled = (Reply '{"PlatformSecureBootEnabled":true}')
    secure_ffu_enabled           = (Reply '{"SecureFfuEnabled":"true"}')
    debug_disabled               = (Reply '{"DebugDisabled":1}')
    shk_enabled                  = (Reply '{"SHKEnabled":false}')
    test_mode_boot_methods       = (Reply '{"BootMethod":["USB","eMMC"]}')
    supported_log_files          = (Reply '{"SupportedLogFiles":["pmic.log","reset.log"]}')
}
foreach ($request in $Application.GetEnumerator()) {
    $name = $request.Key -replace '_', '-'
    Add-Ncsd "app-$name" (Call $request.Key) @($request.Value)
    Add-Ncsd "app-$name-error-answer" (Call $request.Key) @($MethodNotFound)
    Add-Ncsd "app-$name-no-answer" (Call $request.Key)
}
Add-Ncsd 'app-production-done-as-text' (Call 'production_done') @((Reply '{"ProductionDone":"True"}'))
Add-Ncsd 'app-test-mode-boot-methods-none' (Call 'test_mode_boot_methods') @((Reply '{"BootMethod":[]}'))
Add-Ncsd 'app-product-type-with-message-version' (Call 'product_type') @((Reply '{"TypeDesignator":"RM-1085","MessageVersion":0}'))

Add-Ncsd 'app-serial-number-label-mode' ([ordered]@{ call = 'serial_number' }) @((Reply '{"SerialNumber":"356355051883955"}'))
Add-Ncsd 'app-serial-number-first-sim' ([ordered]@{ call = 'serial_number'; subscription = 0 }) @((Reply '{"SerialNumber":"356355051883955"}'))
Add-Ncsd 'app-serial-number-second-sim' ([ordered]@{ call = 'serial_number'; subscription = 1 }) @((Reply '{"SerialNumber":"356355051883963"}'))
Add-Ncsd 'app-serial-number-no-second-sim' ([ordered]@{ call = 'serial_number'; subscription = 1 }) @($MethodNotFound)
foreach ($number in 1..4) {
    Add-Ncsd "app-wlan-mac-address-$number" ([ordered]@{ call = 'wlan_mac_address'; number = $number }) @((Reply '{"WlanMacAddress1":[188,198,219,0,0,1],"WlanMacAddress2":[188,198,219,0,0,2],"WlanMacAddress3":[188,198,219,0,0,3]}'))
}
Add-Ncsd 'app-certificate-available' ([ordered]@{ call = 'certificate_available'; name = 'RDC' }) @((Reply '{"CertificateAvailable":true}'))
Add-Ncsd 'app-certificate-not-available' ([ordered]@{ call = 'certificate_available'; name = 'RDC' }) @((Reply '{"CertificateAvailable":"False"}'))
Add-Ncsd 'app-certificate-error-answer' ([ordered]@{ call = 'certificate_available'; name = 'RDC' }) @($MethodNotFound)

# The security of the boot loader: production state first, then the security mode.
$Security = [ordered]@{
    'done-and-restricted'        = @((Reply '{"ProductionDone":true}'), (Reply '{"SecMode":"Restricted"}' 1))
    'not-done-and-restricted'    = @((Reply '{"ProductionDone":false}'), (Reply '{"SecMode":"Restricted"}' 1))
    'done-and-open'              = @((Reply '{"ProductionDone":true}'), (Reply '{"SecMode":"Open"}' 1))
    'done-as-text'               = @((Reply '{"ProductionDone":"true"}'), (Reply '{"SecMode":"restricted"}' 1))
    'not-reported-restricted'    = @($MethodNotFound, (Reply '{"SecMode":"RESTRICTED"}' 1))
    'not-reported-open'          = @($MethodNotFound, (Reply '{"SecMode":"Open"}' 1))
    'unrestricted-is-restricted' = @((Reply '{"ProductionDone":true}'), (Reply '{"SecMode":"Unrestricted"}' 1))
    'no-security-mode'           = @((Reply '{"ProductionDone":true}'), $MethodNotFound)
    'no-answer'                  = @()
    'no-second-answer'           = @((Reply '{"ProductionDone":true}'))
}
foreach ($case in $Security.GetEnumerator()) {
    Add-Ncsd "app-bootloader-security-$($case.Key)" (Call 'bootloader_security_enabled') $case.Value
}

Add-Ncsd 'app-uefi-certificate-status' (Call 'uefi_certificate_status') @((Reply '{"BootPolicy":"Retail","Db":"Production","Dbx":"Production","Kek":"Production","Pk":"Production"}'))
Add-Ncsd 'app-uefi-certificate-status-partly' (Call 'uefi_certificate_status') @((Reply '{"Pk":"Test","Db":null,"Extra":1}'))
Add-Ncsd 'app-uefi-certificate-status-wrong-kind' (Call 'uefi_certificate_status') @((Reply '{"BootPolicy":1}'))
Add-Ncsd 'app-uefi-certificate-status-error-answer' (Call 'uefi_certificate_status') @($MethodNotFound)
Add-Ncsd 'app-uefi-certificate-status-no-answer' (Call 'uefi_certificate_status')

# Log files.
function Get-LogBytes([int]$Count) { , [byte[]](0..($Count - 1) | ForEach-Object { ($_ * 7 + 3) % 251 }) }
function LogAnswer([byte[]]$Data, $Id = 0) { Reply ('{"Log":"' + [Convert]::ToBase64String($Data) + '"}') $Id }

Add-Ncsd 'app-log-file-size' ([ordered]@{ call = 'log_file_size'; name = 'pmic.log' }) @((Reply '{"LogSize":8292}'))
Add-Ncsd 'app-log-file-size-zero' ([ordered]@{ call = 'log_file_size'; name = 'pmic.log' }) @((Reply '{"LogSize":0}'))
Add-Ncsd 'app-log-file-size-unknown-file' ([ordered]@{ call = 'log_file_size'; name = 'none.log' }) @($MethodNotFound)
Add-Ncsd 'app-log-file-size-missing' ([ordered]@{ call = 'log_file_size'; name = 'pmic.log' }) @((Reply '{}'))
Add-Ncsd 'app-log-file-size-as-text' ([ordered]@{ call = 'log_file_size'; name = 'pmic.log' }) @((Reply '{"LogSize":"8292"}'))
Add-Ncsd 'app-log-file-size-name-with-special-characters' ([ordered]@{ call = 'log_file_size'; name = "C:\Data\a b'<1>.log" }) @((Reply '{"LogSize":1}'))

$log = Get-LogBytes 100
Add-Ncsd 'app-log-file-part' ([ordered]@{ call = 'read_log_file_part'; name = 'pmic.log'; offset = 4096; size = 100 }) @((LogAnswer $log))
Add-Ncsd 'app-log-file-part-with-line-breaks' ([ordered]@{ call = 'read_log_file_part'; name = 'pmic.log'; offset = 0; size = 100 }) @((Reply ('{"Log":"' + ([Convert]::ToBase64String($log, 'InsertLineBreaks') -replace "`r`n", '\r\n') + '"}')))
Add-Ncsd 'app-log-file-part-empty' ([ordered]@{ call = 'read_log_file_part'; name = 'pmic.log'; offset = 0; size = 100 }) @((Reply '{"Log":""}'))
Add-Ncsd 'app-log-file-part-null' ([ordered]@{ call = 'read_log_file_part'; name = 'pmic.log'; offset = 0; size = 100 }) @((Reply '{"Log":null}'))
Add-Ncsd 'app-log-file-part-missing' ([ordered]@{ call = 'read_log_file_part'; name = 'pmic.log'; offset = 0; size = 100 }) @((Reply '{"Other":1}'))
Add-Ncsd 'app-log-file-part-error-answer' ([ordered]@{ call = 'read_log_file_part'; name = 'pmic.log'; offset = 0; size = 100 }) @($MethodNotFound)
Add-Ncsd 'app-log-file-part-not-base64' ([ordered]@{ call = 'read_log_file_part'; name = 'pmic.log'; offset = 0; size = 100 }) @((Reply '{"Log":"TG9"}'))
Add-Ncsd 'app-log-file-part-not-text' ([ordered]@{ call = 'read_log_file_part'; name = 'pmic.log'; offset = 0; size = 100 }) @((Reply '{"Log":[1,2]}'))
Add-Ncsd 'app-log-file-part-no-answer' ([ordered]@{ call = 'read_log_file_part'; name = 'pmic.log'; offset = 0; size = 100 })

# A file of two full parts and a short one.
$log = Get-LogBytes 8292
Add-Ncsd 'app-log-file-in-three-parts' ([ordered]@{ call = 'read_log_file'; name = 'pmic.log' }) @(
    (Reply '{"LogSize":8292}'),
    (LogAnswer ([byte[]]$log[0..4095]) 1),
    (LogAnswer ([byte[]]$log[4096..8191]) 2),
    (LogAnswer ([byte[]]$log[8192..8291]) 3))
# A file that ends exactly with a full part.
Add-Ncsd 'app-log-file-of-two-full-parts' ([ordered]@{ call = 'read_log_file'; name = 'reset.log' }) @(
    (Reply '{"LogSize":8192}'), (LogAnswer ([byte[]]$log[0..4095]) 1), (LogAnswer ([byte[]]$log[4096..8191]) 2))
# The phone gives fewer bytes than asked for; the next request starts where the bytes ended.
Add-Ncsd 'app-log-file-in-short-parts' ([ordered]@{ call = 'read_log_file'; name = 'pmic.log' }) @(
    (Reply '{"LogSize":5000}'), (LogAnswer ([byte[]]$log[0..2999]) 1), (LogAnswer ([byte[]]$log[3000..4999]) 2))
Add-Ncsd 'app-log-file-one-byte' ([ordered]@{ call = 'read_log_file'; name = 'pmic.log' }) @((Reply '{"LogSize":1}'), (LogAnswer ([byte[]]@(0x41)) 1))
Add-Ncsd 'app-log-file-empty' ([ordered]@{ call = 'read_log_file'; name = 'pmic.log' }) @((Reply '{"LogSize":0}'))
Add-Ncsd 'app-log-file-stops-early' ([ordered]@{ call = 'read_log_file'; name = 'pmic.log' }) @(
    (Reply '{"LogSize":8292}'), (LogAnswer ([byte[]]$log[0..4095]) 1), (Reply '{"Log":""}' 2))
Add-Ncsd 'app-log-file-part-refused' ([ordered]@{ call = 'read_log_file'; name = 'pmic.log' }) @(
    (Reply '{"LogSize":8292}'), (LogAnswer ([byte[]]$log[0..4095]) 1), $MethodNotFound)
Add-Ncsd 'app-log-file-more-than-asked' ([ordered]@{ call = 'read_log_file'; name = 'pmic.log' }) @(
    (Reply '{"LogSize":100}'), (LogAnswer ([byte[]]$log[0..199]) 1))
Add-Ncsd 'app-log-file-unknown' ([ordered]@{ call = 'read_log_file'; name = 'none.log' }) @($MethodNotFound)
Add-Ncsd 'app-log-file-connection-lost' ([ordered]@{ call = 'read_log_file'; name = 'pmic.log' }) @(
    (Reply '{"LogSize":8292}'), (LogAnswer ([byte[]]$log[0..4095]) 1))

# Label mode: the terminal challenge. The response is a root node 0x10000 that
# holds numbered entries; 3 is the public id and 7 the hash of the root key.
function Node([int]$Number, [byte[]]$Data) { , ([byte[]]([BitConverter]::GetBytes($Number) + [BitConverter]::GetBytes([int]$Data.Length) + $Data)) }
function TerminalAnswer([byte[]]$Response) { Reply ('{"TerminalResponse":[' + ($Response -join ',') + ']}') }
$publicId = [byte[]](1..20 | ForEach-Object { 0xA0 + $_ })
$rootKeyHash = [byte[]](1..32 | ForEach-Object { 0x40 + $_ })
$entries = [byte[]]((Node 1 ([byte[]]@(2, 0, 0, 0))) + (Node 3 $publicId) + (Node 7 $rootKeyHash) + (Node 0x1C ([byte[]]@())))
$Terminal = [ordered]@{
    'good'                  = (Node 0x10000 $entries)
    'without-entries'       = (Node 0x10000 ([byte[]]@()))
    'only-public-id'        = (Node 0x10000 (Node 3 $publicId))
    'bytes-after-the-root'  = [byte[]]((Node 0x10000 (Node 7 $rootKeyHash)) + [byte[]]@(1, 2, 3))
    'other-root'            = (Node 0x10001 $entries)
    'too-short'             = [byte[]]@(0, 0, 1, 0, 4, 0, 0)
    'no-bytes'              = [byte[]]@()
    'root-longer-than-data' = [byte[]]((Node 0x10000 $entries)[0..40])
    'entry-cut-off'         = [byte[]]([BitConverter]::GetBytes(0x10000) + [BitConverter]::GetBytes(12) + [BitConverter]::GetBytes(3) + [BitConverter]::GetBytes(20) + [byte[]]@(1, 2, 3, 4))
    'entry-header-cut-off'  = [byte[]]([BitConverter]::GetBytes(0x10000) + [BitConverter]::GetBytes(5) + [byte[]]@(3, 0, 0, 0, 0))
    'entry-negative-size'   = [byte[]]([BitConverter]::GetBytes(0x10000) + [BitConverter]::GetBytes(12) + [BitConverter]::GetBytes(3) + [BitConverter]::GetBytes(-4) + [byte[]]@(1, 2, 3, 4))
    'root-negative-size'    = [byte[]]([BitConverter]::GetBytes(0x10000) + [BitConverter]::GetBytes(-1) + [byte[]]@(1, 2, 3, 4))
    'entry-twice'           = (Node 0x10000 ([byte[]]((Node 3 $publicId) + (Node 3 $publicId))))
    'entry-past-the-root'   = [byte[]]([BitConverter]::GetBytes(0x10000) + [BitConverter]::GetBytes(9) + (Node 3 ([byte[]]@(1, 2, 3, 4))))
}
foreach ($case in $Terminal.GetEnumerator()) {
    Add-Ncsd "app-terminal-challenge-$($case.Key)" (Call 'terminal_challenge') @((TerminalAnswer $case.Value))
}
Add-Ncsd 'app-terminal-challenge-error-answer' (Call 'terminal_challenge') @($MethodNotFound)
Add-Ncsd 'app-terminal-challenge-not-bytes' (Call 'terminal_challenge') @((Reply '{"TerminalResponse":"AAAB"}'))
Add-Ncsd 'app-terminal-challenge-no-answer' (Call 'terminal_challenge')

Add-Ncsd 'app-write-nv-data' ([ordered]@{ call = 'write_nv_data'; id = 3534; data = '00' }) @((Reply '{}'))
Add-Ncsd 'app-write-nv-data-refused' ([ordered]@{ call = 'write_nv_data'; id = 3534; data = '00' }) @('{"jsonrpc":"2.0","id":0,"error":{"code":150,"message":"Error: 150"}}')
Add-Ncsd 'app-write-nv-data-no-answer' ([ordered]@{ call = 'write_nv_data'; id = 3534; data = '0102FF' })
Add-Ncsd 'app-read-nv-data' ([ordered]@{ call = 'read_nv_data'; id = 3534 }) @((Reply '{"NVData":[0]}'))
Add-Ncsd 'app-read-nv-data-not-written' ([ordered]@{ call = 'read_nv_data'; id = 3534 }) @('{"jsonrpc":"2.0","id":0,"error":{"code":1,"message":"value not written"}}')

foreach ($mode in 'Normal', 'Flash', 'PowerOff') {
    Add-Ncsd "app-set-device-mode-$($mode.ToLowerInvariant())" ([ordered]@{ call = 'set_device_mode'; mode = $mode })
}
Add-Ncsd 'app-switch-to-flash-mode' (Call 'switch_to_flash_mode')
Add-Ncsd 'app-reboot' (Call 'reboot')
Add-Ncsd 'app-power-off' (Call 'power_off')

# What the info page of the application reads in normal mode, in its order.
Add-NcsdSession 'app-normal-mode-info' @(
    (Call 'operator_name'), (Call 'manufacturer_model_name'), (Call 'product_code'), (Call 'firmware_version'), (Call 'hardware_version'),
    [ordered]@{ call = 'serial_number'; subscription = 0 }, [ordered]@{ call = 'serial_number'; subscription = 1 },
    (Call 'public_id'), (Call 'bluetooth_address'),
    [ordered]@{ call = 'wlan_mac_address'; number = 1 }, [ordered]@{ call = 'wlan_mac_address'; number = 2 },
    (Call 'bootloader_security_enabled'), (Call 'simlock_active'), (Call 'uefi_certificate_status'),
    (Call 'product_type'), (Call 'platform_secure_boot_enabled'), (Call 'secure_ffu_enabled'), (Call 'debug_disabled'), (Call 'shk_enabled'),
    [ordered]@{ call = 'certificate_available'; name = 'RDC' }, (Call 'test_mode_boot_methods'), (Call 'supported_log_files'),
    (Call 'switch_to_flash_mode')
) @(
    (Reply '{"OperatorName":"000-NL"}' 0), (Reply '{"ManufacturerModelName":"RM-1085_1045"}' 1), (Reply '{"ProductCode":"059X4T1"}' 2),
    (Reply '{"SwVersion":"01078.00053.16236.35035"}' 3), (Reply '{"HWVersion":"3.0.0.0"}' 4),
    (Reply '{"SerialNumber":"356355051883955"}' 5), '{"jsonrpc":"2.0","id":6,"error":{"code":-1,"message":"No such subscription"}}',
    (Reply '{"PublicId":[165,229,18,52,86,120,154,188,222,240,1,35,69,103,137,171,205,239,16,50]}' 7), (Reply '{"BtId":[188,198,219,18,52,86]}' 8),
    (Reply '{"WlanMacAddress1":[188,198,219,0,0,1]}' 9), (Reply '{"WlanMacAddress1":[188,198,219,0,0,1]}' 10),
    (Reply '{"ProductionDone":true}' 11), (Reply '{"SecMode":"Restricted"}' 12), (Reply '{"SimLockActive":false}' 13),
    (Reply '{"BootPolicy":"Retail","Db":"Production","Dbx":"Production","Kek":"Production","Pk":"Production"}' 14),
    (Reply '{"TypeDesignator":"RM-1085"}' 15), (Reply '{"PlatformSecureBootEnabled":true}' 16), (Reply '{"SecureFfuEnabled":true}' 17),
    (Reply '{"DebugDisabled":true}' 18), '{"jsonrpc":"2.0","id":19,"error":{"code":-32601,"message":"Method not found"}}',
    (Reply '{"CertificateAvailable":false}' 20), (Reply '{"BootMethod":["USB"]}' 21), (Reply '{"SupportedLogFiles":["pmic.log"]}' 22)
)

# ----------------------------------------------------------------------
# Time limits and the reset of the pipes (NokiaPhoneModel)
# ----------------------------------------------------------------------

Add-NcsdSession 'time-limit-for-a-fast-probe' @(
    [ordered]@{ call = 'set_transfer_timeout'; ms = 3000 }, (Call 'product_code'),
    [ordered]@{ call = 'set_transfer_timeout'; ms = 30000 }, (Call 'firmware_version')
) @((Reply '{"ProductCode":"059Q9D7"}'), (Reply '{"SwVersion":"1.0"}' 1))
Add-NcsdSession 'time-limit-of-reads-only' @([ordered]@{ call = 'set_transfer_timeouts'; read_ms = 10000; write_ms = -1 }, (Call 'product_code')) @((Reply '{"ProductCode":"059Q9D7"}'))
Add-NcsdSession 'time-limit-of-writes-only' @([ordered]@{ call = 'set_transfer_timeouts'; read_ms = -1; write_ms = 500 }, (Call 'product_code')) @((Reply '{"ProductCode":"059Q9D7"}'))
Add-NcsdSession 'time-limit-of-zero' @([ordered]@{ call = 'set_transfer_timeouts'; read_ms = 0; write_ms = 0 }, (Call 'product_code'))
Add-NcsdSession 'reset-of-the-pipes' @((Call 'product_code'), (Call 'reset_pipes'), (Call 'product_code')) @($null, (Reply '{"ProductCode":"059Q9D7"}' 1))
Add-NcsdSession 'reset-of-four-pipes' @((Call 'reset_pipes'), (Call 'product_code')) @((Reply '{"ProductCode":"059Q9D7"}')) -Pipes ([byte[]](0x81, 0x01, 0x82, 0x02))
