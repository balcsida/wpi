<#
.SYNOPSIS
    Lets DiscUtils, the registry library of Windows and the original's own
    code read the registry hives and EFIESP images that the Rust port wrote.

.DESCRIPTION
    The port does not write the bytes that DiscUtils writes into a hive, so
    its results cannot be compared byte for byte. The oracle test of the
    wpi-reghive crate writes every hive it edited to rust-out\reghive below
    the oracle folder, with a list of the keys and values each has to hold,
    and the EFIESP images whose boot configuration data (BCD) it unlocked.
    This script checks, for every hive:

      - offreg.dll, the offline registry library of Windows, opens it and
        finds exactly those keys and values, in that order;
      - Windows finds the lengths of the longest names and values in each key
        that it finds in its own result of the same edits;
      - DiscUtils, which the original edits the BCD with, reads the same keys
        and values, where it can read the result of Windows as well;
      - on a BCD that the port unlocked, DiscUtils.BootConfig sees the two
        elements, and the relock statements of the original take them out
        again; on one that the port relocked, the unlock statements of the
        original give what they give on the untouched store;

    and for every image:

      - the FAT library of the original opens it and finds every file but the
        BCD unchanged;
      - the patch engine of the original patches it with the results it has
        on the untouched image;
      - the relock statements of the original, run on the BCD inside the
        image the way LumiaUnlockBootloaderViewModel runs them, give back the
        keys and values of the untouched store.

    No phone is involved, nothing is elevated, and the registry of this PC is
    not touched: offreg.dll works on files.

    Run usb-oracle.ps1 -Suite wpi-reghive first, then the Rust test
    (cargo test -p wpi-reghive --test oracle) with WPI_ORACLE_DIR set, then
    this script. It exits with 1 when something does not match.

.PARAMETER Assembly
    Path of a built WPinternals.dll. The DiscUtils libraries next to it are used.

.PARAMETER Out
    The oracle folder, as given to oracle.ps1.

.PARAMETER PatchDefinitions
    The patch definitions of the original, as given to oracle.ps1.
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\target\oracle'),
    [string]$PatchDefinitions = (Join-Path $PSScriptRoot '..\..\..\WPinternals\Assets\PatchDefinitions.xml')
)

# The libraries and the functions that read a hive with them. This also sets
# strict mode and makes every error stop the script.
. (Join-Path $PSScriptRoot 'usb\wpi-reghive.ps1') -Assembly $Assembly -Out $Out -LibraryOnly

$rustOut = Join-Path $Out 'rust-out'
$manifestPath = Join-Path $rustOut 'reghive\manifest.json'
if (-not (Test-Path -LiteralPath $manifestPath)) {
    throw "No $manifestPath. Run the Rust test of wpi-reghive with WPI_ORACLE_DIR=$Out first."
}
$recordDir = Join-Path $Out 'usb\wpi-reghive'

# The original itself, for its patch engine, behind the stand-in for the USB
# library like every other use of it. The suite name only gives the common
# code a folder of its own, which stays empty and is removed at the end.
$helperSuite = 'wpi-reghive-verify'
Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite $helperSuite
$definitionsXml = [IO.File]::ReadAllText([IO.Path]::GetFullPath($PatchDefinitions))
$definitionsHash = Get-Sha256 ([IO.File]::ReadAllBytes([IO.Path]::GetFullPath($PatchDefinitions)))

$WorkDir = Join-Path $Out 'sandbox\wpi-reghive-verify'
Remove-Item -LiteralPath $WorkDir -Recurse -Force -ErrorAction Ignore
[void](New-Item -ItemType Directory -Force -Path $WorkDir)

$failures = [Collections.Generic.List[string]]::new()
function Add-Failure([string]$Name, [string]$Problem) {
    $failures.Add("${Name}: $Problem")
    Write-Host "  FAIL ${Name}: $Problem"
}

# A tree as text, with the values of each key in the order given.
function Get-OrderedTreeText($Tree) {
    $lines = foreach ($key in $Tree) {
        $values = @($key.values | ForEach-Object { '{0}|{1}|{2}|{3}' -f $_.name, $_.type, $_.len, ($_.Contains('hex') ? $_.hex : $_.sha256) })
        '[{0}] class={1} {2}' -f $key.path, $key.class, ($values -join ' ; ')
    }
    $lines -join "`n"
}

