<#
.SYNOPSIS
    Records how the original reads and edits registry hives, above all the
    boot configuration data (BCD) of real phones. The tests of the
    wpi-reghive crate compare the port against this.

.DESCRIPTION
    No phone is involved. The original edits the BCD with the DiscUtils
    library (DiscUtils.Registry and DiscUtils.BootConfig); this script calls
    the same library, and runs the statements of the unlock and relock flows
    exactly as the original has them.

    A second opinion comes from offreg.dll, the offline registry library of
    Windows: it reads and writes hive files in user mode, without touching the
    registry of this PC and without elevation. Where DiscUtils and Windows
    differ (names outside Latin-1, values of more than 16344 bytes), a record
    says so and the port follows Windows.

    The hives come from the EFIESP partitions that oracle.ps1 recorded
    (<Out>\*.fat.json), from DiscUtils and from offreg.dll. Nothing is written
    outside <Out>.

    Records, in <Out>\usb\wpi-reghive:

        tree-*     a hive and its keys and values as DiscUtils and Windows read it
        bcd-*      the objects and elements of a BCD store as DiscUtils.BootConfig reads it
        edit-*     a hive, a list of edits, and the result of DiscUtils and of Windows
        damaged-*  a damaged hive and what DiscUtils and Windows make of it
        upcase     the table that Windows compares key names with

.PARAMETER Assembly
    Path of a built WPinternals.dll. The DiscUtils libraries next to it are used.

.PARAMETER Out
    The oracle folder, as given to oracle.ps1.

.PARAMETER LibraryOnly
    Defines the functions and loads the libraries, and records nothing.
    verify-reghive.ps1 uses this.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle'),
    [switch]$LibraryOnly
)

. (Join-Path $PSScriptRoot '..\usb-common.ps1')

$Assembly = [IO.Path]::GetFullPath($Assembly)
$Out = [IO.Path]::GetFullPath($Out)
$binaries = Split-Path $Assembly -Parent

# ---------------------------------------------------------------------------
# The libraries
# ---------------------------------------------------------------------------

$discUtils = @{}
foreach ($library in 'DiscUtils.Streams', 'DiscUtils.Core', 'DiscUtils.Core.WPI', 'DiscUtils.Fat.WPI', 'DiscUtils.Registry', 'DiscUtils.BootConfig') {
    $discUtils[$library] = [Reflection.Assembly]::LoadFrom((Join-Path $binaries "$library.dll"))
}
$RegistryHiveType = $discUtils['DiscUtils.Registry'].GetType('DiscUtils.Registry.RegistryHive', $true)
$RegistryKeyType = $discUtils['DiscUtils.Registry'].GetType('DiscUtils.Registry.RegistryKey', $true)
$RegistryValueTypeType = $discUtils['DiscUtils.Registry'].GetType('DiscUtils.Registry.RegistryValueType', $true)
$BcdStoreType = $discUtils['DiscUtils.BootConfig'].GetType('DiscUtils.BootConfig.Store', $true)
$BcdObjectType = $discUtils['DiscUtils.BootConfig'].GetType('DiscUtils.BootConfig.BcdObject', $true)
$BcdElementType = $discUtils['DiscUtils.BootConfig'].GetType('DiscUtils.BootConfig.Element', $true)
$FatFileSystemType = $discUtils['DiscUtils.Fat.WPI'].GetType('DiscUtils.Fat.FatFileSystem', $true)

$nonPublic = [Reflection.BindingFlags]'Instance,NonPublic'
$KeyValuesProperty = $RegistryKeyType.GetProperty('Values', $nonPublic)
$KeyGetRegistryValue = $RegistryKeyType.GetMethod('GetRegistryValue', $nonPublic)
$KeyAddRegistryValue = $RegistryKeyType.GetMethod('AddRegistryValue', $nonPublic)
$ObjectTypeField = $BcdObjectType.GetField('_type', $nonPublic)
$ElementIdentifierField = $BcdElementType.GetField('_identifier', $nonPublic)
foreach ($member in $KeyValuesProperty, $KeyGetRegistryValue, $KeyAddRegistryValue, $ObjectTypeField, $ElementIdentifierField) {
    if (-not $member) { throw 'DiscUtils is not the version this script was written for: a private member is gone' }
}

# The BCD statements of the original, copied from LumiaPatchEFIESP (unlock) and
# LumiaRelockUEFI (relock) in LumiaUnlockBootloaderViewModel.cs. CommandLine.cs
# has the same statements five more times. They are compiled against the same
# DiscUtils libraries, so that they run as they do in the original. (The
# warning that is ignored says that DiscUtils was built for an older .NET.)
Add-Type -IgnoreWarnings -WarningAction Ignore -ReferencedAssemblies @(
    (Join-Path $binaries 'DiscUtils.Registry.dll'), (Join-Path $binaries 'DiscUtils.BootConfig.dll'),
    (Join-Path $binaries 'DiscUtils.Core.dll'), (Join-Path $binaries 'DiscUtils.Streams.dll'),
    'System.Runtime', 'System.Collections', 'System.Threading', 'System.Threading.Thread', 'System.Memory', 'netstandard',
    'Microsoft.Win32.Registry', 'System.Security.AccessControl'
) -TypeDefinition @'
using System;
using System.IO;
using System.Threading;

public static class OriginalBcd
{
    public static void Unlock(DiscUtils.Registry.RegistryHive BCDHive)
    {
        DiscUtils.BootConfig.Store BCDStore = new(BCDHive.Root);
        DiscUtils.BootConfig.BcdObject MobileStartupObject = BCDStore.GetObject(new Guid("{01de5a27-8705-40db-bad6-96fa5187d4a6}"));
        DiscUtils.BootConfig.Element NoCodeIntegrityElement = MobileStartupObject.GetElement(0x16000048);
        if (NoCodeIntegrityElement != null)
        {
            NoCodeIntegrityElement.Value = DiscUtils.BootConfig.ElementValue.ForBoolean(true);
        }
        else
        {
            MobileStartupObject.AddElement(0x16000048, DiscUtils.BootConfig.ElementValue.ForBoolean(true));
        }

        DiscUtils.BootConfig.BcdObject WinLoadObject = BCDStore.GetObject(new Guid("{7619dcc9-fafe-11d9-b411-000476eba25f}"));
        NoCodeIntegrityElement = WinLoadObject.GetElement(0x16000048);
        if (NoCodeIntegrityElement != null)
        {
            NoCodeIntegrityElement.Value = DiscUtils.BootConfig.ElementValue.ForBoolean(true);
        }
        else
        {
            WinLoadObject.AddElement(0x16000048, DiscUtils.BootConfig.ElementValue.ForBoolean(true));
        }
    }

    public static void Relock(DiscUtils.Registry.RegistryHive BCDHive)
    {
        DiscUtils.BootConfig.Store BCDStore = new(BCDHive.Root);
        DiscUtils.BootConfig.BcdObject MobileStartupObject = BCDStore.GetObject(new Guid("{01de5a27-8705-40db-bad6-96fa5187d4a6}"));
        DiscUtils.BootConfig.Element NoCodeIntegrityElement = MobileStartupObject.GetElement(0x16000048);
        if (NoCodeIntegrityElement != null)
        {
            MobileStartupObject.RemoveElement(0x16000048);
        }

        DiscUtils.BootConfig.BcdObject WinLoadObject = BCDStore.GetObject(new Guid("{7619dcc9-fafe-11d9-b411-000476eba25f}"));
        NoCodeIntegrityElement = WinLoadObject.GetElement(0x16000048);
        if (NoCodeIntegrityElement != null)
        {
            WinLoadObject.RemoveElement(0x16000048);
        }
    }
}

// Opens a hive that may be damaged and reads all of it, on a thread of its
// own: DiscUtils does not return from some damaged hives.
public static class DiscUtilsProbe
{
    static void Walk(DiscUtils.Registry.RegistryKey key, int depth, ref int keys, ref int values)
    {
        if (depth > 64) throw new InvalidOperationException("keys are nested deeper than 64 levels");
        keys++;
        foreach (string name in key.GetValueNames())
        {
            key.GetValueType(name);
            key.GetValue(name, null, Microsoft.Win32.RegistryValueOptions.DoNotExpandEnvironmentNames);
            values++;
        }
        foreach (DiscUtils.Registry.RegistryKey sub in key.SubKeys) Walk(sub, depth + 1, ref keys, ref values);
    }

    // Returns { stage, type, message, keys, values }; stage is "none" when all went well.
    public static string[] Read(byte[] bytes, int timeoutMilliseconds)
    {
        string[] result = { "hang", null, null, "0", "0" };
        Thread thread = new Thread(() =>
        {
            string stage = "open";
            int keys = 0, values = 0;
            try
            {
                using DiscUtils.Registry.RegistryHive hive = new(new MemoryStream(bytes, false));
                stage = "walk";
                Walk(hive.Root, 0, ref keys, ref values);
                lock (result) { result[0] = "none"; result[3] = keys.ToString(); result[4] = values.ToString(); }
            }
            catch (Exception e)
            {
                lock (result) { result[0] = stage; result[1] = e.GetType().FullName; result[2] = e.Message; }
            }
        }, 16 * 1024 * 1024);
        thread.IsBackground = true;
        thread.Start();
        thread.Join(timeoutMilliseconds);
        lock (result) { return (string[])result.Clone(); }
    }
}
'@

