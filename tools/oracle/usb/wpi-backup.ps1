<#
.SYNOPSIS
    Runs the three backup tasks of the original (BackupViewModel.BackupTask,
    BackupArchiveTask, BackupArchiveProvisioningTask) on an image of a phone
    disk, and records what they show and write. The test
    crates/wpi-backup/tests/oracle.rs compares the port with it.

.DESCRIPTION
    No phone and no disk of this PC is involved. The image has the partition
    table of a real phone (from a record of oracle.ps1, with the partitions
    made small and moved together) and sectors that tell their number. The
    MassStorage object of the original is made without its constructor, with
    the image file in place of the drive, as rust/tools/oracle/usb/
    wpi-storage.ps1 does. The view model runs without a window: its views are
    watched through PropertyChanged.

    Records, in <Out>\usb\wpi-backup: one per run of a task.

        pwsh -NoProfile -File rust\tools\oracle\usb-oracle.ps1 -Suite wpi-backup
#>
[CmdletBinding()]
param(
    [string]$Assembly = (Join-Path $PSScriptRoot '..\..\..\..\artifacts\win-x64-selfcontained\WPinternals.dll'),
    [string]$Out = (Join-Path $PSScriptRoot '..\..\..\target\oracle')
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\usb-common.ps1')

Initialize-UsbOracle -Assembly $Assembly -Out $Out -Suite 'wpi-backup'

$work = Join-Path $Out 'usb\wpi-backup-work'
Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Ignore
[void](New-Item -ItemType Directory -Force -Path $work)

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Reflection;
using System.Threading;

public static class BackupImage
{
    // Sector s: its number (8 bytes, little endian), then (s * 7 + i) & 0xFF.
    public static byte[] Fill(long sectors)
    {
        byte[] image = new byte[sectors * 512];
        for (long s = 0; s < sectors; s++)
        {
            long o = s * 512;
            BitConverter.GetBytes((ulong)s).CopyTo(image, o);
            for (int i = 8; i < 512; i++) image[o + i] = (byte)((s * 7 + i) & 0xFF);
        }
        return image;
    }
}

public class BackupWatcher
{
    public readonly List<string> Shown = new List<string>();
    public readonly ManualResetEventSlim Done = new ManualResetEventSlim(false);
    public object LastBusy;
    private const BindingFlags All = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance;

    public void Watch(INotifyPropertyChanged model)
    {
        model.PropertyChanged += OnModel;
    }

    private static string MessageOf(object view)
    {
        return (string)view.GetType().GetProperty("Message", All).GetValue(view);
    }

    private void OnModel(object sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName != "SubContextViewModel") return;
        object view = sender.GetType().GetProperty("SubContextViewModel", All).GetValue(sender);
        if (view == null) return;
        string kind = view.GetType().Name;
        lock (Shown) Shown.Add(kind + ": " + MessageOf(view));
        if (kind == "BusyViewModel")
        {
            LastBusy = view;
            ((INotifyPropertyChanged)view).PropertyChanged += OnBusy;
        }
        else if (kind == "MessageViewModel")
        {
            Done.Set();
        }
    }

    private void OnBusy(object sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName != "Message") return;
        lock (Shown) Shown.Add("BusyViewModel: " + MessageOf(sender));
    }
}
'@

# The partition table of a real phone with small partitions, one after the
# other. A few sizes are around the 0x80 sectors that are copied at a time.
function New-PhoneImage([string]$Name, [hashtable]$Renames = @{}, [switch]$BreakTable) {
    $source = Get-ChildItem -LiteralPath $Out -Filter 'RM1104_*.ffu.json' | Select-Object -First 1
    if (-not $source) { throw "No record of the RM-1104 FFU image in $Out. Run oracle.ps1 first." }
    $record = Get-Content -LiteralPath $source.FullName -Raw | ConvertFrom-Json
    $buffer = [IO.File]::ReadAllBytes((Join-Path $Out $record.gpt.buffer_blob))
    $gpt = New-Model 'WPinternals.GPT' @(, $buffer) -Signature @([byte[]])
    $sizes = @{ EFIESP = 0x80; MainOS = 0x181; Data = 0x103; MODEM_FSG = 0x81; UEFI_BS_NV = 0x7F; PLAT = 1 }
    $next = [uint64](Get-Member2 $gpt 'FirstUsableSector')
    $index = 0
    foreach ($partition in (Get-Member2 $gpt 'Partitions')) {
        $size = if ($sizes.ContainsKey($partition.Name)) { $sizes[$partition.Name] } else { ($index * 13) % 0x40 + 1 }
        Set-Member2 $partition 'FirstSector' ([uint64]$next)
        Set-Member2 $partition 'LastSector' ([uint64]($next + $size - 1))
        if ($Renames.ContainsKey($partition.Name)) { $partition.Name = $Renames[$partition.Name] }
        $next += $size
        $index++
    }
    $table = [byte[]](Invoke-Model $gpt 'Rebuild')
    $image = [BackupImage]::Fill([long]$next)
    $headerOffset = [int](Get-Member2 $gpt 'HeaderOffset')
    $start = if ($headerOffset -eq 0) { 512 } else { 0 }
    [Array]::Copy($table, 0, $image, $start, $table.Length)
    if ($BreakTable) { [Array]::Clear($image, 512, 8) }
    $path = Join-Path $work "$Name.img"
    [IO.File]::WriteAllBytes($path, $image)
    [ordered]@{ path = $path; blob = Save-Blob $image }
}