# The first line in which two texts differ, for the message of a failure.
function Get-FirstDifference([string]$Found, [string]$Expected) {
    $foundLines = $Found -split "`n"
    $expectedLines = $Expected -split "`n"
    for ($i = 0; $i -lt [Math]::Max($foundLines.Count, $expectedLines.Count); $i++) {
        $a = if ($i -lt $foundLines.Count) { $foundLines[$i] } else { '<nothing>' }
        $b = if ($i -lt $expectedLines.Count) { $expectedLines[$i] } else { '<nothing>' }
        if ($a -cne $b) {
            if ($a.Length -gt 160) { $a = $a.Substring(0, 160) + '...' }
            if ($b.Length -gt 160) { $b = $b.Substring(0, 160) + '...' }
            return "line $i is '$a', expected '$b'"
        }
    }
    'no difference'
}

# The lengths of each key as text; those of values from $ValueInfo when it is
# given, which lists the same keys.
function Get-InfoText($Info, $ValueInfo = $Info) {
    $Info = @($Info); $ValueInfo = @($ValueInfo)
    if ($Info.Count -ne $ValueInfo.Count) { return "$($Info.Count) keys against $($ValueInfo.Count)" }
    $lines = for ($i = 0; $i -lt $Info.Count; $i++) {
        $key = $Info[$i]; $values = $ValueInfo[$i]
        if ($key.path -cne $values.path) { "keys $($key.path) and $($values.path)"; continue }
        '[{0}] {1} {2} {3} {4}' -f $key.path, $key.max_subkey_len, $key.max_class_len, $values.max_value_name_len, $values.max_value_len
    }
    $lines -join "`n"
}

$recordCache = @{}
function Get-Record([string]$Name) {
    if (-not $recordCache.ContainsKey($Name)) {
        $path = Join-Path $recordDir "$Name.json"
        if (-not (Test-Path -LiteralPath $path)) { throw "No record $path. Run usb-oracle.ps1 -Suite wpi-reghive." }
        $recordCache[$Name] = Get-Content -LiteralPath $path -Raw | ConvertFrom-Json -AsHashtable
    }
    $recordCache[$Name]
}

# What Windows finds in a hive file: the error code of opening it, the tree
# and the lengths it keeps.
function Read-WithWindows([byte[]]$Bytes) {
    $path = New-WorkFile
    [IO.File]::WriteAllBytes($path, $Bytes)
    $handle = [IntPtr]::Zero
    $code = [OffReg]::TryOpen($path, [ref]$handle)
    $result = [ordered]@{ code = $code; tree = $null; info = $null }
    if ($code -eq 0) {
        try {
            $result.tree = Get-OffRegTree $handle
            $result.info = Get-OffRegInfo $handle
        } finally { [OffReg]::Close($handle) }
    }
    $result
}

# What DiscUtils finds in a hive. It can run on without end in a hive it does
# not understand, so it is first tried on a thread that can be left behind.
function Read-WithDiscUtils([byte[]]$Bytes) {
    $probe = [DiscUtilsProbe]::Read($Bytes, 20000)
    if ($probe[0] -eq 'hang') { return [ordered]@{ ok = $false; hang = $true; error = 'does not return'; tree = $null } }
    $read = Invoke-Recorded {
        $registry = New-DiscUtilsHive ([IO.MemoryStream]::new($Bytes, $false))
        try { Get-DiscUtilsTree $registry.Root } finally { $registry.Dispose() }
    }
    [ordered]@{ ok = $read.ok; hang = $false; error = if ($read.ok) { $null } else { $read.error.message }; tree = $read.value }
}

# Runs statements of the original on a copy of a hive and returns the bytes.
function Invoke-OriginalOnHive([byte[]]$Bytes, [string]$Statements) {
    $stream = [IO.MemoryStream]::new()
    $stream.Write($Bytes, 0, $Bytes.Length)
    $registry = New-DiscUtilsHive $stream
    try {
        if ($Statements -eq 'unlock') { [OriginalBcd]::Unlock($registry) } else { [OriginalBcd]::Relock($registry) }
    } finally { $registry.Dispose() }
    , $stream.ToArray()
}

# Whether DiscUtils.BootConfig finds the element that the unlock sets, as
# true, on both objects. Returns what is wrong, or nothing.
function Test-IntegrityChecksOff([byte[]]$Bytes) {
    $registry = New-DiscUtilsHive ([IO.MemoryStream]::new($Bytes, $false))
    try {
        $store = [Activator]::CreateInstance($BcdStoreType, [object[]]@($registry.Root))
        foreach ($id in $MobileStartupObject, $WinLoadObject) {
            $object = $store.GetObject([Guid]$id)
            if ($null -eq $object) { return "DiscUtils.BootConfig finds no object $id" }
            $element = $object.GetElement(0x16000048)
            if ($null -eq $element) { return "DiscUtils.BootConfig finds no element 16000048 on $id" }
            if ($element.Value.ToString() -cne 'True') { return "element 16000048 of $id is $($element.Value)" }
        }
    } finally { $registry.Dispose() }
    $null
}