# offreg.dll, the offline registry library of Windows, and the function of
# ntdll.dll that the registry upper-cases key names with.
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class OffReg
{
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint ORCreateHive(out IntPtr key);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint OROpenHive(string path, out IntPtr key);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint ORCloseHive(IntPtr key);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint ORSaveHive(IntPtr key, string path, uint major, uint minor);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint OROpenKey(IntPtr key, string subkey, out IntPtr result);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint ORCloseKey(IntPtr key);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint ORCreateKey(IntPtr key, string subkey, string cls, uint options, IntPtr security, out IntPtr result, out uint disposition);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint ORDeleteKey(IntPtr key, string subkey);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint ORDeleteValue(IntPtr key, string name);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint ORSetValue(IntPtr key, string name, uint type, byte[] data, uint len);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint OREnumKey(IntPtr key, uint index, StringBuilder name, ref uint nameLen, StringBuilder cls, ref uint clsLen, out long lastWrite);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint OREnumValue(IntPtr key, uint index, StringBuilder name, ref uint nameLen, out uint type, byte[] data, ref uint dataLen);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint ORQueryInfoKey(IntPtr key, StringBuilder cls, ref uint clsLen, out uint subKeys, out uint maxSubKeyLen, out uint maxClassLen, out uint values, out uint maxValueNameLen, out uint maxValueLen, out uint securityLen, out long lastWrite);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] static extern uint ORGetVersion(out uint major, out uint minor);
    [DllImport("ntdll.dll")] static extern ushort RtlUpcaseUnicodeChar(ushort source);

    const uint FileNotFound = 2, MoreData = 234;

    static void Check(uint error, string what) { if (error != 0) throw new InvalidOperationException(what + " failed with error " + error); }

    public static string Version() { uint a, b; ORGetVersion(out a, out b); return a + "." + b; }
    public static IntPtr Create() { IntPtr h; Check(ORCreateHive(out h), "ORCreateHive"); return h; }
    public static IntPtr Open(string path) { IntPtr h; Check(OROpenHive(path, out h), "OROpenHive"); return h; }
    // The error code of opening a hive file; the handle is zero unless it is 0.
    public static uint TryOpen(string path, out IntPtr hive) { return OROpenHive(path, out hive); }
    public static void Close(IntPtr hive) { Check(ORCloseHive(hive), "ORCloseHive"); }
    public static void Save(IntPtr hive, string path, uint major, uint minor) { Check(ORSaveHive(hive, path, major, minor), "ORSaveHive"); }

    static IntPtr OpenKey(IntPtr key, string path)
    {
        if (path.Length == 0) return key;
        IntPtr h; Check(OROpenKey(key, path, out h), "OROpenKey " + path); return h;
    }

    public static bool KeyExists(IntPtr root, string path)
    {
        IntPtr h; uint error = OROpenKey(root, path, out h);
        if (error == 0) { ORCloseKey(h); return true; }
        if (error == FileNotFound) return false;
        Check(error, "OROpenKey " + path); return false;
    }

    // Creates every key of the path that does not exist yet.
    public static void CreateKey(IntPtr root, string path, string cls)
    {
        IntPtr current = root;
        string[] names = path.Split('\\');
        for (int i = 0; i < names.Length; i++)
        {
            IntPtr next; uint disposition;
            uint error = ORCreateKey(current, names[i], i == names.Length - 1 ? cls : null, 0, IntPtr.Zero, out next, out disposition);
            if (current != root) ORCloseKey(current);
            Check(error, "ORCreateKey " + names[i]);
            current = next;
        }
        if (current != root) ORCloseKey(current);
    }

    static List<string> SubKeyNames(IntPtr key)
    {
        var names = new List<string>();
        for (uint i = 0; ; i++)
        {
            var name = new StringBuilder(512); uint nameLen = 512; long time;
            uint clsLen = 0;
            uint error = OREnumKey(key, i, name, ref nameLen, null, ref clsLen, out time);
            if (error == 259) break;
            Check(error, "OREnumKey");
            names.Add(name.ToString(0, (int)nameLen));
        }
        return names;
    }

    static void DeleteBelow(IntPtr parent, string name)
    {
        IntPtr key = OpenKey(parent, name);
        try { foreach (string child in SubKeyNames(key)) DeleteBelow(key, child); }
        finally { ORCloseKey(key); }
        Check(ORDeleteKey(parent, name), "ORDeleteKey " + name);
    }

    // Deletes a key with everything below it. A key that does not exist is left alone.
    public static void DeleteTree(IntPtr root, string path)
    {
        if (!KeyExists(root, path)) return;
        int cut = path.LastIndexOf('\\');
        IntPtr parent = cut < 0 ? root : OpenKey(root, path.Substring(0, cut));
        try { DeleteBelow(parent, path.Substring(cut + 1)); }
        finally { if (parent != root) ORCloseKey(parent); }
    }

    public static void SetValue(IntPtr root, string path, string name, uint type, byte[] data)
    {
        IntPtr h = OpenKey(root, path);
        try { Check(ORSetValue(h, name, type, data, (uint)data.Length), "ORSetValue " + name); }
        finally { if (h != root) ORCloseKey(h); }
    }

    // Deletes a value. A value that does not exist is left alone.
    public static void DeleteValue(IntPtr root, string path, string name)
    {
        IntPtr h = OpenKey(root, path);
        try
        {
            uint error = ORDeleteValue(h, name);
            if (error != FileNotFound) Check(error, "ORDeleteValue " + name);
        }
        finally { if (h != root) ORCloseKey(h); }
    }

    public sealed class Val { public string Name; public uint Type; public byte[] Data; }
    public sealed class Node
    {
        public string Path; public string Class;
        public uint MaxSubKeyLen, MaxClassLen, MaxValueNameLen, MaxValueLen;
        public List<Val> Values = new List<Val>();
    }

    // Every key in depth-first order, sub-keys and values in the order the library lists them.
    public static List<Node> Dump(IntPtr root)
    {
        var result = new List<Node>();
        Walk(root, "", 0, result);
        return result;
    }

    static void Walk(IntPtr key, string path, int depth, List<Node> result)
    {
        if (depth > 64) throw new InvalidOperationException("keys are nested deeper than 64 levels");
        var node = new Node { Path = path };
        var cls = new StringBuilder(1024); uint clsLen = 1024;
        uint subKeys, values, securityLen; long lastWrite;
        Check(ORQueryInfoKey(key, cls, ref clsLen, out subKeys, out node.MaxSubKeyLen, out node.MaxClassLen, out values, out node.MaxValueNameLen, out node.MaxValueLen, out securityLen, out lastWrite), "ORQueryInfoKey");
        node.Class = clsLen == 0 ? null : cls.ToString(0, (int)clsLen);
        for (uint i = 0; i < values; i++)
        {
            var name = new StringBuilder(16384); uint nameLen = 16384; uint type; uint dataLen = 0;
            uint error = OREnumValue(key, i, name, ref nameLen, out type, null, ref dataLen);
            if (error != 0 && error != MoreData) Check(error, "OREnumValue");
            var data = new byte[dataLen]; nameLen = 16384;
            Check(OREnumValue(key, i, name, ref nameLen, out type, data, ref dataLen), "OREnumValue");
            node.Values.Add(new Val { Name = name.ToString(0, (int)nameLen), Type = type, Data = data });
        }
        result.Add(node);
        foreach (string name in SubKeyNames(key))
        {
            IntPtr child = OpenKey(key, name);
            try { Walk(child, path.Length == 0 ? name : path + "\\" + name, depth + 1, result); }
            finally { ORCloseKey(child); }
        }
    }

    // The upper case of every UTF-16 code unit, two bytes each, as the kernel
    // and with it the registry compute it.
    public static byte[] UpcaseTable()
    {
        var table = new byte[0x20000];
        for (int unit = 0; unit < 0x10000; unit++)
        {
            ushort upper = RtlUpcaseUnicodeChar((ushort)unit);
            table[unit * 2] = (byte)upper; table[unit * 2 + 1] = (byte)(upper >> 8);
        }
        return table;
    }
}
'@

$MobileStartupObject = '{01de5a27-8705-40db-bad6-96fa5187d4a6}'
$WinLoadObject = '{7619dcc9-fafe-11d9-b411-000476eba25f}'
$NoIntegrityChecksKey = '16000048'

# ---------------------------------------------------------------------------
# Trees
# ---------------------------------------------------------------------------

# The bits of a signed number as an unsigned one, and back.
function ConvertTo-UInt32([int]$Value) { [BitConverter]::ToUInt32([BitConverter]::GetBytes($Value), 0) }
function ConvertTo-Int32([uint32]$Value) { [BitConverter]::ToInt32([BitConverter]::GetBytes($Value), 0) }