function New-MassStorage([string]$ImagePath) {
    $type = Get-ModelType 'WPinternals.MassStorage'
    $storage = [Runtime.CompilerServices.RuntimeHelpers]::GetUninitializedObject($type)
    Set-Member2 $storage 'hVolume' ([IntPtr](-1))
    Set-Member2 $storage 'hDrive' ([IntPtr](-1))
    Set-Member2 $storage 'PhysicalDrive' ([string]$ImagePath)
    $storage
}

function Get-FileRecord([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return [ordered]@{ name = Split-Path -Leaf $Path; exists = $false } }
    $bytes = [IO.File]::ReadAllBytes($Path)
    [ordered]@{ name = Split-Path -Leaf $Path; exists = $true; len = $bytes.Length; sha256 = Get-Sha256 $bytes }
}

function Get-ArchiveRecord([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    $zip = [IO.Compression.ZipFile]::OpenRead($Path)
    try {
        , @(foreach ($entry in $zip.Entries) {
                $stream = $entry.Open()
                $memory = [IO.MemoryStream]::new()
                $stream.CopyTo($memory)
                $stream.Dispose()
                $bytes = $memory.ToArray()
                [ordered]@{
                    name              = $entry.FullName
                    len               = [uint64]$entry.Length
                    compressed_len    = [uint64]$entry.CompressedLength
                    sha256            = Get-Sha256 $bytes
                    text              = if ($entry.FullName -eq 'Partitions.xml') { ConvertTo-Hex $bytes } else { $null }
                }
            })
    } finally {
        $zip.Dispose()
    }
}

# Runs one task of the original on an image and records it.
#   -Task       BackupTask, BackupArchiveTask or BackupArchiveProvisioningTask
#   -Files      for BackupTask: efiesp, main_os, data (file names, or $null)
function Save-Backup([string]$Name, $Image, [string]$Task, [hashtable]$Files = @{}) {
    $folder = Join-Path $work $Name
    [void](New-Item -ItemType Directory -Force -Path $folder)
    $notifier = [Runtime.CompilerServices.RuntimeHelpers]::GetUninitializedObject((Get-ModelType 'WPinternals.PhoneNotifierViewModel'))
    $storage = New-MassStorage $Image.path
    Set-Member2 $notifier 'CurrentModel' $storage
    $nothing = [Action] {}
    $model = New-Model 'WPinternals.BackupViewModel' @($notifier, $nothing, $nothing)
    $watcher = [BackupWatcher]::new()
    $watcher.Watch($model)

    $paths = [ordered]@{}
    switch ($Task) {
        'BackupTask' {
            # Real nulls: [string]$null would be an empty path.
            $arguments = [object[]]::new(3)
            $index = 0
            foreach ($key in 'efiesp', 'main_os', 'data') {
                if ($Files[$key]) { $arguments[$index] = [string](Join-Path $folder $Files[$key]) }
                $index++
            }
            [void](Invoke-Model $model 'BackupTask' $arguments)
        }
        default {
            $paths['archive'] = Join-Path $folder 'backup.zip'
            [void](Invoke-Model $model $Task @([string]$paths.archive))
        }
    }
    if (-not $watcher.Done.Wait([TimeSpan]::FromSeconds(120))) { throw "$Name did not finish" }
    # The thread closes the volume after it shows the result; give it a moment.
    Start-Sleep -Milliseconds 200

    $updater = if ($watcher.LastBusy) { Get-Member2 $watcher.LastBusy 'ProgressUpdater' } else { $null }
    Save-OracleRecord -Name $Name -Data ([ordered]@{
            name     = $Name
            task     = $Task
            image    = $Image.blob
            files    = [ordered]@{
                efiesp  = if ($Files['efiesp']) { $Files['efiesp'] } else { $null }
                main_os = if ($Files['main_os']) { $Files['main_os'] } else { $null }
                data    = if ($Files['data']) { $Files['data'] } else { $null }
            }
            shown    = @($watcher.Shown)
            progress = if ($updater) { [uint64](Get-Member2 $updater 'Progress') } else { $null }
            maximum  = if ($updater) { [uint64](Get-Member2 $updater 'MaxValue') } else { $null }
            written  = @(foreach ($file in (Get-ChildItem -LiteralPath $folder | Sort-Object Name)) { Get-FileRecord $file.FullName })
            archive  = if ($paths.Contains('archive')) { Get-ArchiveRecord $paths.archive } else { $null }
        })
}

$phone = New-PhoneImage 'phone'
$withBackupNv = New-PhoneImage 'backup-bs-nv' -Renames @{ BACKUP_SBL1 = 'BACKUP_BS_NV' }
$withoutData = New-PhoneImage 'without-data' -Renames @{ Data = 'DATA' }
$broken = New-PhoneImage 'broken-table' -BreakTable

Save-Backup 'files-all' $phone 'BackupTask' @{ efiesp = 'efiesp.bin'; main_os = 'mainos.bin'; data = 'data.bin' }
Save-Backup 'files-main-os' $phone 'BackupTask' @{ main_os = 'mainos.bin' }
Save-Backup 'files-efiesp-data' $phone 'BackupTask' @{ efiesp = 'efiesp.bin'; data = 'data.bin' }
Save-Backup 'files-missing-partition' $withoutData 'BackupTask' @{ efiesp = 'efiesp.bin'; main_os = 'mainos.bin'; data = 'data.bin' }
Save-Backup 'archive' $phone 'BackupArchiveTask'
Save-Backup 'archive-without-data' $withoutData 'BackupArchiveTask'
Save-Backup 'archive-broken-table' $broken 'BackupArchiveTask'
Save-Backup 'provisioning' $phone 'BackupArchiveProvisioningTask'
Save-Backup 'provisioning-backup-bs-nv' $withBackupNv 'BackupArchiveProvisioningTask'
Save-Backup 'provisioning-broken-table' $broken 'BackupArchiveProvisioningTask'

Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Ignore