# Compares what a library reads with a tree, values in any order.
function Compare-Tree([string]$Name, [string]$What, $Found, $Expected) {
    $foundText = Get-TreeText $Found
    $expectedText = Get-TreeText $Expected
    if ($foundText -cne $expectedText) {
        Add-Failure $Name "$What`: $(Get-FirstDifference $foundText $expectedText)"
        return $false
    }
    $true
}

function New-FatFileSystem([byte[]]$Bytes) {
    # A stream that can be written, with a copy of the image.
    $stream = [IO.MemoryStream]::new()
    $stream.Write($Bytes, 0, $Bytes.Length)
    $stream.Position = 0
    [Activator]::CreateInstance($FatFileSystemType, [object[]]@($stream))
}

function Read-FatFile($FileSystem, [string]$Path) {
    $stream = $FileSystem.OpenFile($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read)
    try { Read-AllBytes $stream } finally { $stream.Dispose() }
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

# Every file of the file system with the hash of its content, as oracle.ps1
# lists them.
function Get-FatFiles($FileSystem) {
    $paths = [Collections.Generic.List[string]]::new()
    $pending = [Collections.Generic.Queue[string]]::new()
    $pending.Enqueue('')
    while ($pending.Count) {
        $folder = $pending.Dequeue()
        foreach ($sub in $FileSystem.GetDirectories($folder)) { $pending.Enqueue([string]$sub) }
        foreach ($file in $FileSystem.GetFiles($folder)) { $paths.Add([string]$file) }
    }
    $paths.Sort([StringComparer]::Ordinal)
    $result = [ordered]@{}
    foreach ($path in $paths) { $result[$path.TrimStart('\')] = Get-Sha256 (Read-FatFile $FileSystem $path) }
    $result
}

function Get-FilesText($Files) {
    $paths = [string[]]@($Files.Keys)
    [Array]::Sort($paths, [StringComparer]::Ordinal)
    ($paths | ForEach-Object { '{0}={1}' -f $_, $Files[$_] }) -join "`n"
}

$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json -AsHashtable
$hives = 0
$lengthsCompared = 0
$discUtilsSame = 0
$discUtilsCannot = 0
$originalRuns = 0
$images = 0

Write-Host "Hives of the port, read by Windows ($([OffReg]::Version())) and by DiscUtils"
foreach ($entry in $manifest) {
    if ($entry.kind -ne 'hive') { continue }
    $name = [string]$entry.name
    $bytes = [IO.File]::ReadAllBytes((Join-Path $rustOut $entry.file))
    if ((Get-Sha256 $bytes) -ne $entry.sha256) { Add-Failure $name 'the file is not the one that the manifest lists'; continue }
    $record = Get-Record $entry.record
    $hives++

    # Windows: the same keys and values, in the same order.
    $windows = Read-WithWindows $bytes
    if ($windows.code -ne 0) { Add-Failure $name "Windows does not open the hive (error $($windows.code))"; continue }
    $found = Get-OrderedTreeText $windows.tree
    $expected = Get-OrderedTreeText $entry.tree
    if ($found -cne $expected) { Add-Failure $name "Windows reads other keys and values: $(Get-FirstDifference $found $expected)" }

    # The lengths of the longest names and values. Windows takes those of
    # sub-key and class names from the file, raises them while it edits and
    # does not lower them when a key goes, as the port does; it lowers them
    # only when it saves a hive anew. Those of values it counts anew when it
    # opens a hive. So the first two have to be what Windows kept while it
    # made the same edits (in a run without a reload), the last two what
    # Windows finds in its own result.
    if ($entry.lengths_as_windows) {
        $own = Read-WithWindows (Get-Content -AsByteStream -Raw -LiteralPath (Join-Path $Out $record.offreg.hive.blob))
        if ($own.code -ne 0) { throw "Windows does not open its own result of $($entry.record) (error $($own.code))" }
        $found = Get-InfoText $windows.info
        $expected = Get-InfoText $record.offreg.info $own.info
        if ($found -cne $expected) { Add-Failure $name "Windows finds other lengths of the longest names and values: $(Get-FirstDifference $found $expected)" }
        $lengthsCompared++
    }

    # DiscUtils: the same, where it can read what Windows writes for these edits.
    $discutils = Read-WithDiscUtils $bytes
    if ($discutils.hang) {
        Add-Failure $name 'DiscUtils does not return from reading the hive'
    } elseif ($entry.discutils_reads_the_same) {
        if (-not $discutils.ok) { Add-Failure $name "DiscUtils fails to read the hive: $($discutils.error)" }
        elseif (Compare-Tree $name 'DiscUtils reads other keys and values' $discutils.tree $entry.tree) { $discUtilsSame++ }
    } else {
        $discUtilsCannot++
    }

    # The statements of the original on the stores that the port edited.
    if ($entry.base -like 'bcd-*' -and -not $entry.from_nothing) {
        $baseTree = (Get-Record "tree-$($entry.base)").discutils.tree
        $unlockedTree = (Get-Record "edit-$($entry.base)-unlock").discutils.tree
        $statements = $null
        if ($entry.scenario -in 'unlock', 'unlock-twice', 'unlock-relock-unlock-reloaded') {
            $problem = Test-IntegrityChecksOff $bytes
            if ($problem) { Add-Failure $name $problem }
            $statements = 'relock'
            $expectedTree = $baseTree
        } elseif ($entry.scenario -in 'relock', 'unlock-relock') {
            $statements = 'unlock'
            $expectedTree = $unlockedTree
        }
        if ($statements) {
            $edited = Invoke-Recorded { Invoke-OriginalOnHive $bytes $statements }
            if (-not $edited.ok) {
                Add-Failure $name "the $statements statements of the original fail: $($edited.error.message)"
            } else {
                $after = Read-WithDiscUtils $edited.value
                if (-not $after.ok) { Add-Failure $name "DiscUtils cannot read the hive after the $statements statements of the original: $($after.error)" }
                else { [void](Compare-Tree $name "after the $statements statements of the original" $after.tree $expectedTree) }
                $afterWindows = Read-WithWindows $edited.value
                if ($afterWindows.code -ne 0) { Add-Failure $name "Windows does not open the hive after the $statements statements of the original (error $($afterWindows.code))" }
                else { [void](Compare-Tree $name "Windows, after the $statements statements of the original" $afterWindows.tree $expectedTree) }
                if ($statements -eq 'unlock') {
                    $problem = Test-IntegrityChecksOff $edited.value
                    if ($problem) { Add-Failure $name "after the unlock statements of the original: $problem" }
                }
                $originalRuns++
            }
        }
    }
}
Write-Host "  $hives hives; lengths compared in $lengthsCompared; DiscUtils reads $discUtilsSame the same and is not expected to read $discUtilsCannot; statements of the original run on $originalRuns"

Write-Host 'EFIESP images with a BCD that the port unlocked'
$bcdPath = '\efi\Microsoft\Boot\BCD'
$fatRecords = @(Get-ChildItem -LiteralPath $Out -Filter '*.fat.json' | ForEach-Object { Get-Content -LiteralPath $_.FullName -Raw | ConvertFrom-Json -AsHashtable })
foreach ($entry in $manifest) {
    if ($entry.kind -ne 'image') { continue }
    $name = [string]$entry.name
    $image = [IO.File]::ReadAllBytes((Join-Path $rustOut $entry.file))
    if ((Get-Sha256 $image) -ne $entry.sha256) { Add-Failure $name 'the file is not the one that the manifest lists'; continue }
    $record = $fatRecords | Where-Object { $_.sha256 -eq $entry.source_sha256 } | Select-Object -First 1
    if ($null -eq $record) { Add-Failure $name "no record of the image $($entry.source_sha256)"; continue }
    if ($record.definitions_sha256 -ne $definitionsHash) { Add-Failure $name 'the patch definitions are not the ones that oracle.ps1 recorded with'; continue }
    $images++

    # The FAT library of the original: every file but the store is unchanged.
    $fileSystem = New-FatFileSystem $image
    try {
        $files = Get-FatFiles $fileSystem
        $store = Read-FatFile $fileSystem $bcdPath
    } finally { $fileSystem.Dispose() }
    $expectedFiles = [ordered]@{}
    foreach ($path in $record.files.Keys) { $expectedFiles[$path] = $record.files[$path] }
    $expectedFiles[$entry.store] = $entry.store_sha256
    $found = Get-FilesText $files
    $expected = Get-FilesText $expectedFiles
    if ($found -cne $expected) { Add-Failure $name "the files of the image: $(Get-FirstDifference $found $expected)" }
    if ((Get-Sha256 $store) -ne $entry.store_sha256) { Add-Failure $name 'the BCD in the image is not the hive that the port wrote' }

    # The store inside: DiscUtils, DiscUtils.BootConfig and Windows.
    $discutils = Read-WithDiscUtils $store
    if (-not $discutils.ok) { Add-Failure $name "DiscUtils cannot read the BCD: $($discutils.error)" }
    else { [void](Compare-Tree $name 'DiscUtils reads other keys and values in the BCD' $discutils.tree $entry.tree) }
    $problem = Test-IntegrityChecksOff $store
    if ($problem) { Add-Failure $name $problem }
    $windows = Read-WithWindows $store
    if ($windows.code -ne 0) { Add-Failure $name "Windows does not open the BCD (error $($windows.code))" }
    elseif ((Get-OrderedTreeText $windows.tree) -cne (Get-OrderedTreeText $entry.tree)) { Add-Failure $name 'Windows reads other keys and values in the BCD' }

    # The patch engine of the original: the same results as on the untouched
    # image, and the same files after it.
    foreach ($patch in $record.patches) {
        $fileSystem = New-FatFileSystem $image
        try {
            $engine = New-Model 'WPinternals.PatchEngine' @($definitionsXml) @([string])
            $engine.GetType().GetProperty('TargetImage', $script:UsbAll).SetValue($engine, $fileSystem)
            $result = Invoke-Recorded { [bool](Invoke-Model $engine 'Patch' @([string]$patch.name) @([string])) }
            $after = Get-FatFiles $fileSystem
        } finally { $fileSystem.Dispose() }
        if ($result.ok -ne $patch.ok) { Add-Failure $name "patch $($patch.name): ok is $($result.ok), on the untouched image $($patch.ok)"; continue }
        if ($result.ok -and $result.value -ne $patch.patched) { Add-Failure $name "patch $($patch.name): returns $($result.value), on the untouched image $($patch.patched)" }
        if ($after.Count -ne $patch.file_count) { Add-Failure $name "patch $($patch.name): $($after.Count) files, on the untouched image $($patch.file_count)" }
        $changed = [ordered]@{}
        foreach ($file in $after.Keys) {
            if (-not $files.Contains($file) -or $files[$file] -ne $after[$file]) { $changed[$file] = $after[$file] }
        }
        $found = Get-FilesText $changed
        $expected = Get-FilesText $patch.changed
        if ($found -cne $expected) { Add-Failure $name "patch $($patch.name) changes other files: $(Get-FirstDifference $found $expected)" }
    }

    # The relock of the original, on the store inside the image as
    # LumiaUnlockBootloaderViewModel opens it there.
    $fileSystem = New-FatFileSystem $image
    try {
        $relock = Invoke-Recorded {
            $stream = $fileSystem.OpenFile($bcdPath, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite)
            try {
                $registry = New-DiscUtilsHive $stream
                try { [OriginalBcd]::Relock($registry) } finally { $registry.Dispose() }
            } finally { $stream.Dispose() }
        }
        if (-not $relock.ok) {
            Add-Failure $name "the relock statements of the original fail on the BCD in the image: $($relock.error.message)"
        } else {
            $after = Get-FatFiles $fileSystem
            $relocked = Read-FatFile $fileSystem $bcdPath
            $baseTree = (Get-Record "tree-$($entry.base)").discutils.tree
            $read = Read-WithDiscUtils $relocked
            if (-not $read.ok) { Add-Failure $name "DiscUtils cannot read the BCD after the relock of the original: $($read.error)" }
            else { [void](Compare-Tree $name 'the BCD after the relock of the original' $read.tree $baseTree) }
            $readWindows = Read-WithWindows $relocked
            if ($readWindows.code -ne 0) { Add-Failure $name "Windows does not open the BCD after the relock of the original (error $($readWindows.code))" }
            else { [void](Compare-Tree $name 'Windows, the BCD after the relock of the original' $readWindows.tree $baseTree) }
            foreach ($file in $after.Keys) {
                if ($file -ne $entry.store -and $after[$file] -ne $files[$file]) { Add-Failure $name "the relock of the original changed $file" }
            }
        }
    } finally { $fileSystem.Dispose() }
    Write-Host "  $name"
}

Remove-Item -LiteralPath $WorkDir -Recurse -Force -ErrorAction Ignore
$helperDir = Join-Path $Out "usb\$helperSuite"
if ((Test-Path -LiteralPath $helperDir) -and -not (Get-ChildItem -LiteralPath $helperDir -Force)) { Remove-Item -LiteralPath $helperDir -Force }

if ($hives -eq 0 -or $images -eq 0) { throw "Nothing to check: $hives hives and $images images in $manifestPath" }
if ($failures.Count) {
    Write-Host "$($failures.Count) of the checks failed:"
    $failures | ForEach-Object { Write-Host "  $_" }
    exit 1
}
Write-Host "All $hives hives and $images images of the port are read by Windows, DiscUtils and the original as the port wrote them."