# One value as the records hold it: short data in full, long data as a hash.
function ConvertTo-TreeValue([string]$Name, [uint32]$Type, [byte[]]$Data) {
    if ($null -eq $Data) { $Data = [byte[]]::new(0) }
    $value = [ordered]@{ name = $Name; type = $Type; len = $Data.Length }
    if ($Data.Length -le 64) { $value.hex = ConvertTo-Hex $Data } else { $value.sha256 = Get-Sha256 $Data }
    $value
}

function New-DiscUtilsHive([IO.Stream]$Stream) {
    [Activator]::CreateInstance($RegistryHiveType, [object[]]@($Stream))
}

# Every key of a hive as DiscUtils reads it, in depth-first order: sub-keys
# and values in the order in which the library lists them.
function Get-DiscUtilsTree($Root) {
    $tree = [Collections.Generic.List[object]]::new()
    $pending = [Collections.Generic.Stack[object]]::new()
    $pending.Push(@($Root, '', 0))
    while ($pending.Count) {
        $key, $path, $depth = $pending.Pop()
        if ($depth -gt 64) { throw 'keys are nested deeper than 64 levels' }
        $values = @(foreach ($value in $KeyValuesProperty.GetValue($key)) {
                ConvertTo-TreeValue $value.Name (ConvertTo-UInt32 ([int]$value.DataType)) $value.GetData()
            })
        $tree.Add([ordered]@{ path = $path; class = $key.ClassName; values = $values })

        # The names come from the list of the key and not from RegistryKey.Name,
        # which walks up to a root key that it does not recognise in a BCD.
        $names = @($key.GetSubKeyNames())
        $subKeys = @($key.SubKeys)
        if ($names.Count -ne $subKeys.Count) { throw 'DiscUtils lists another number of names than of sub-keys' }
        for ($i = $names.Count - 1; $i -ge 0; $i--) {
            $subPath = if ($path) { "$path\$($names[$i])" } else { [string]$names[$i] }
            $pending.Push(@($subKeys[$i], $subPath, ($depth + 1)))
        }
    }
    , $tree.ToArray()
}

function Get-OffRegTree([IntPtr]$Hive) {
    , @(foreach ($node in [OffReg]::Dump($Hive)) {
            [ordered]@{
                path   = $node.Path
                class  = $node.Class
                values = @(foreach ($value in $node.Values) { ConvertTo-TreeValue $value.Name $value.Type $value.Data })
            }
        })
}

# What Windows records about the longest names and values of every key, in
# characters and bytes, in the order of Get-OffRegTree.
function Get-OffRegInfo([IntPtr]$Hive) {
    , @(foreach ($node in [OffReg]::Dump($Hive)) {
            [ordered]@{
                path               = $node.Path
                max_subkey_len     = $node.MaxSubKeyLen
                max_class_len      = $node.MaxClassLen
                max_value_name_len = $node.MaxValueNameLen
                max_value_len      = $node.MaxValueLen
            }
        })
}

# A tree in a form that does not depend on the order of the values of a key:
# DiscUtils keeps them sorted by name, Windows in the order of their creation.
function Get-TreeText($Tree) {
    $lines = foreach ($key in $Tree) {
        $values = @($key.values | ForEach-Object { '{0}|{1}|{2}|{3}' -f $_.name, $_.type, $_.len, ($_.Contains('hex') ? $_.hex : $_.sha256) })
        [Array]::Sort($values, [StringComparer]::Ordinal)
        '[{0}] class={1} {2}' -f $key.path, $key.class, ($values -join ' ; ')
    }
    $lines -join "`n"
}

# The bytes of a hive as the records hold them: always as a file of its own.
function ConvertTo-HiveReference([byte[]]$Bytes) {
    [ordered]@{ len = $Bytes.Length; sha256 = Get-Sha256 $Bytes; blob = Save-Blob $Bytes }
}

# ---------------------------------------------------------------------------
# Edits
# ---------------------------------------------------------------------------

function New-CreateKey([string]$Path) { [ordered]@{ op = 'create_key'; path = $Path } }
function New-DeleteKey([string]$Path) { [ordered]@{ op = 'delete_key'; path = $Path } }
function New-SetValue([string]$Path, [string]$Name, [uint32]$Type, [string]$Hex) {
    [ordered]@{ op = 'set_value'; path = $Path; name = $Name; type = $Type; hex = $Hex }
}
# A value whose byte i is (i * 7 + seed) mod 256.
function New-SetPattern([string]$Path, [string]$Name, [uint32]$Type, [int]$Length, [int]$Seed) {
    [ordered]@{ op = 'set_value'; path = $Path; name = $Name; type = $Type; pattern = [ordered]@{ len = $Length; seed = $Seed } }
}
function New-SetText([string]$Path, [string]$Name, [string]$Text) {
    New-SetValue $Path $Name 1 (ConvertTo-Hex ([Text.Encoding]::Unicode.GetBytes("$Text`0")))
}
function New-DeleteValue([string]$Path, [string]$Name) { [ordered]@{ op = 'delete_value'; path = $Path; name = $Name } }
$Check = [ordered]@{ op = 'check' }
$Reload = [ordered]@{ op = 'reload' }
$Unlock = [ordered]@{ op = 'bcd_unlock' }
$Relock = [ordered]@{ op = 'bcd_relock' }

function Get-OpData($Op) {
    if ($Op.Contains('pattern')) {
        $data = [byte[]]::new([int]$Op.pattern.len)
        for ($i = 0; $i -lt $data.Length; $i++) { $data[$i] = ($i * 7 + [int]$Op.pattern.seed) -band 0xFF }
        return , $data
    }
    if ($Op.hex.Length -eq 0) { return , [byte[]]::new(0) }
    ConvertFrom-Hex $Op.hex
}

# Sets a value to these bytes with this type. RegistryKey.SetValue does the
# same after it has turned an object into bytes, which only some types allow.
function Set-DiscUtilsValue($Key, [string]$Name, [uint32]$Type, [byte[]]$Data) {
    $value = $KeyGetRegistryValue.Invoke($Key, [object[]]@($Name))
    if ($null -eq $value) { $value = $KeyAddRegistryValue.Invoke($Key, [object[]]@($Name)) }
    $value.SetData($Data, 0, $Data.Length, [Enum]::ToObject($RegistryValueTypeType, (ConvertTo-Int32 $Type)))
}

function Invoke-DiscUtilsOp($Hive, $Op) {
    $root = $Hive.Root
    switch ($Op.op) {
        'create_key' { [void]$root.CreateSubKey([string]$Op.path) }
        'delete_key' { $root.DeleteSubKeyTree([string]$Op.path) }
        'set_value' {
            $key = $root.OpenSubKey([string]$Op.path)
            if ($null -eq $key) { throw "The scenario sets a value of a key that does not exist: $($Op.path)" }
            Set-DiscUtilsValue $key $Op.name $Op.type (Get-OpData $Op)
        }
        'delete_value' {
            $key = $root.OpenSubKey([string]$Op.path)
            if ($null -eq $key) { throw "The scenario deletes a value of a key that does not exist: $($Op.path)" }
            $key.DeleteValue([string]$Op.name, $false)
        }
        'bcd_unlock' { [OriginalBcd]::Unlock($Hive) }
        'bcd_relock' { [OriginalBcd]::Relock($Hive) }
        default { throw "Unknown edit $($Op.op)" }
    }
}

# The same edits through the registry library of Windows. It knows nothing of
# boot configuration data, so the two BCD edits are spelled out as the keys
# and values that DiscUtils.BootConfig writes.
function Invoke-OffRegOp([IntPtr]$Hive, $Op) {
    switch ($Op.op) {
        'create_key' { [OffReg]::CreateKey($Hive, [string]$Op.path, $null) }
        'delete_key' { [OffReg]::DeleteTree($Hive, [string]$Op.path) }
        'set_value' { [OffReg]::SetValue($Hive, [string]$Op.path, [string]$Op.name, [uint32]$Op.type, (Get-OpData $Op)) }
        'delete_value' { [OffReg]::DeleteValue($Hive, [string]$Op.path, [string]$Op.name) }
        'bcd_unlock' {
            foreach ($object in $MobileStartupObject, $WinLoadObject) {
                if (-not [OffReg]::KeyExists($Hive, "Objects\$object\Description")) { throw "No object $object" }
            }
            foreach ($object in $MobileStartupObject, $WinLoadObject) {
                $path = "Objects\$object\Elements\$NoIntegrityChecksKey"
                [OffReg]::CreateKey($Hive, $path, $null)
                [OffReg]::SetValue($Hive, $path, 'Element', 3, [byte[]](1))
            }
        }
        'bcd_relock' {
            foreach ($object in $MobileStartupObject, $WinLoadObject) {
                if (-not [OffReg]::KeyExists($Hive, "Objects\$object\Description")) { throw "No object $object" }
            }
            foreach ($object in $MobileStartupObject, $WinLoadObject) {
                [OffReg]::DeleteTree($Hive, "Objects\$object\Elements\$NoIntegrityChecksKey")
            }
        }
        default { throw "Unknown edit $($Op.op)" }
    }
}

function Get-RecordedError($ErrorRecord) {
    $exception = Get-RootException $ErrorRecord
    [ordered]@{ type = $exception.GetType().FullName; message = $exception.Message }
}

# Lets DiscUtils apply the edits to a copy of a hive.
function Invoke-DiscUtilsEdits([byte[]]$Hive, [object[]]$Ops) {
    $stream = [IO.MemoryStream]::new()
    $stream.Write($Hive, 0, $Hive.Length)
    $result = [ordered]@{ ok = $true; failed_op = $null; error = $null }
    $checks = [Collections.Generic.List[object]]::new()
    $registry = New-DiscUtilsHive $stream
    try {
        for ($i = 0; $i -lt $Ops.Count; $i++) {
            try {
                switch ($Ops[$i].op) {
                    'check' { $checks.Add((Get-DiscUtilsTree $registry.Root)) }
                    'reload' { $registry.Dispose(); $registry = New-DiscUtilsHive $stream }
                    default { Invoke-DiscUtilsOp $registry $Ops[$i] }
                }
            } catch {
                $result.ok = $false
                $result.failed_op = $i
                $result.error = Get-RecordedError $_
                break
            }
        }
    } finally {
        $registry.Dispose()
    }
    $bytes = $stream.ToArray()
    $result.checks = $checks.ToArray()
    # What a fresh reader finds in the file, whether the edits went through or not.
    $reader = New-DiscUtilsHive ([IO.MemoryStream]::new($bytes, $false))
    try { $result.tree = Get-DiscUtilsTree $reader.Root } finally { $reader.Dispose() }
    $result.hive = ConvertTo-HiveReference $bytes
    $result
}

$workCounter = 0
function New-WorkFile {
    $script:workCounter++
    Join-Path $WorkDir ('hive-{0}.tmp' -f $script:workCounter)
}

# Saves a hive of the Windows library in the format of the system named:
# Windows 2000 (5.0) gets format 1.3, anything from Windows XP on 1.5.
function Save-OffRegHive([IntPtr]$Hive, [int]$Minor) {
    $path = New-WorkFile
    if ($Minor -le 3) { [OffReg]::Save($Hive, $path, 5, 0) } else { [OffReg]::Save($Hive, $path, 10, 0) }
    $path
}

function Open-OffRegBytes([byte[]]$Bytes) {
    $path = New-WorkFile
    [IO.File]::WriteAllBytes($path, $Bytes)
    [OffReg]::Open($path)
}

# Lets the registry library of Windows apply the edits to a hive.
function Invoke-OffRegEdits([byte[]]$Hive, [int]$Minor, [object[]]$Ops) {
    $result = [ordered]@{ ok = $true; failed_op = $null; error = $null }
    $checks = [Collections.Generic.List[object]]::new()
    $handle = Open-OffRegBytes $Hive
    try {
        for ($i = 0; $i -lt $Ops.Count; $i++) {
            try {
                switch ($Ops[$i].op) {
                    'check' { $checks.Add((Get-OffRegTree $handle)) }
                    'reload' {
                        $path = Save-OffRegHive $handle $Minor
                        [OffReg]::Close($handle)
                        $handle = [OffReg]::Open($path)
                    }
                    default { Invoke-OffRegOp $handle $Ops[$i] }
                }
            } catch {
                $result.ok = $false
                $result.failed_op = $i
                $result.error = Get-RecordedError $_
                break
            }
        }
        $result.checks = $checks.ToArray()
        # The lengths as Windows keeps them while it edits, before the hive is
        # written out anew.
        $result.info = Get-OffRegInfo $handle
        $path = Save-OffRegHive $handle $Minor
    } finally {
        [OffReg]::Close($handle)
    }
    $bytes = [IO.File]::ReadAllBytes($path)
    $reader = [OffReg]::Open($path)
    try { $result.tree = Get-OffRegTree $reader } finally { [OffReg]::Close($reader) }
    $result.hive = ConvertTo-HiveReference $bytes
    $result
}

if ($LibraryOnly) { return }

# ---------------------------------------------------------------------------
# Recording
# ---------------------------------------------------------------------------

Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'wpi-reghive'

$WorkDir = Join-Path $Out 'sandbox\wpi-reghive'
Remove-Item -LiteralPath $WorkDir -Recurse -Force -ErrorAction Ignore
[void](New-Item -ItemType Directory -Force -Path $WorkDir)

Write-Host "  offreg.dll $([OffReg]::Version())"

function Get-HiveMinor([byte[]]$Bytes) { [int][BitConverter]::ToUInt32($Bytes, 0x18) }

# How DiscUtils and Windows read a hive.
function Get-Readings([byte[]]$Bytes) {
    $discutils = Invoke-Recorded {
        $reader = New-DiscUtilsHive ([IO.MemoryStream]::new($Bytes, $false))
        try { Get-DiscUtilsTree $reader.Root } finally { $reader.Dispose() }
    }
    $path = New-WorkFile
    [IO.File]::WriteAllBytes($path, $Bytes)
    $handle = [IntPtr]::Zero
    $code = [OffReg]::TryOpen($path, [ref]$handle)
    $offreg = [ordered]@{ code = $code; tree = $null; info = $null }
    if ($code -eq 0) {
        try {
            $offreg.tree = Get-OffRegTree $handle
            $offreg.info = Get-OffRegInfo $handle
        } finally { [OffReg]::Close($handle) }
    }
    [ordered]@{
        discutils = [ordered]@{ ok = $discutils.ok; error = $discutils.error; tree = $discutils.value }
        offreg    = $offreg
        agree     = $discutils.ok -and $code -eq 0 -and (Get-TreeText $discutils.value) -ceq (Get-TreeText $offreg.tree)
    }
}

$bases = [ordered]@{}

function Add-Base([string]$Name, [byte[]]$Bytes, [string]$Origin, [string]$Note) {
    $readings = Get-Readings $Bytes
    if ($readings.offreg.code -ne 0) { throw "Windows does not open the hive $Name (error $($readings.offreg.code))" }
    $base = [ordered]@{ name = $Name; bytes = $Bytes; minor = Get-HiveMinor $Bytes }
    $bases[$Name] = $base
    Save-OracleRecord -Name "tree-$Name" -Data ([ordered]@{
            kind      = 'tree'
            name      = $Name
            origin    = $Origin
            note      = $Note
            minor     = $base.minor
            hive      = ConvertTo-HiveReference $Bytes
            discutils = $readings.discutils
            offreg    = $readings.offreg
            agree     = $readings.agree
        })
    $base
}

function Read-AllBytes([IO.Stream]$Stream) {
    $bytes = [byte[]]::new($Stream.Length)
    $done = 0
    while ($done -lt $bytes.Length) {
        $read = $Stream.Read($bytes, $done, $bytes.Length - $done)
        if ($read -le 0) { throw 'A file of the FAT image ends early' }
        $done += $read
    }
    , $bytes
}

# --- The BCD of every recorded EFIESP partition ---

$bcdPath = '\efi\Microsoft\Boot\BCD'
$seen = @{}
$fatRecords = @(Get-ChildItem -LiteralPath $Out -Filter '*.fat.json' | Sort-Object Name)
if ($fatRecords.Count -eq 0) { throw "No *.fat.json in $Out. Run oracle.ps1 first: the real BCD stores come from its EFIESP images." }
foreach ($file in $fatRecords) {
    $record = Get-Content -LiteralPath $file.FullName -Raw | ConvertFrom-Json
    $image = [IO.File]::ReadAllBytes((Join-Path $Out $record.blob))
    $fileSystem = [Activator]::CreateInstance($FatFileSystemType, [object[]]@([IO.MemoryStream]::new($image, $false)))
    try {
        $stream = $fileSystem.OpenFile($bcdPath, [IO.FileMode]::Open, [IO.FileAccess]::Read)
        try { $bcd = Read-AllBytes $stream } finally { $stream.Dispose() }
    } finally { $fileSystem.Dispose() }
    $hash = Get-Sha256 $bcd
    if ($seen.ContainsKey($hash)) { continue }
    $name = "bcd-$($seen.Count)"
    $seen[$hash] = $name
    $base = Add-Base $name $bcd "EFIESP of $(Split-Path $record.path -Leaf)" $null
    $base.image = [string]$record.sha256

    # The store as DiscUtils.BootConfig shows it.
    $registry = New-DiscUtilsHive ([IO.MemoryStream]::new($bcd, $false))
    try {
        $store = [Activator]::CreateInstance($BcdStoreType, [object[]]@($registry.Root))
        $objects = @(foreach ($object in $store.Objects) {
                $id = $object.Identity.ToString('B')
                [ordered]@{
                    id       = $id
                    type     = ConvertTo-UInt32 ([int]$ObjectTypeField.GetValue($object))
                    elements = @(foreach ($element in $object.Elements) {
                            $number = [int]$ElementIdentifierField.GetValue($element)
                            $key = $registry.Root.OpenSubKey(('Objects\{0}\Elements\{1:X8}' -f $id, $number))
                            $raw = $KeyGetRegistryValue.Invoke($key, [object[]]@('Element'))
                            $text = Invoke-Recorded { $element.Value.ToString() }
                            $entry = [ordered]@{
                                id         = ConvertTo-UInt32 $number
                                format     = [int]$element.Format
                                text       = $text.value
                                text_error = $text.error
                                value      = $null
                            }
                            if ($null -ne $raw) {
                                $entry.value = ConvertTo-TreeValue 'Element' (ConvertTo-UInt32 ([int]$raw.DataType)) $raw.GetData()
                                $entry.value.hex = ConvertTo-Hex $raw.GetData()
                            }
                            $entry
                        })
                }
            })
        $unlockObjects = [ordered]@{}
        foreach ($id in $MobileStartupObject, $WinLoadObject) { $unlockObjects[$id] = $null -ne $store.GetObject([Guid]$id) }
    } finally { $registry.Dispose() }
    Save-OracleRecord -Name $name -Data ([ordered]@{
            kind           = 'bcd'
            name           = $name
            image_sha256   = [string]$record.sha256
            hive           = ConvertTo-HiveReference $bcd
            objects        = $objects
            unlock_objects = $unlockObjects
        })
}

# --- Hives made by the two libraries ---

$stream = [IO.MemoryStream]::new()
$created = $RegistryHiveType.GetMethod('Create', [type[]]@([IO.Stream])).Invoke($null, [object[]]@($stream))
$created.Dispose()
[void](Add-Base 'discutils-empty' $stream.ToArray() 'RegistryHive.Create of DiscUtils' $null)

foreach ($minor in 3, 5) {
    $handle = [OffReg]::Create()
    $path = Save-OffRegHive $handle $minor
    [OffReg]::Close($handle)
    [void](Add-Base "offreg-empty-1$minor" ([IO.File]::ReadAllBytes($path)) "ORCreateHive of offreg.dll, saved in format 1.$minor" $null)
}

# Many keys under one parent, values of all sizes around the limit where
# Windows starts to cut them into pieces, names in three alphabets, a class name.
foreach ($minor in 3, 5) {
    $handle = [OffReg]::Create()
    [OffReg]::CreateKey($handle, 'Many', $null)
    for ($i = 0; $i -lt 2300; $i++) { [OffReg]::CreateKey($handle, ('Many\k{0:D5}' -f (($i * 7919) % 2300)), $null) }
    [OffReg]::CreateKey($handle, 'Classy', 'TheClass')
    foreach ($name in 'Žluťoučký', 'Ärger', 'ärgerlich', 'Zebra', 'zeal', '日本', 'µ', 'ÿ', 'Ÿ-not-the-same', 'straße', 'İstanbul', 'ıslak', 'Ωmega', 'ωmega2') {
        [OffReg]::CreateKey($handle, "Names\$name", $null)
    }
    foreach ($size in 0, 1, 4, 5, 16, 3000, 16344, 16345, 20000, 32688, 32689, 40000) {
        $data = [byte[]]::new($size)
        for ($j = 0; $j -lt $size; $j++) { $data[$j] = ($j * 7 + $size) -band 0xFF }
        [OffReg]::SetValue($handle, 'Classy', "size$size", 3, $data)
    }
    [OffReg]::SetValue($handle, 'Classy', '', 1, [Text.Encoding]::Unicode.GetBytes("default`0"))
    [OffReg]::SetValue($handle, 'Classy', 'Ünï', 4, [byte[]](1, 2, 3, 4))
    [OffReg]::SetValue($handle, 'Classy', '日本語', 11, [byte[]](1, 2, 3, 4, 5, 6, 7, 8))
    $path = Save-OffRegHive $handle $minor
    [OffReg]::Close($handle)
    $note = 'DiscUtils reads every name with one byte per character and does not know values that are stored in pieces, so it disagrees with Windows here.'
    [void](Add-Base "offreg-large-1$minor" ([IO.File]::ReadAllBytes($path)) "offreg.dll, saved in format 1.$minor" $note)
}

# --- Edits ---

# How DiscUtils reads a hive that Windows wrote, and the other way round.
function Get-CrossReading([byte[]]$Bytes, [string]$Reader, $OwnTree) {
    if ($Reader -eq 'discutils') {
        $read = Invoke-Recorded {
            $registry = New-DiscUtilsHive ([IO.MemoryStream]::new($Bytes, $false))
            try { Get-DiscUtilsTree $registry.Root } finally { $registry.Dispose() }
        }
        return [ordered]@{ opens = $read.ok; same = $read.ok -and (Get-TreeText $read.value) -ceq (Get-TreeText $OwnTree) }
    }
    $path = New-WorkFile
    [IO.File]::WriteAllBytes($path, $Bytes)
    $handle = [IntPtr]::Zero
    $code = [OffReg]::TryOpen($path, [ref]$handle)
    $same = $false
    if ($code -eq 0) {
        try { $same = (Get-TreeText (Get-OffRegTree $handle)) -ceq (Get-TreeText $OwnTree) } finally { [OffReg]::Close($handle) }
    }
    [ordered]@{ opens = $code -eq 0; code = $code; same = $same }
}

$scenarios = 0
# Records one list of edits on one hive.
#   -Follow  which of the two the port has to match: 'both' when they arrive at
#            the same keys and values, 'windows' or 'discutils' when they do
#            not, with the reason in -Note. A scenario that is said to end the
#            same for both and does not stops the script.
function Save-EditScenario {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)]$Base,
        [Parameter(Mandatory)][object[]]$Ops,
        [ValidateSet('both', 'windows', 'discutils')][string]$Follow = 'both',
        [string]$Note
    )
    $discutils = Invoke-DiscUtilsEdits $Base.bytes $Ops
    $offreg = Invoke-OffRegEdits $Base.bytes $Base.minor $Ops
    $agree = $discutils.ok -and $offreg.ok -and (Get-TreeText $discutils.tree) -ceq (Get-TreeText $offreg.tree) -and
        $discutils.checks.Count -eq $offreg.checks.Count
    if ($agree) {
        for ($i = 0; $i -lt $discutils.checks.Count; $i++) {
            if ((Get-TreeText $discutils.checks[$i]) -cne (Get-TreeText $offreg.checks[$i])) { $agree = $false }
        }
    }
    if ($Follow -eq 'both' -and -not $agree) { throw "Scenario $Name on $($Base.name): DiscUtils and Windows do not end with the same keys and values" }
    if ($Follow -ne 'both' -and -not $Note) { throw "Scenario $Name needs a note that says why the two differ" }
    $discutils.read_by_windows = Get-CrossReading (Get-Content -AsByteStream -Raw -LiteralPath (Join-Path $Out $discutils.hive.blob)) 'windows' $discutils.tree
    $offreg.read_by_discutils = Get-CrossReading (Get-Content -AsByteStream -Raw -LiteralPath (Join-Path $Out $offreg.hive.blob)) 'discutils' $offreg.tree
    Save-OracleRecord -Name "edit-$($Base.name)-$Name" -Data ([ordered]@{
            kind      = 'edit'
            name      = "$($Base.name)-$Name"
            scenario  = $Name
            base      = [ordered]@{ name = $Base.name; minor = $Base.minor; hive = ConvertTo-HiveReference $Base.bytes }
            ops       = $Ops
            discutils = $discutils
            offreg    = $offreg
            agree     = $agree
            follow    = $Follow
            note      = $Note
        })
    $script:scenarios++
}

$startupElements = "Objects\$MobileStartupObject\Elements"
$loaderElements = "Objects\$WinLoadObject\Elements"
function ConvertTo-TextHex([string]$Text) { ConvertTo-Hex ([Text.Encoding]::Unicode.GetBytes($Text)) }

$stores = @($bases.Values | Where-Object { $_.name -like 'bcd-*' })
foreach ($base in $stores) {
    Save-EditScenario 'unlock' $base @($Unlock)
    Save-EditScenario 'relock' $base @($Relock)
    Save-EditScenario 'unlock-twice' $base @($Unlock, $Check, $Unlock)
    Save-EditScenario 'unlock-relock' $base @($Unlock, $Check, $Relock)
    Save-EditScenario 'unlock-relock-unlock-reloaded' $base @($Unlock, $Reload, $Check, $Relock, $Reload, $Check, $Unlock, $Reload)
    Save-EditScenario 'unlock-over-other-values' $base @(
        (New-CreateKey "$startupElements\$NoIntegrityChecksKey"),
        (New-SetValue "$startupElements\$NoIntegrityChecksKey" 'Element' 3 '00'),
        (New-CreateKey "$loaderElements\$NoIntegrityChecksKey"),
        (New-SetValue "$loaderElements\$NoIntegrityChecksKey" 'Element' 4 '00000000'),
        $Check, $Unlock, $Check, $Relock)
    Save-EditScenario 'unlock-over-empty-element' $base @(
        (New-CreateKey "$startupElements\$NoIntegrityChecksKey"), $Unlock)
    Save-EditScenario 'unlock-without-loader' $base @((New-DeleteKey "Objects\$WinLoadObject"), $Check, $Unlock) -Follow windows `
        -Note 'The original fails with a null reference after it has changed the first object. The port fails and changes nothing, as the spelled-out edit through the Windows library does.'
    Save-EditScenario 'unlock-without-startup-description' $base @((New-DeleteKey "Objects\$MobileStartupObject\Description"), $Unlock) -Follow windows `
        -Note 'DiscUtils takes an object without the key Description as missing, and the original fails with a null reference before it has changed anything.'
    Save-EditScenario 'relock-without-loader' $base @($Unlock, (New-DeleteKey "Objects\$WinLoadObject"), $Check, $Relock) -Follow windows `
        -Note 'The original fails with a null reference after it has changed the first object. The port fails and changes nothing.'
    Save-EditScenario 'elements-of-every-kind' $base @(
        (New-CreateKey "$loaderElements\12000002"), (New-SetText "$loaderElements\12000002" 'Element' '\Windows\System32\boot\winload.efi'),
        (New-CreateKey "$loaderElements\250000C2"), (New-SetValue "$loaderElements\250000C2" 'Element' 3 '0100000000000000'),
        (New-CreateKey "$loaderElements\16000010"), (New-SetValue "$loaderElements\16000010" 'Element' 3 '00'),
        (New-CreateKey "$loaderElements\17000077"), (New-SetValue "$loaderElements\17000077" 'Element' 3 '0100000000000000FFFFFFFFFFFFFFFF'),
        (New-CreateKey "$loaderElements\14000006"),
        (New-SetValue "$loaderElements\14000006" 'Element' 7 (ConvertTo-TextHex "{7ea2e1ac-2e61-4728-aaa3-896d9d0a9f0e}`0{6efb52bf-1766-41db-a6b3-0ee5eff72bd7}`0`0")),
        (New-CreateKey "$loaderElements\23000003"), (New-SetText "$loaderElements\23000003" 'Element' $MobileStartupObject),
        $Check,
        (New-DeleteKey "$loaderElements\12000002"), (New-DeleteKey "$loaderElements\14000006"))
}

# Broad edits on a real store: nested keys, values of every size that all
# three agree on, replacing, deleting.
$mixed = @(
    (New-CreateKey 'Port\Alpha\Beta\Gamma'),
    (New-CreateKey 'Port\alpha\Delta'),
    (New-CreateKey 'Port\Zulu'),
    (New-CreateKey 'Port\Mike'),
    (New-SetText 'Port' '' 'the default value'),
    (New-SetValue 'Port\Alpha' 'Empty' 3 ''),
    (New-SetValue 'Port\Alpha' 'One' 3 '7F'),
    (New-SetValue 'Port\Alpha' 'Four' 3 '01020304'),
    (New-SetValue 'Port\Alpha' 'Five' 3 '0102030405'),
    (New-SetPattern 'Port\Alpha' 'Sixteen' 3 16 1),
    (New-SetPattern 'Port\Alpha' 'ThreeThousand' 3 3000 2),
    (New-SetPattern 'Port\Alpha\Beta' 'Limit' 3 16344 3),
    (New-SetValue 'Port\Alpha\Beta' 'Number' 4 '78563412'),
    (New-SetValue 'Port\Alpha\Beta' 'Wide' 11 '0807060504030201'),
    $Check,
    (New-SetPattern 'Port\Alpha' 'One' 3 3000 4),
    (New-SetValue 'Port\Alpha' 'ThreeThousand' 4 '2A000000'),
    (New-SetText 'Port\Alpha' 'FIVE' ('a text that takes the place of five bytes. ' * 5)),
    (New-DeleteValue 'Port\Alpha' 'four'),
    (New-DeleteValue 'Port\Alpha' 'NoSuchValue'),
    (New-DeleteValue 'Port\Alpha\Beta' 'Limit'),
    $Reload, $Check,
    (New-DeleteKey 'Port\Alpha\Beta'),
    (New-CreateKey 'Port\Alpha\Beta2'),
    (New-DeleteKey 'Port\NoSuchKey'),
    $Unlock, $Check,
    (New-DeleteKey 'Port'),
    $Relock
)
foreach ($base in $stores) { Save-EditScenario 'mixed' $base $mixed }

# Data for a value of a text type: Windows adds a missing end mark to a text of
# an even number of bytes when it is set, so these end with one.
function Get-TypeData([uint32]$Type, [int]$Size, [int]$Seed) {
    if ($Type -in 1, 2, 7 -and $Size -ge 2 -and $Size % 2 -eq 0) {
        $text = -join @(for ($i = 0; $i -lt $Size / 2 - 1; $i++) { [char](0x41 + ($i + $Seed) % 26) })
        return ConvertTo-TextHex "$text`0"
    }
    $data = [byte[]]::new($Size)
    for ($i = 0; $i -lt $Size; $i++) { $data[$i] = ($i * 7 + $Seed) -band 0xFF }
    if ($Size -eq 0) { '' } else { ConvertTo-Hex $data }
}
$allTypes = @(0..11) + @(0x1234, 4294967295)
function Get-TypeOps([int[]]$Sizes) {
    foreach ($type in $allTypes) {
        foreach ($size in $Sizes) { New-SetValue 'Types' ('t{0:X}s{1}' -f $type, $size) $type (Get-TypeData $type $size ([int]($type % 251) + $size)) }
    }
}
$manyNames = @(for ($i = 0; $i -lt 600; $i++) { 'Many\key{0:D4}' -f (($i * 421) % 600) })
$valuesBigNote = 'Both end with the same values, each in its own form. From format 1.4 on Windows cuts a value of more than 16344 bytes into pieces; DiscUtils does not know that form, stores such a value in one cell and reads the list of pieces of Windows as if it were the data. So in a hive of format 1.4 or later neither reads what the other wrote.'
foreach ($base in @($bases.Values | Where-Object { $_.name -like '*-empty*' })) {
    $ownHive = $base.name -eq 'discutils-empty'
    Save-EditScenario 'keys-nested' $base @(
        (New-CreateKey 'One\Two\Three\Four'), (New-CreateKey 'One\Two\Sibling'), (New-CreateKey 'One\Aardvark'),
        (New-CreateKey 'one\two\THREE\five'), (New-CreateKey 'Zero'), (New-CreateKey 'Two'), $Check,
        (New-DeleteKey 'One\Two'), $Check, (New-CreateKey 'One\Two'), (New-DeleteKey 'Zero'), (New-DeleteKey 'One'))
    Save-EditScenario 'keys-order' $base @(
        (New-CreateKey 'b'), (New-CreateKey 'A'), (New-CreateKey 'c'), (New-CreateKey 'B2'), (New-CreateKey 'a_'), (New-CreateKey 'aZ'),
        (New-CreateKey 'a0'), (New-CreateKey 'A'), (New-CreateKey '{7619dcc9-fafe-11d9-b411-000476eba25f}'),
        (New-CreateKey '{01DE5A27-8705-40DB-BAD6-96FA5187D4A6}'), (New-CreateKey '16000048'), (New-CreateKey '1600004A'),
        (New-CreateKey '1600004a0'), (New-CreateKey 'ab'), (New-CreateKey 'a'), (New-CreateKey 'abc'), (New-CreateKey ' space'), (New-CreateKey '~tilde'))
    Save-EditScenario 'keys-many' $base (@($manyNames | ForEach-Object { New-CreateKey $_ }) + @($Check) +
        @(for ($i = 0; $i -lt 600; $i += 3) { New-DeleteKey ('Many\key{0:D4}' -f $i) }) + @($Reload, $Check) +
        @(for ($i = 0; $i -lt 600; $i += 3) { New-CreateKey ('Many\KEY{0:D4}' -f $i) }) + @((New-CreateKey 'Many\key0300\Below')))
    $deleteAll = @{ Follow = 'both' }
    if ($ownHive) {
        $deleteAll = @{
            Follow = 'windows'
            Note   = 'In a hive that RegistryHive.Create made, the security descriptor does not count the root key. When the last other key goes, DiscUtils frees the descriptor that the root key still uses, and the next key it creates fails with a null reference.'
        }
    }
    Save-EditScenario 'keys-many-deleted' $base (@($manyNames | ForEach-Object { New-CreateKey $_ }) +
        @((New-SetValue 'Many\key0001' 'v' 3 '0102030405060708'), (New-DeleteKey 'Many'), (New-CreateKey 'After'))) @deleteAll
    Save-EditScenario 'tree-deleted' $base @(
        (New-CreateKey 'T\A\B\C'), (New-CreateKey 'T\A\D'), (New-CreateKey 'T\E'), (New-SetPattern 'T\A\B\C' 'big' 3 12000 1),
        (New-SetPattern 'T\A' 'small' 3 3 2), (New-SetText 'T\E' '' 'x'), $Check, (New-DeleteKey 'T'), $Check, (New-CreateKey 'After\All')) @deleteAll
    Save-EditScenario 'values-types' $base (@((New-CreateKey 'Types')) + @(Get-TypeOps 4, 5, 16))
    Save-EditScenario 'values-types-short' $base (@((New-CreateKey 'Types')) + @(Get-TypeOps 0, 1, 3)) -Follow windows `
        -Note 'DiscUtils fails with an index error when a value of type REG_DWORD gets fewer than four bytes.'
    Save-EditScenario 'values-text-without-end' $base @(
        (New-CreateKey 'Text'), (New-SetValue 'Text' 'two' 1 '4100'), (New-SetValue 'Text' 'expand' 2 '410042004300'),
        (New-SetValue 'Text' 'list' 7 '4100000042000000430044004500'), (New-SetPattern 'Text' 'long' 1 200 1)) -Follow discutils `
        -Note 'The Windows library adds an end mark to a text of an even number of bytes that has none, as RegSetValueEx does; the hive format does not ask for one. DiscUtils stores the bytes it is given, and so does the port.'
    Save-EditScenario 'values-sizes' $base (@((New-CreateKey 'Sizes')) +
        @(foreach ($size in 0, 1, 2, 3, 4, 5, 8, 16, 100, 3000, 4088, 4089, 12000, 16344) { New-SetPattern 'Sizes' "size$size" 3 $size $size }))
    Save-EditScenario 'values-big' $base (@((New-CreateKey 'Big')) +
        @(foreach ($size in 16345, 20000, 32688, 32689, 100000) { New-SetPattern 'Big' "size$size" 3 $size $size }) +
        @($Check, (New-SetPattern 'Big' 'size20000' 3 5 1), (New-SetPattern 'Big' 'size16345' 3 50000 2), (New-DeleteValue 'Big' 'size100000'))) `
        -Note $valuesBigNote
    Save-EditScenario 'values-replace' $base @(
        (New-CreateKey 'R'), (New-SetValue 'R' 'v' 3 '01'), $Check, (New-SetPattern 'R' 'v' 3 3000 1), $Check, (New-SetValue 'R' 'V' 4 '01000000'), $Check,
        (New-SetPattern 'R' 'v' 3 12000 2), (New-SetPattern 'R' 'v' 3 5 3), $Check, (New-SetValue 'R' 'v' 0 ''), $Check, (New-SetText 'R' 'v' 'seven c'),
        (New-SetText 'R' 'v' 'seven c'), $Check, (New-SetPattern 'R' 'v' 3 16 4), (New-SetPattern 'R' 'v' 3 12 5), (New-SetPattern 'R' 'v' 3 3 6))
    Save-EditScenario 'values-delete' $base @(
        (New-CreateKey 'D'), (New-SetValue 'D' 'c' 3 '03'), (New-SetValue 'D' 'a' 3 '01'), (New-SetPattern 'D' 'e' 3 500 5), (New-SetText 'D' '' 'default'),
        (New-SetValue 'D' 'b' 3 '02'), (New-SetPattern 'D' 'd' 3 9 4), $Check, (New-DeleteValue 'D' 'C'), $Check, (New-DeleteValue 'D' 'e'),
        (New-DeleteValue 'D' 'missing'), $Reload, $Check, (New-DeleteValue 'D' 'a'), (New-DeleteValue 'D' 'b'), (New-DeleteValue 'D' 'd'),
        $Check, (New-SetValue 'D' 'again' 3 '09'))
    Save-EditScenario 'values-delete-default' $base @(
        (New-CreateKey 'D'), (New-SetText 'D' '' 'default'), (New-SetValue 'D' 'named' 3 '01'), (New-DeleteValue 'D' '')) -Follow windows `
        -Note 'DiscUtils does not find the default value of a key when it is asked to delete the value with the empty name, and leaves it.'
    Save-EditScenario 'values-all-deleted' $base @(
        (New-CreateKey 'D'), (New-SetValue 'D' 'a' 3 '01'), (New-SetPattern 'D' 'b' 3 600 1), (New-DeleteValue 'D' 'a'), (New-DeleteValue 'D' 'b'), $Check,
        (New-SetValue 'D' 'c' 3 '03'))
    Save-EditScenario 'names-latin1' $base @(
        (New-CreateKey 'L\Ärger'), (New-CreateKey 'L\ärgerlich'), (New-CreateKey 'L\Zebra'), (New-CreateKey 'L\Über'), (New-CreateKey 'L\ÜBER'),
        (New-CreateKey 'L\éclair'), (New-CreateKey 'L\Eclair'), (New-CreateKey 'L\þorn'), (New-CreateKey 'L\ÞORN'), (New-CreateKey 'L\÷'), (New-CreateKey 'L\×'),
        (New-SetValue 'L' 'Größe' 3 '01'), (New-SetValue 'L' 'GRÖßE' 3 '02'), (New-SetValue 'L' 'ñ' 3 '03'), (New-SetValue 'L' 'Ñ' 3 '04'), $Check,
        (New-DeleteKey 'L\ÄRGER'), (New-DeleteValue 'L' 'größe'))
    Save-EditScenario 'names-latin1-odd' $base @(
        (New-CreateKey 'L\µ'), (New-CreateKey 'L\ÿ'), (New-CreateKey 'L\ß'), (New-CreateKey 'L\z'), (New-CreateKey 'L\a'),
        (New-SetValue 'L' 'ÿ' 3 '01'), (New-SetValue 'L' 'µ' 3 '02')) -Follow windows `
        -Note '.NET maps the micro sign to the Greek letter U+039C, Windows leaves it alone, so DiscUtils sorts that key behind all Latin letters and Windows does not.'
    Save-EditScenario 'names-unicode' $base @(
        (New-CreateKey 'U\Žluťoučký'), (New-CreateKey 'U\日本'), (New-CreateKey 'U\Ωmega'), (New-CreateKey 'U\ωMEGA'), (New-CreateKey 'U\plain'),
        (New-SetValue 'U' '日本語' 3 '01'), (New-SetValue 'U' 'Ž' 3 '02'), (New-SetValue 'U' 'ž' 3 '03')) -Follow windows `
        -Note 'DiscUtils stores every name with one byte per character and loses the upper byte of anything else.'
    Save-EditScenario 'unlock-not-a-store' $base @($Unlock) -Follow windows -Note 'The original fails with a null reference: Store.GetObject finds no object.'
    Save-EditScenario 'relock-not-a-store' $base @($Relock) -Follow windows -Note 'The original fails with a null reference: Store.GetObject finds no object.'
}
Save-EditScenario 'keys-very-many' $bases['offreg-empty-15'] (
    @(for ($i = 0; $i -lt 1300; $i++) { New-CreateKey ('Many\n{0:D5}' -f (($i * 7919) % 1300)) }) + @($Check) +
    @(for ($i = 100; $i -lt 1200; $i++) { New-DeleteKey ('Many\n{0:D5}' -f $i) }) + @($Check) +
    @(for ($i = 100; $i -lt 700; $i++) { New-CreateKey ('Many\N{0:D5}' -f $i) }))
Save-EditScenario 'keys-ascending' $bases['offreg-empty-15'] (@(for ($i = 0; $i -lt 1100; $i++) { New-CreateKey ('Many\n{0:D5}' -f $i) }))
Save-EditScenario 'keys-descending' $bases['offreg-empty-13'] (@(for ($i = 1099; $i -ge 0; $i--) { New-CreateKey ('Many\n{0:D5}' -f $i) }))

# --- Damaged hives ---

function Copy-Bytes([byte[]]$Bytes) { , [byte[]]$Bytes.Clone() }
# A hex number with the highest bit set is a negative number to PowerShell,
# so the value is taken as 64 bits and cut down.
function Set-UInt32([byte[]]$Bytes, [int]$Offset, [long]$Value) {
    [Array]::Copy([BitConverter]::GetBytes([uint32]($Value -band 4294967295)), 0, $Bytes, $Offset, 4)
}
function Get-UInt32([byte[]]$Bytes, [int]$Offset) { [BitConverter]::ToUInt32($Bytes, $Offset) }
function Update-Checksum([byte[]]$Bytes) {
    $sum = [uint32]0
    for ($i = 0; $i -lt 0x1FC; $i += 4) { $sum = $sum -bxor [BitConverter]::ToUInt32($Bytes, $i) }
    Set-UInt32 $Bytes 0x1FC $sum
}

$damaged = 0
function Save-Damaged([string]$Name, [string]$Change, [byte[]]$Bytes, [switch]$SkipDiscUtils, [string]$Why) {
    $discutils = $null
    if (-not $SkipDiscUtils) {
        $read = [DiscUtilsProbe]::Read($Bytes, 5000)
        $discutils = [ordered]@{ stage = $read[0]; type = $read[1]; message = $read[2]; keys = [int]$read[3]; values = [int]$read[4] }
    }
    $path = New-WorkFile
    [IO.File]::WriteAllBytes($path, $Bytes)
    $handle = [IntPtr]::Zero
    $code = [OffReg]::TryOpen($path, [ref]$handle)
    $offreg = [ordered]@{ code = $code; keys = $null; values = $null; error = $null }
    if ($code -eq 0) {
        try {
            $tree = Get-OffRegTree $handle
            $offreg.keys = $tree.Count
            $offreg.values = [int]($tree | ForEach-Object { $_.values.Count } | Measure-Object -Sum).Sum
        } catch {
            $offreg.error = (Get-RecordedError $_).message
        } finally { [OffReg]::Close($handle) }
    }
    Save-OracleRecord -Name "damaged-$Name" -Data ([ordered]@{
            kind              = 'damaged'
            name              = $Name
            change            = $Change
            hive              = ConvertTo-HiveReference $Bytes
            discutils         = $discutils
            discutils_skipped = if ($SkipDiscUtils) { $Why } else { $null }
            offreg            = $offreg
        })
    $script:damaged++
}

$good = $bases['bcd-0'].bytes
$fileBase = 0x1000
$rootCell = Get-UInt32 $good 0x24
$rootNode = $fileBase + $rootCell + 4
$rootList = Get-UInt32 $good ($rootNode + 0x1C)
$firstChild = Get-UInt32 $good ($fileBase + $rootList + 8)
$childNode = $fileBase + $firstChild + 4
$rootSecurity = Get-UInt32 $good ($rootNode + 0x2C)
if ([Text.Encoding]::ASCII.GetString($good, $rootNode, 2) -ne 'nk' -or [Text.Encoding]::ASCII.GetString($good, $fileBase + $rootList + 4, 2) -ne 'lh' -or
    [Text.Encoding]::ASCII.GetString($good, $childNode, 2) -ne 'nk') {
    throw 'The first BCD store is not laid out as the damaged cases expect'
}

Save-Damaged 'intact' 'nothing: the store as it is, to show that the cases below fail for their damage' (Copy-Bytes $good)
Save-Damaged 'empty-file' 'no bytes at all' ([byte[]]::new(0))
Save-Damaged 'header-cut' 'only the first 2000 bytes' ([byte[]]$good[0..1999])
Save-Damaged 'header-only' 'only the header of 4096 bytes' ([byte[]]$good[0..4095])
Save-Damaged 'bins-cut' 'the last 4096 bytes are missing' ([byte[]]$good[0..($good.Length - 4097)])
Save-Damaged 'bins-cut-odd' 'the last 100 bytes are missing' ([byte[]]$good[0..($good.Length - 101)])

$bytes = Copy-Bytes $good; $bytes[3] = 0x67
Update-Checksum $bytes
Save-Damaged 'signature' 'the file starts with "regg"' $bytes

$bytes = Copy-Bytes $good; $bytes[0x30] = $bytes[0x30] -bxor 0x01
Save-Damaged 'checksum' 'one bit of the header changed without the checksum' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes 0x1FC ((Get-UInt32 $good 0x1FC) -bxor 0x80000000)
Save-Damaged 'checksum-field' 'the checksum itself changed' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes 4 ((Get-UInt32 $good 4) + 1); Update-Checksum $bytes
Save-Damaged 'sequence' 'the first sequence number is one ahead of the second, as after a write that did not finish' $bytes

foreach ($version in @(2, 5), @(1, 7), @(1, 2), @(0, 5)) {
    $bytes = Copy-Bytes $good; Set-UInt32 $bytes 0x14 $version[0]; Set-UInt32 $bytes 0x18 $version[1]; Update-Checksum $bytes
    Save-Damaged "version-$($version[0])-$($version[1])" "format $($version[0]).$($version[1])" $bytes
}

$bytes = Copy-Bytes $good; Set-UInt32 $bytes 0x1C 1; Update-Checksum $bytes
Save-Damaged 'file-type' 'file type 1, a transaction log' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes 0x28 ((Get-UInt32 $good 0x28) + 0x1000); Update-Checksum $bytes
Save-Damaged 'length-too-large' 'the header names 4096 bytes more than there are' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes 0x28 ((Get-UInt32 $good 0x28) - 0x800); Update-Checksum $bytes
Save-Damaged 'length-odd' 'the size of the hive bins is not a multiple of 4096' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes 0x28 0; Update-Checksum $bytes
Save-Damaged 'length-zero' 'the header names no hive bins' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes 0x24 0x10; Update-Checksum $bytes
Save-Damaged 'root-in-bin-header' 'the root key is said to lie inside the header of the first hive bin' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes 0x24 0x00FFFF20; Update-Checksum $bytes
Save-Damaged 'root-outside' 'the root key is said to lie behind the end of the file' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes 0x24 $rootSecurity; Update-Checksum $bytes
Save-Damaged 'root-not-a-key' 'the root key is said to be the cell of a security descriptor' $bytes

$bytes = Copy-Bytes $good; $bytes[$fileBase] = 0x48
Save-Damaged 'bin-signature' 'the first hive bin starts with "Hbin"' $bytes

$bytes = Copy-Bytes $good; $bytes[$fileBase + 0x1000 + 3] = 0x6D
Save-Damaged 'second-bin-signature' 'the second hive bin starts with "hbim"' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($fileBase + 4) 0x1000
Save-Damaged 'bin-offset' 'the first hive bin records the offset of the second' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($fileBase + 8) 0x1800
Save-Damaged 'bin-size-odd' 'the size of the first hive bin is not a multiple of 4096' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($fileBase + 8) 0x00100000
Save-Damaged 'bin-size-too-large' 'the first hive bin is said to be larger than the file' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($fileBase + 0x20) 0xFFFFFFF9
Save-Damaged 'cell-size-odd' 'the first cell has a size of 7 bytes' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($fileBase + 0x20) 0xFFFF0000
Save-Damaged 'cell-size-too-large' 'the first cell is said to reach beyond its hive bin' $bytes

$bytes = Copy-Bytes $good; $bytes[$rootNode] = 0x78
Save-Damaged 'root-signature' 'the root key starts with "xk"' $bytes

$bytes = Copy-Bytes $good; $bytes[$rootNode + 0x48] = 0xFF; $bytes[$rootNode + 0x49] = 0xFF
Save-Damaged 'root-name-length' 'the name of the root key is said to be 65535 bytes long' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($rootNode + 0x1C) 0x10
Save-Damaged 'root-list-in-bin-header' 'the list of sub-keys of the root key is said to lie in the header of a hive bin' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($rootNode + 0x1C) $rootCell
Save-Damaged 'root-list-is-a-key' 'the list of sub-keys of the root key is said to be the root key' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($rootNode + 0x14) ((Get-UInt32 $good ($rootNode + 0x14)) + 1)
Save-Damaged 'root-subkey-count' 'the root key claims one sub-key more than its list holds' $bytes

$bytes = Copy-Bytes $good; $bytes[$fileBase + $rootList + 6] = 0xFF; $bytes[$fileBase + $rootList + 7] = 0x7F
Save-Damaged 'root-list-count' 'the list of sub-keys of the root key claims 32767 entries' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($fileBase + $rootList + 8) $rootCell
Save-Damaged 'root-below-itself' 'the first sub-key of the root key is said to be the root key' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($fileBase + $rootList + 12) ((Get-UInt32 $good ($fileBase + $rootList + 12)) -bxor 1)
Save-Damaged 'name-hash' 'the name hash of the first sub-key of the root key is wrong' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($childNode + 0x10) $firstChild
Save-Damaged 'child-parent' 'the first sub-key of the root key names itself as its parent' $bytes

$bytes = Copy-Bytes $good; $bytes[$childNode + 1] = 0x6B - 1
Save-Damaged 'child-signature' 'the first sub-key of the root key starts with "nj"' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($rootNode + 0x2C) 0xFFFFFFFF
Save-Damaged 'root-security-none' 'the root key has no security descriptor' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($rootNode + 0x2C) $rootCell
Save-Damaged 'root-security-is-a-key' 'the security descriptor of the root key is said to be the root key' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($fileBase + $rootSecurity + 4 + 0x0C) 1
Save-Damaged 'security-count' 'the security descriptor is said to be used by one key' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($rootNode + 0x24) 5
Save-Damaged 'root-values-without-list' 'the root key claims five values and has no list of values' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($rootNode + 0x24) 2; Set-UInt32 $bytes ($rootNode + 0x28) $rootList
Save-Damaged 'root-values-are-keys' 'the list of values of the root key is said to be its list of sub-keys' $bytes

$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($rootNode + 0x30) $rootList; $bytes[$rootNode + 0x4A] = 0xF0; $bytes[$rootNode + 0x4B] = 0x7F
Save-Damaged 'root-class-too-long' 'the root key has a class name that is said to be longer than its cell' $bytes

# DiscUtils never returns from the last two, as its source shows: RegistryHive
# adds bin headers to a list without end when a bin has the size 0, and Bin
# walks cells without end when one has the size 0. The first would use up the
# memory of this process before it could be stopped, so DiscUtils is not asked
# about it; the second is recorded as a hang of the probe thread.
$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($fileBase + 8) 0
Save-Damaged 'bin-size-zero' 'the first hive bin has the size 0' $bytes -SkipDiscUtils `
    -Why 'From its source: the constructor of RegistryHive loops forever and adds to a list each time.'
$bytes = Copy-Bytes $good; Set-UInt32 $bytes ($fileBase + 0x20) 0
Save-Damaged 'cell-size-zero' 'the first cell has the size 0' $bytes

# --- The upper case of the registry ---

$table = [OffReg]::UpcaseTable()
$mapped = 0
for ($unit = 0; $unit -lt 0x10000; $unit++) { if ([BitConverter]::ToUInt16($table, $unit * 2) -ne $unit) { $mapped++ } }
Save-OracleRecord -Name 'upcase' -Data ([ordered]@{
        kind   = 'upcase'
        source = "RtlUpcaseUnicodeChar of ntdll.dll, Windows $([Environment]::OSVersion.Version)"
        mapped = $mapped
        table  = ConvertTo-HiveReference $table
    })

Remove-Item -LiteralPath $WorkDir -Recurse -Force -ErrorAction Ignore
Write-Host "  $($bases.Count) hives, $scenarios edit scenarios, $damaged damaged hives"
