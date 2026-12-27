//! The texts of the program: Getting started, About, the disclaimer and the
//! notes on the parts that are not ported yet. Taken from the screens of the
//! original, as data that the view lays out.

use crate::model::Screen;

/// Where a link leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// A web page, opened in the browser.
    Url(&'static str),
    /// A screen of the program.
    Screen(Screen),
    /// The disclaimer.
    Disclaimer,
}

/// A piece of a paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inline {
    /// Plain text.
    Text(&'static str),
    /// Bold text.
    Bold(&'static str),
    /// Italic text.
    Italic(&'static str),
    /// Text in a fixed-width font.
    Mono(&'static str),
    /// A link with its text.
    Link(&'static str, Link),
}

/// A part of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// The title of a card.
    Heading(&'static str),
    /// A title within a card.
    Subheading(&'static str),
    /// A paragraph.
    Para(&'static [Inline]),
    /// A list with dashes.
    Bullets(&'static [&'static [Inline]]),
    /// A numbered list.
    Numbered(&'static [&'static [Inline]]),
    /// A command line.
    Code(&'static str),
}

/// A text of several cards, each a list of blocks.
pub type Doc = &'static [&'static [Block]];

use Inline::{Bold, Italic, Link as L, Mono, Text};

/// The Getting started screen.
pub const GETTING_STARTED: Doc = &[
    &[
        Block::Heading("Getting started"),
        Block::Para(&[
            Text(
                "This tool may cause irrevocable damage and/or data loss when applied to any target device. As such please ensure that you fully comprehend and accept the ",
            ),
            L("Disclaimer and warnings", Link::Disclaimer),
            Text(" before proceeding any further."),
        ]),
        Block::Para(&[Text(
            "This section explains some basic information about using this tool. I suggest you take a few minutes and read this section thoroughly to help avoid problems and surprises. However please remember that any damage caused to a device during the use of this tool is your responsibility solely.",
        )]),
        Block::Para(&[
            Bold("NOTE: "),
            Text(
                "This is the Rust port of Windows Phone Internals. It reads the phone in every mode, switches modes, flashes original FFU images, dumps FFU images, saves the partition table and downloads firmware from LumiaDB. Unlocking the bootloader, root access and custom flashing are not ported yet; their pages say so.",
            ),
        ]),
    ],
    &[
        Block::Heading("Supported phones"),
        Block::Para(&[
            Text(
                "Compatibility of this tool largely depends on the bootloader of the phone. The bootloaders of Lumia phones consist of different parts. Different bootphases are implemented by Qualcomm, Intel, Nokia and Microsoft. The earliest Windows Phone 8 based Lumia's are based on the Qualcomm Snapdragon S4 chipset. For reference I will call the bootloaders of these phones: ",
            ),
            Italic("\"Lumia Bootloader Spec A\""),
            Text(". Windows Phone Internals version 1 was written to target those Lumia's."),
        ]),
        Block::Para(&[
            Text(
                "Later models are based on Qualcomm Snapdragon 200 - 800 series. Qualcomm refactored a significant part of their bootloader-code for these new chipsets. And at the same time Nokia also made significant changes to their parts of the bootloader. For reference I will call the bootloaders of these phones: ",
            ),
            Italic("\"Lumia Bootloader Spec B\""),
            Text(
                ". So by introducing Lumia's based on the new Qualcomm chipsets all my earlier exploits were rendered useless. I had to find new exploits for defeating the new SecureBoot code, for flashing custom ROM's and for entering Mass Storage mode. Windows Phone Internals version 2 also targets Lumia phones with Bootloader Spec B now.",
            ),
        ]),
        Block::Para(&[Text(
            "My old exploits have been proven to work on all Lumia's with Bootloader Spec A. My new exploits should be working on all Lumia's with Bootloader Spec B. I have tested a lot of models, but not all. So I cannot be sure yet that the new exploits work on all models. It is possible that some models have modified bootloaders which may not be compatible. When a phone turns out to be incompatible when trying to unlock it, it will end up in Flash mode, and it will not be able to boot the OS anymore. In this case it will always be possible to flash a stock ROM to get the phone booting again. Here is a list which shows what Bootloader Spec was used for different Lumia models. It also shows which OS versions are supported for enabling Root Access.",
        )]),
        Block::Subheading("Lumia models with Bootloader Spec A"),
        Block::Bullets(&[
            &[Text("Lumia 520, 521, 525, 526")],
            &[Text("Lumia 620, 625")],
            &[Text("Lumia 720")],
            &[Text("Lumia 820, 822")],
            &[Text("Lumia 920, 925, 928")],
            &[Text("Lumia 1020")],
            &[Text("Lumia 1320")],
        ]),
        Block::Subheading("Lumia models with Bootloader Spec B"),
        Block::Bullets(&[
            &[Text("Lumia 1520")],
            &[Text("Lumia 430, 435")],
            &[Text("Lumia 530, 532")],
            &[Text("Lumia 630, 635, 636, 638")],
            &[Text("Lumia 730, 735")],
            &[Text("Lumia 830")],
            &[Text("Lumia 929 (Icon), 930")],
            &[Text("Lumia 540")],
            &[Text("Lumia 640, 640 XL")],
            &[Text("Lumia 550")],
            &[Text("Lumia 650")],
            &[Text("Lumia 950, 950 XL")],
        ]),
        Block::Subheading("Supported OS versions for Root Access on models with Bootloader Spec A"),
        Block::Bullets(&[
            &[Text("8.10.12393.890")],
            &[Text("8.10.12397.895")],
            &[Text("8.10.14219.341")],
            &[Text("8.10.14226.359")],
            &[Text("8.10.14234.375")],
            &[Text("8.10.15116.125")],
            &[Text("8.10.15148.160")],
            &[Text("10.0.10512.1000")],
            &[Text("10.0.10536.1004")],
            &[Text("10.0.10549.4")],
            &[Text("10.0.10581.0")],
            &[Text("10.0.10586.11")],
            &[Text("10.0.10586.36")],
        ]),
        Block::Subheading("Supported OS versions for all Lumia's"),
        Block::Bullets(&[
            &[Text("10.0.10586.107")],
            &[Text("10.0.10586.318")],
            &[Text("10.0.10586.494")],
            &[Text("10.0.15063.0")],
            &[Text("10.0.15063.297")],
            &[Text("10.0.15254.1")],
            &[Text("10.0.15254.12")],
            &[Text("10.0.15254.16 (Insider build)")],
            &[Text("10.0.15254.124")],
            &[Text("10.0.15254.158 (Insider and production builds)")],
            &[Text("10.0.15254.490")],
            &[Text("10.0.15254.527")],
            &[Text("10.0.15254.530")],
            &[Text("10.0.15254.538")],
            &[Text("10.0.15254.541")],
            &[Text("10.0.15254.544")],
            &[Text("10.0.15254.547")],
            &[Text("10.0.15254.603")],
        ]),
    ],
    &[
        Block::Heading("Required Third Party Downloads"),
        Block::Para(&[Text(
            "There are a number of third party components which must be downloaded and in some cases installed before you can use this tool.",
        )]),
        Block::Subheading("Lumia drivers"),
        Block::Para(&[
            Text(
                "The majority of the Lumia drivers which are required by this tool are installed by the ",
            ),
            L(
                "Windows Device Recovery Tool",
                Link::Url("http://go.microsoft.com/fwlink/?LinkID=525569"),
            ),
            Text(
                ". Please download and install this tool on the computer on which you will run this tool.",
            ),
        ]),
        Block::Subheading("Qualcomm Emergency Download drivers"),
        Block::Para(&[Text(
            "When the bootloader is being unlocked, the phone needs to be switched to Qualcomm Emergency Download mode.",
        )]),
        Block::Para(&[Text(
            "To enable communication with your phone whilst it is in this mode you must install one of the following drivers, both of which are supported by the tool.",
        )]),
        Block::Numbered(&[
            &[
                Bold("Microsoft / Nokia Driver"),
                Text(" – This exposes the phone in emergency mode as a WinUSB device. This "),
                L(
                    "google search",
                    Link::Url("https://www.google.com/search?q=%22emergencydownloaddriver.msi%22"),
                ),
                Text(" will help you locate the driver."),
            ],
            &[
                Bold("Qualcomm Driver"),
                Text(
                    " – This exposes the phone as a serial device whilst in this emergency mode. This ",
                ),
                L(
                    "google search",
                    Link::Url("https://www.google.com/search?q=%22qcser.inf%22"),
                ),
                Text(" will help you locate the driver."),
            ],
        ]),
        Block::Para(&[
            Bold("WARNING: "),
            Text(
                "I would strongly suggest to use the Microsoft / Nokia driver. Eventhough the Qualcomm driver is supported, I have seen some unexpected behavior when using this driver. If Windows Phone Internals freezes when the phone is switched to or through Emergency Mode, first make sure you have a driver installed for Emergency Mode. If the phone is exposed as serial COM port, then you should uninstall the driver and install the WinUSB driver from Microsoft.",
            ),
        ]),
        Block::Para(&[Text(
            "The downloaded driver may come as an msi package which can simply be run/installed. Alternatively if the driver package comes as an archive it will contain an INF file which can be installed with this command line:-",
        )]),
        Block::Code("PNPUtil.exe -i -a PATH_TO_YOUR_FILE.INF"),
        Block::Para(&[
            Bold("NOTE: "),
            Text(
                "Whilst in emergency mode the phone will appear in device manager as having the device ID \"VID_05C6&PID_9008\".",
            ),
        ]),
        Block::Subheading("FFU file"),
        Block::Para(&[
            Text(
                "The process of unlocking the bootloader depends on a ROM image for your target phone. Downloading such ROM images (FFU files) has become much easier with Windows Phone Internals version 2. Basically you just connect the phone, go to the ",
            ),
            L("Download", Link::Screen(Screen::Download)),
            Text(" page of this tool and download the ROM image."),
        ]),
        Block::Para(&[
            Bold("NOTE: "),
            Text(
                "If you are about to unlock a phone with Bootloader Spec B, then you also click the \"Download all\" button. This will download the FFU file and also the emergency programmer files. If the FFU file contains an OS version which is not supported by Windows Phone Internals SecureBoot Unlock version 2, the this will also automatically download an additional FFU file to extract the necessary files from it.",
            ),
        ]),
        Block::Para(&[
            Bold("WARNING:"),
            Text(" There is a "),
            L(
                "known bug",
                Link::Url("http://forum.xda-developers.com/showthread.php?t=2096045"),
            ),
            Text(
                " related to Samsung branded memory which is used in some Lumia phones. This bug can be triggered during flashing both with official and unofficial tools and during OS updates and will render the entire eMMC (flash memory) to become write protected.",
            ),
        ]),
        Block::Para(&[
            Text("If this bug is trigged it "),
            Bold("is not"),
            Text(
                " caused by this tool (official tools also trigger it) but instead it is a fault caused by a combination of the Samsung eMMC bug and recent eMMC drivers.",
            ),
        ]),
        Block::Para(&[Text(
            "It is possible that tweakers may be able to modify drivers or restore an old driver to avoid this problem using the access provided by this tool.",
        )]),
        Block::Subheading("Lumia Emergency Programmer"),
        Block::Para(&[
            Text(
                "The tool requires an emergency programmer for the device that you are unlocking. There is a different programmer for every phone model. The emergency programmer can also be downloaded by using the ",
            ),
            L("Download", Link::Screen(Screen::Download)),
            Text(
                " page of this tool. In some cases the emergency files cannot be found this way and you will need to download the emergency files yourself. This ",
            ),
            L(
                "google search",
                Link::Url("https://www.google.com/search?q=%22Lumia 650 emergency files%22"),
            ),
            Text(" may yield some relevant results."),
        ]),
        Block::Subheading("Engineering SBL3"),
        Block::Para(&[Text(
            "Engineering phones can be switched to Mass Storage Mode. When in this mode the phone acts as if it is removable hard drive allowing full access to the flash memory. This mode is not implemented in retail ROM images. For phones with Bootloader Spec B this is not a problem, because Windows Phone Internals is able to locate all necessary resources to unlock Mass Storage Mode on these phone. If you want to unlock Mass Storage Mode on a phone with Bootloader Spec A, then you need to select an image from an engineering phone which contains an SBL3 partition.",
        )]),
        Block::Para(&[
            Text(
                "This tool will try to extract the SBL3 partition from either an FFU file or a raw image. This ",
            ),
            L(
                "google search",
                Link::Url(
                    "https://www.google.com/search?q=%22Lumia%22+%22Engineering%22+%22FFU%22",
                ),
            ),
            Text(
                " may yield some relevant results. But remember to verify the OEM and CPU from the image you download. The engineering SBL3 must come from a phone or image that is from the same OEM and has the same CPU as your target device. ",
            ),
            Bold("Flashing the wrong SBL3 may permanently damage your phone."),
        ]),
        Block::Para(&[Text(
            "If you are unable to obtain an engineering image, you must first dump your phones ROM image, then apply the desired changes to this image and finally flash the modified image back onto your device.",
        )]),
    ],
    &[
        Block::Heading("Unlocking the bootloader"),
        Block::Para(&[Text(
            "SecureBoot is a chain of integrity checks which prevents any modifications to system-files that has the following phases.",
        )]),
        Block::Bullets(&[
            &[Text("Bootloader")],
            &[Text("Operating System Loader")],
            &[Text("Operating System Runtime")],
        ]),
        Block::Para(&[
            L(
                "Unlocking the bootloader",
                Link::Screen(Screen::UnlockBootloader),
            ),
            Text(
                " will disable the integrity checks in bootloader (e.g. the first stage of SecureBoot). This is a mandatory requirement that enables changes to the subsequent stages of the secure boot chain. Therefore you must unlock the bootloader before you enable Root Access.",
            ),
        ]),
        Block::Para(&[Text(
            "As for flashing Custom ROM's there is a difference in the approach for Bootloaders Spec A and Bootloaders Spec B. The \"Custom flash\" exploit, which is used for the phones with Bootloader Spec B, works even on phones which did not unlock the bootloader yet. So you can start flashing a Custom ROM straight away. But the first time you will use the Custom flash on such phone, it will need to find a Flashing Profile first. It will be done automatically. During this phase the phone may reboot quite a few times. Although it may look as if the phone is in a reboot-loop, you should not interfere with the process. This reboot-loop will end after Windows Phone Internals was able to find a working Flashing Profile.",
        )]),
        Block::Para(&[
            Bold("NOTE: "),
            Text(
                "Unlocking the bootloader of the phone requires a certain version of UEFI on your phone. This tool will verify this version. If it is not possible to perform the Flash-operation you will be notified and you will need to run Windows Updates on your phone or flash a newer ROM to your phone before you can proceed.",
            ),
        ]),
        Block::Para(&[
            Bold("NOTE: "),
            Text(
                "The unlock sequence for Lumia's with bootloader spec B depends on a certain \"Boot order\". Right after a Full Flash or right after you relocked a phone, this boot order is different. When you flash an FFU, you can interrupt the boot immediately, before it has completed its first boot. If you would then try to unlock the bootloader, this will fail halfway. This problem will be detected and the changes will be rolled back. A simple reboot will solve the problem; the boot order is restored. After that you can start the unlock sequence again.",
            ),
        ]),
        Block::Subheading("Mass Storage Mode"),
        Block::Para(&[Text(
            "This mode allows direct access to the eMMC (flash memory) of the phone at sector and file levels. This means it is possible to directly patch system-files. Once in mass storage mode the phone will appear as a removable hard drive in Windows.",
        )]),
        Block::Para(&[Text(
            "Be very careful with this feature as it can cause irreparable damage to your phone. In particular be aware of the following:-",
        )]),
        Block::Bullets(&[
            &[Text(
                "Never use a Virus Scanner on the phone as they may inadvertently corrupt system boot data.",
            )],
            &[Text("Never use disk repair tools for the same reason.")],
            &[
                Text(
                    "If Windows prompts you to format a partition when your phone is in Mass Storage Mode it is essentially that your ignore these messages. ",
                ),
                Bold("Formatting a phone partition may permanently damage the device."),
            ],
            &[Text(
                "Never modify the security-settings (ACL) of a file or registry-key.",
            )],
        ]),
        Block::Para(&[
            Text(
                "You will notice that some files or folders cannot be accessed due to its security-settings. Do not alter the security-settings to get access to these files! Instead run a file-browser under the SYSTEM account to access these files and folders. Download and install ",
            ),
            L(
                "Sysinternals PsTools",
                Link::Url("https://technet.microsoft.com/en-us/sysinternals/bb896649.aspx"),
            ),
            Text(" and a "),
            L(
                "3rd party file manager",
                Link::Url("https://www.google.nl/?#&q=freeware+file+manager"),
            ),
            Text(". Then launch the file manager like this:-"),
        ]),
        Block::Code(
            "\"C:\\Program Files\\PsTools\\PsExec.exe\" -d -s -i \"<PATH TO FILE MANAGER>\"",
        ),
    ],
    &[
        Block::Heading("Root Access"),
        Block::Para(&[
            L("Root Access", Link::Screen(Screen::EnableRootAccess)),
            Text(" is a set of hacks that unleashes the power of your Windows Phone:"),
        ]),
        Block::Bullets(&[
            &[Text(
                "Disable SecureBoot at OS loader and at OS runtime level",
            )],
            &[Text("Disable all ACL, Capability and Privileges checks")],
            &[Text("Allow threads to escape from sandbox security")],
            &[Text("Allow .NET Console executables")],
            &[Text(
                "Jailbreak (side-load homebrew apps, only for WP 8.0 and 8.1 as Windows 10 Mobile already allows side-loading through \"developer mode\")",
            )],
        ]),
        Block::Para(&[Text(
            "When all ACL, Capability and Privileges checks are disabled, it means that you have access to all system resources, which effectively means you have Root Access. Apps will still run in a \"Low Box\", because the Low Box security token contains information that is necessary for app to be able to communicate with the system. Some API's deny access to threads that run with a Low Box token. Root Access disables the account logon checks, which allows an app to logon an account and create a thread with non-Lowboxed security token. This thread will also have access to these forbidden API's.",
        )]),
        Block::Para(&[Text(
            "Root Access also implements Windows Phone Jailbreak, which lets you install Homebrew apps on your phone.",
        )]),
        Block::Para(&[Text(
            "Root Access can be applied directly on the phone through Mass Storage Mode or it can be applied to a mounted ROM image.",
        )]),
        Block::Para(&[Text(
            "Root Access must be implemented differently for every version of the Windows Phone Operating System. This tool aims to support the most popular versions of the OS. The Patch Engine is very flexible. Future versions will add support for additional versions of the Windows Phone Operating System.",
        )]),
        Block::Para(&[Text(
            "Root Access allows a high degree of tweaking on your phone. But be aware that it also makes your phone vulnerable to badly written software and malware! If you unlocked Mass Storage mode, then this tool will allow you to enable or disable Root Access directly on your phone. To be safe, you can enable Root Access, then make necessary changes and tweaks to your phone and then disable Root Access afterwards.",
        )]),
    ],
    &[
        Block::Heading("Custom ROM's"),
        Block::Para(&[Text(
            "At present there is very little tooling around custom ROM's for Windows Phone 8+. This tool implements a basic set of tools that provide the necessary building blocks to enable experimentation with custom ROMs in a convenient manner.",
        )]),
        Block::Para(&[Text(
            "The eMMC of the phone basically consists of four partition types:",
        )]),
        Block::Bullets(&[
            &[
                Italic("Boot Partitions"),
                Text(
                    " – There are a bunch of boot partitions. This tool manages these on your behalf.",
                ),
            ],
            &[
                Italic("The EFIESP partition"),
                Text(" – The OS Loader and model-specific configuration."),
            ],
            &[
                Italic("The MainOS partition"),
                Text(
                    " – The majority of the operating system, model-specific drivers and configuration data.",
                ),
            ],
            &[
                Italic("The Data partition"),
                Text(" – Applications and user data."),
            ],
        ]),
        Block::Para(&[
            Text(
                "A custom ROM image contains copies of the EFIESP, MainOS and Data-partitions. To create an image you must first ",
            ),
            L("dump", Link::Screen(Screen::Dump)),
            Text(" these partitions. Then use "),
            L(
                "OSFMount",
                Link::Url("http://www.osforensics.com/tools/mount-disk-images.html"),
            ),
            Text(" to mount these partitions and "),
            L("Root Access", Link::Screen(Screen::EnableRootAccess)),
            Text(
                " can be applied on the mounted partitions. When you apply Root Access, the EFIESP and MainOS partitions will be modified. After that you can further customize the partitions.",
            ),
        ]),
        Block::Para(&[Text(
            "When you are ready dismount the partitions and compress these partitions into a Zip-archive. This Zip-archive is effectively your custom ROM image.",
        )]),
        Block::Para(&[
            Text("The "),
            L("flash-function", Link::Screen(Screen::Flash)),
            Text(
                " allows you to select the Zip-archive and flash the complete contents to the phone at once. It is also possible to flash separate partitions.",
            ),
        ]),
        Block::Para(&[Text(
            "The partition images are usually very large files. Especially the Data-partition. It can be many Gigabytes in size, depending on the phone-model. Handling such large files can be painful. Therefore it is possible to compress a partition when it is dumped.",
        )]),
        Block::Para(&[Text(
            "If you add the compressed partition to the custom ROM Zip-image the flash-function is able to use it properly. Compressed partitions cannot be mounted so you may not wish to compress the EFIESP and MainOS-partitions. The sizes of the partitions can be different on different versions of the OS. The partition-table of the phone will automatically be realigned if necessary.",
        )]),
        Block::Para(&[Text(
            "Be aware that the Windows Phone system binaries are protected by copyright! Only create custom ROM's for gaining a more comprehensive understanding of your target device and for your own personal use.",
        )]),
    ],
    &[
        Block::Heading("Updating your phone"),
        Block::Para(&[Text(
            "If you want to update your phone, you should first disable Root Access and Relock the bootloader. After that you can safely update your phone. But be aware that the phone may get updated to a version, which is not supported by Windows Phone Internals. In that case you won't be able to unlock the phone after the update.",
        )]),
        Block::Para(&[
            Bold("WARNING: "),
            Text(
                "When you are running Windows Phone 8 or Windows Phone 8.1, the phone can still start the update process when the phone is unlocked. But that may damage your phone! On Windows 10 Mobile update process will first do an integrity check. When the phone it unlocked, the update process will not start. After relocking the phone, you can update it again.",
            ),
        ]),
    ],
    &[
        Block::Heading("Backup"),
        Block::Para(&[
            Text("If you unlocked Mass Storage mode, this allows you to make a "),
            L("backup", Link::Screen(Screen::Backup)),
            Text(
                " of the phone. You can backup either single partitions or all partitions straight into one single Zip-image. This Zip-image can be used as if it were a custom ROM and you can use the ",
            ),
            L("flash-function", Link::Screen(Screen::Flash)),
            Text(" to restore this backup to the phone."),
        ]),
        Block::Para(&[Text(
            "It is important to realize that the MainOS and Data partitions are tied together. Even though the Data partition contains most user data and installed apps, the MainOS partition contains the registry hives and other configuration data.  This means that system backup and restore must contain the contents of both partitions.",
        )]),
        Block::Para(&[Text(
            "Be aware that all stages of SecureBoot must be disabled at all times to be able to boot a custom ROM. Therefore the Backup-function also makes a backup of the EFIESP partition.",
        )]),
    ],
    &[
        Block::Heading("Build and capture"),
        Block::Para(&[Text(
            "A custom ROM can be built on a live phone and then captured to a ROM image. The phone needs to have unlocked Mass Storage mode. After you applied all changes to the phone, you should Hard Reset the phone and create a backup of the reinitialized phone at the moment it is about to perform a clean boot for the first time. When you create a backup of the phone in this state, the user will have to perform the cold-boot procedure, just as if a stock ROM was flashed to the phone.",
        )]),
        Block::Para(&[Bold(
            "Performing a Hard Reset on a phone will remove all user data including pictures, music, call history, messages and saved games.",
        )]),
        Block::Para(&[
            Bold("NOTE: "),
            Text(
                "Most changes to the file-system on the C: drive of the phone will survive a Hard Reset. If a bootloader was unlocked and Root Access was enabled, the phone will still be unlocked after a Hard Reset. However, the registry-hives are restored on Hard Reset. If you want to modify the registry permanently, you have to edit the registry-hives in this location:-",
            ),
        ]),
        Block::Code("\\Windows\\system32\\config\\REGBACK\\"),
        Block::Para(&[
            Text(
                "After a Hard Reset the backup-image of the phone may still contain dirty sectors, which can possibly even contain private data. Therefore it is best practice to clean unused sectors. You can download and install ",
            ),
            L(
                "Sysinternals SDelete",
                Link::Url("https://technet.microsoft.com/en-us/sysinternals/bb897443.aspx"),
            ),
            Text(" to clean up the images."),
        ]),
        Block::Para(&[Text(
            "Follow these steps for a complete Build and Capture:-",
        )]),
        Block::Bullets(&[
            &[Text("Make sure the phone is fully charged")],
            &[Text("Disconnect the phone from the PC")],
            &[Text("Power down the phone")],
            &[Text(
                "Press and hold Volume-Down-button and then shortly press the Power-button while still keeping the Volume-Down-button pressed until you see an exclamation-mark",
            )],
            &[Text(
                "Press in this order: Volume Up, Volume Down, Power and Volume Down",
            )],
            &[Text("The phone will reboot and show spinning gears")],
            &[Text(
                "When the phone is showing gears choose the Backup menu-item in this tool and then connect the phone to the PC",
            )],
            &[Text(
                "After a while the phone will reboot and this tool will force the phone into Flash mode",
            )],
            &[Text(
                "Choose to make a backup of separate partitions and select target-locations for the EFIESP, MainOS and Data-partition binaries",
            )],
            &[
                Text("Use "),
                L(
                    "OSFMount",
                    Link::Url("http://www.osforensics.com/tools/mount-disk-images.html"),
                ),
                Text(" to mount all three partitions in Read / Write mode"),
            ],
            &[
                Text(
                    "Assuming the partitions are mounted as drives D: E: and F: execute these commandlines: ",
                ),
                Mono("sdelete -z D:"),
                Text(", "),
                Mono("sdelete -z E:"),
                Text(", "),
                Mono("sdelete -z F:"),
            ],
            &[Text("Unmount the partitions")],
            &[Text("Create a ZIP-archive containing the three partitions")],
        ]),
    ],
    &[
        Block::Heading("Windows 10 Mobile"),
        Block::Para(&[
            Text(
                "If your phone is not officially supported to run Windows 10 Mobile, then you can follow ",
            ),
            L(
                "these steps",
                Link::Url(
                    "https://forum.xda-developers.com/windows-10-mobile/guide-win10-mobile-offline-update-t3527340",
                ),
            ),
            Text(
                " to update your phone. Keep in mind that Windows 10 Mobile may have performance issues when running on unsupported phones.",
            ),
        ]),
        Block::Subheading("Security Lock"),
        Block::Para(&[Text(
            "Windows 10 Mobile has a new security feature, which is called Security Lock. This feature is part of the NGC module (Next Generation Credentials), also known as Windows Hello. This module is responsible for storing credentials, like the Device Pincode, in a secure place. When the Device Pincode is enabled, it creates a container to store the pincode, using encryption and some system-variables (hash-codes of system-files).",
        )]),
        Block::Para(&[Text(
            "When system-files are modified, the hash-codes don't match the variables on the secure container anymore, and it will not be possible to decrypt the pincode for two hours and it will not be possible to unlock the phone during this time. The phone will show this warning: -",
        )]),
        Block::Para(&[Italic(
            "\"This device has been locked for security reasons. Connect your device to a power source for at least two hours, and then try again.\"",
        )]),
        Block::Para(&[Text(
            "Security Lock can be triggered when you previously had a pincode enabled and then disabled it later on. Disabling the pincode does not clean-up the security container. If you then Enable Root Access, the variables with hash-codes of system-files will change. As soon as you enable the pincode again, you will get the Security Lock warning. In this situation you have three options:",
        )]),
        Block::Bullets(&[
            &[
                L(
                    "Remote unlock",
                    Link::Url(
                        "https://support.microsoft.com/en-us/help/4028741/windows-unlock-your-windows-10-phone-remotely",
                    ),
                ),
                Text(" your phone"),
            ],
            &[Text("Charge your phone and reboot after two hours")],
            &[Text(
                "Or you can prevent this situation by performing a Hard Reset on the phone after having Root Access enabled. This will remove all user data including pictures, music, call history, messages and saved games!",
            )],
        ]),
    ],
    &[
        Block::Heading("Known limitations"),
        Block::Para(&[Text(
            "The problems stated in this section should be fixed in later versions of Windows Phone Internals. But it needs more time to implement the solutions.",
        )]),
        Block::Subheading("Can't unlock ROM image for Lumia's with Bootloader Spec B"),
        Block::Para(&[Text(
            "Due to the complexity of SecureBoot Hack v2, unlocking mounted ROM images is only possible for Lumia's with Bootloader Spec A. For Lumia's with bootloader Spec B you can create Custom ROM's with Root Access using the \"Build and capture\" technique, as described on the Getting started page.",
        )]),
        Block::Subheading("SecureBoot unlock v2 may occasionally fail"),
        Block::Para(&[Text(
            "On occasional the Mass Storage drivers on the PC can misbehave. In this case, the phone will be in mass storage mode, but the PC does not recognize it. This could affect the unlock process. Windows Phone Internals now has a detection-method for this behavior, but that only works on Windows 8.1 and Windows 10. So for the most stable unlock-experience, you should avoid Windows 7 or older.",
        )]),
        Block::Subheading("Sector-boundaries for custom flashing partitions"),
        Block::Para(&[Text(
            "Lumia's with Bootloader Spec B can only flash partitions on a 0x100 sector-boundary (or 0x20000 bytes-boundary). Your partition-layout should comply to this rule. When Windows Phone Internals calculates a new partition layout for a Custom ROM, the layout will automatically comply to this rule.",
        )]),
        Block::Subheading("SecureBoot Unlock v2 may fail altogether"),
        Block::Para(&[Text(
            "Some phones, namely the Lumia 535 models, may experience problems during the unlock process. The first part of the unlock succeeds, but when the phone is being switched to Mass Storage Mode, it is not able to find a working Flashing Profile anymore. This issue is under investigation.",
        )]),
        Block::Subheading("Windows Phone Internals often tries to find a flashing profile"),
        Block::Para(&[Text(
            "When you try to unlock or relock a phone with a non-supported OS version, then you will need to provide a donor-FFU with a supported OS-version. When unlocking or relocking the phone, modifications will be made to the phone, which may also cause the existing flashing-profile to become invalid. In this case Windown Phone Internals may need to search for a new flashing profile during any unlock- or relock-attempt.",
        )]),
        Block::Subheading("Support for single phone"),
        Block::Para(&[Text(
            "Windows Phone Internals supports only one single connected phone at a time. When multiple phones are connected, Windows Phone Internals can start showing unexpected and unstable behaviour. This port follows one phone at a time as well; when several are plugged in, it asks which one to work with.",
        )]),
    ],
];

/// The disclaimer that has to be accepted at the first start.
pub const DISCLAIMER: &[Block] = &[
    Block::Heading("Disclaimer and warning!"),
    Block::Para(&[Text(
        "This software is licensed \"as-is\". You bear the risk of using it. The developer gives no express warranties, guarantees or conditions. To the extent permitted under your local laws, the developer excludes the implied warranties of merchantability, fitness for a particular purpose and non-infringement. In no event shall the developer be liable for any claim, damages or other liability, whether in an action of contract, tort or otherwise, arising from, out of or in connection with the software or the use or other dealings in the software. If you use this software, you accept this disclaimer. If you don't want to accept this disclaimer, then don't use the software.",
    )]),
    Block::Para(&[Text(
        "This software is a \"proof of concept\" tool which uses dangerous and largely untested techniques on Windows Phones (\"Target Devices\"). By using this tool the target device may start showing unstable behavior and crashes. There is significant and real potential that irreversible permanent damage will occur on some devices. As such this tool must only be used against target devices which it is acceptable for such damage to occur (for example retired devices used only for test purposes). This tool should not be used against target devices, which are intended as your primary means of telecommunications, because in some circumstances you may not be able to place calls (including calls for emergency services), or you may experience increased data charges. Use of this tool may void the warranty of any chosen target device.",
    )]),
    Block::Para(&[Text(
        "Your data is not safe and you may experience data loss! This software can disable important security features of the target devices, which makes your data, including personal images and documents, more accessible to other individuals. You should therefore be aware that you don't keep any sensitive or personal material on the target devices.",
    )]),
    Block::Para(&[Text(
        "This software may only be used for research purposes for gaining a more comprehensive understanding of your target device. It is your responsibility to ensure that this software is not used in a manner which is unlawful.",
    )]),
    Block::Para(&[Text(
        "This software shares how custom flashes go with other users: the phone type, the platform ID, the firmware versions, the flashing settings and the result, with a random number for this computer. No serial number, IMEI or product code is sent. This is on by default. You can turn it off on the Download page, where you also see what is sent. The software also looks up the flashing profiles that others shared, by the platform ID and the firmware versions. It does that also when sharing is off.",
    )]),
];

/// The About screen. The version line comes from [`version`].
pub const ABOUT: &[Block] = &[
    Block::Heading("Windows Phone Internals"),
    Block::Para(&[Text("Copyright © 2014 - 2023 by Heathcliff74")]),
    Block::Para(&[
        Text("This build is from a fork maintained by Dávid Balatoni: "),
        L(
            "github.com/balcsida/WPinternals",
            Link::Url("https://github.com/balcsida/WPinternals"),
        ),
        Text(". Please report problems with it there, not to the original project."),
    ]),
    Block::Para(&[
        Text("Firmware and emergency files are provided by "),
        L("LumiaDB", Link::Url("https://lumiadb.com")),
        Text(", a community archive of the Lumia firmware that Microsoft no longer hosts."),
    ]),
    Block::Para(&[Text(
        "Many thanks to p-artman and ZecosMAX for the USB transfer and Spec B unlock fixes, to Gustave Monce for the Patcher fix, and to chaoso85, pedrolamas, olivia1246, AppleInternal, Pinguin2001, quinten802, wojangamesuper-sketch, kristibektashi and marshift, whose forks and pull requests this fork builds on.",
    )]),
    Block::Para(&[Text(
        "Many thanks to the ATF Team and the Smart GSM Team for supplying JTAG and test equipment.",
    )]),
    Block::Para(&[Text(
        "Many thanks to X-Shadow, Justin Angel, Joseph Manzy, Jeremy Sinclair, Vlad Slavskiy and Hikari Calyx for supplying test-phones.",
    )]),
    Block::Para(&[Text(
        "Many thanks to X-Shadow, Cotulla, Rafael Rivera, Ultrashot and Gustave Monce for having enlighting discussions about Windows Mobile.",
    )]),
    Block::Para(&[Text(
        "The original program for Windows used WinUSBNet by Thomas Bleeker, Prism by Microsoft patterns & practices, the 7-zip LZMA SDK by Igor Pavlov and DiscUtils by Kenneth Bell.",
    )]),
];

/// The version line of the About screen.
pub fn version() -> String {
    format!(
        "Version {} (Rust port, {} on {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// What the Flash screen says about flashing MMOS.
pub const MMOS_NOT_AVAILABLE: &str = "Flashing an MMOS image (secwim) is not available in this \
    version. Use the original program for it.";

/// What the Unlock bootloader page of the original says about SecureBoot
/// Unlock V2, with its warnings, as label and text.
pub const UNLOCK_V2: &str = "To unlock this phone you need Windows Phone Internals SecureBoot \
    Unlock V2. To flash this to the phone Windows Phone Internals needs to have a \"Flashing \
    Profile\". If you unlock or flash this phone for the first time, Windows Phone Internals will \
    try to find the flashing profile. During this phase your phone will start to reboot a couple \
    of times. This may look weird, but it is expected behavior. When a flashing profile is found, \
    it is saved. After that Windows Phone Internals will flash an unlocked bootloader.";

/// The warnings of SecureBoot Unlock V2.
pub const UNLOCK_V2_WARNINGS: [&str; 4] = [
    "While looking for a Flashing Profile, the phone will be rebooted through different modes. \
     The phone will also enter Emergency Download Mode. Windows Phone Internals will use the \
     Emergency Programmer to run faster through the process. If you haven't added the Emergency \
     Programmer for the target phone to the repository yet, you can still do so on the Download \
     page. If you don't have an Emergency Programmer for the phone and you still choose to \
     continue, the phone may pause for up to 30 seconds between reboots. Some phone models may \
     not even reboot at all without an Emergency Programmer. In this case you need to manually \
     reboot the phone, when it hangs after an attempt to find the Flashing Profile. Reboot the \
     phone by pressing and holding the power-button until the phone vibrates.",
    "Some Windows 10 based phones need additional modifications to be able to boot properly \
     after the bootloader is unlocked. The patches will be applied automatically if the OS on the \
     phone is on a supported version. In case the phone doesn't boot properly, you can still \
     enter Mass Storage Mode if you want. To boot properly again, restore the bootloader. You can \
     update to a supported OS version and try again after that.",
    "The unlock sequence for Lumia's with bootloader spec B depends on a certain \"Boot order\". \
     Right after a Full Flash or right after you relocked a phone, this boot order is different. \
     When you flash an FFU, you can interrupt the boot immediately, before it has completed its \
     first boot. If you would then try to unlock the bootloader, this will fail halfway. This \
     problem will be detected and the changes will be rolled back. A simple reboot will solve the \
     problem; the boot order is restored. After that you can start the unlock sequence again.",
    "A phone with \"Device encryption\" turned on cannot be unlocked. Turn it off in the settings \
     of the phone first, and wait until the phone is done decrypting. Windows Phone Internals can \
     only see that a phone is encrypted when the unlock is halfway. It then puts the phone back \
     as it was.",
];

/// What the original says about SecureBoot Unlock V1.
pub const UNLOCK_V1: &str = "When you unlock the bootloader, Windows Phone Internals will also \
    need an original FFU file for this phone, to extract some data from it. You should also select \
    a folder where you have Lumia Emergency Flash Loaders. This tool will try to select the Loader \
    that is suitable for your phone.";

/// What the original says about the engineering SBL3.
pub const SBL3: &str = "You can optionally select an image that contains the SBL3 partition of an \
    engineering phone. This is for the purpose of unlocking Mass Storage Mode. This mode is not \
    implemented in the retail versions of the SBL3 partition. You can select an FFU-image or \
    raw-image. This tool will try to extract the partition. SBL3 also contains hardware-profiles. \
    So it is not possible to exchange SBL3 partitions from different CPU's or OEM's! Verify that \
    the SBL3 you select was originally meant for a phone from the same OEM and it has the same \
    CPU as your target device! Flashing a wrong SBL3 will harm your phone!";

/// What the original says when the profile FFU has an OS that the unlock
/// does not support.
pub const DONOR_NEEDED: &str = "The FFU-image you selected does not have a supported OS-version. \
    Windows Phone Internals needs to extract files from a supported OS-version. You need to select \
    such donor-FFU. If necessary, you can select an FFU-image for a different model.";

/// What the Restore bootloader page of the original says.
pub const RESTORE_BOOT: &str = "You can use this function to restore the boot partitions to their \
    original state or to repair corrupted boot partitions. If your phone currently has Root \
    Access, then first disable Root Access before you restore the bootloader! If your bootloader \
    is currently unlocked, the bootloader will be restored to its original state and the phone \
    will boot normally. If you are trying to repair a corrupted bootloader, afterwards the phone \
    will probably remain in Flash-mode. From there on, you can only flash a stock ROM. This will \
    erase all you apps, data and settings.";

/// What the original says about restoring SecureBoot (Spec B).
pub const RESTORE_SECURE_BOOT: &str = "During the process of restoring SecureBoot, the phone will \
    be switched to Mass Storage mode. After that the phone must be rebooted. You will be \
    notified. You will need to reboot the phone manually at that stage, because it cannot be done \
    programmatically. After you reboot the phone, the relock procedure will continue \
    automatically.";

/// What the Enable Root Access page of the original says about the phone.
pub const ROOT_ON_PHONE: &str = "Before you can enable Root Access directly on the phone, you \
    need to have Mass Storage mode unlocked first. Make sure you don't have any Windows Phone \
    disks or partitions mounted before you continue to Mass Storage Mode. Not all OS versions are \
    supported. The OS version will verified after the phone is switched to Mass Storage mode.";

/// What it says about ROM images.
pub const ROOT_ON_IMAGES: &str = "In some cases you may want to unlock a ROM image, instead of \
    enabling Root Access directly on the phone. For example, if you were not able to unlock Mass \
    Storage mode on the phone, or when you want to prepare a ROM image for later use. Dump the \
    EFIESP and MainOS partitions from an FFU file on the Dump page. Select the dumped images here, \
    or mount them with a tool like OSFMount and select the mounted folders. After the images are \
    unlocked, unmount them and flash them to the phone on the Flash page. Unlocking the EFIESP \
    partition is something you typically need to do only once. Note that the EFIESP partition \
    contains model-specific data for your phone! So you need to make sure that you dump EFIESP \
    partition from an FFU file that is meant specifically for your phone.";

/// The warning about ROM images and Spec B.
pub const IMAGES_SPEC_A_ONLY: &str = "Due to the complexity of SecureBoot Hack v2, unlocking \
    mounted ROM images is only possible for Lumia's with bootloader Spec A. For Lumia's with \
    bootloader Spec B you can create Custom ROM's with Root Access using the \"Build and capture\" \
    technique.";

/// What the Disable Root Access page of the original says.
pub const UNDO_ROOT: &str = "If you want to disable Root Access directly on the phone, Mass \
    Storage mode must have been unlocked. Make sure you don't have any Windows Phone disks or \
    partitions mounted before you continue to Mass Storage Mode.";

/// Its warning.
pub const UNDO_ROOT_WARNING: &str = "If you flashed a Custom ROM with Root Access enabled, or if \
    you performed a Hard Reset while Root Access was still enabled, then the phone may not boot \
    properly anymore, after you disabled Root Access. In this case you should perform another \
    Hard Reset to solve the problem. A Hard Reset will erase all Apps, Settings, Photo's and other \
    data from the phone!";

/// What the Backup page of the original says before the backups in mass
/// storage mode.
pub const BACKUP_MASS_STORAGE: &str = "Before you can make a backup of the phone, you need to have \
    Mass Storage mode unlocked on the phone first. Make sure you don't have any Windows Phone \
    disks or partitions mounted before you continue to Mass Storage Mode. While in Mass Storage \
    Mode, the phone-battery will not charge. Creating a backup of the phone in Mass Storage Mode \
    will even drain your battery quite fast. Before you continue, make sure the phone is fully \
    charged, or else the phone may reboot before the backup is complete.";

/// What it says about separate partitions.
pub const BACKUP_SEPARATE: &str = "When you experiment with the OS or flash Custom ROM's you can \
    make a backup of the MainOS partition and Data partition, so you can revert to an earlier \
    state. Remember that the MainOS partition and Data partition are tied together. So you always \
    need to backup or restore the MainOS partition and Data partition together. Select one or more \
    target-files for backup.";

/// What the Flash page of the original says about a custom ROM.
pub const CUSTOM_ROM: &str = "A Custom ROM typically contains an unlocked EFIESP partition and an \
    uninitialized MainOS partition and Data partition. If you have a phone with a Bootloader Spec \
    B, you can flash the Custom ROM straight to the phone. If you have a phone with Bootloader \
    Spec A, your bootloader needs to be unlocked before you can flash a Custom ROM or restore a \
    backup. A Custom ROM can be created based on a backup of a live phone, or you can dump these \
    partitions from an original FFU file, which can then be customized. After a Custom ROM is \
    flashed, all apps, data and settings are be removed from the phone!";

/// Its note.
pub const CUSTOM_ROM_NOTE: &str = "Flashing a Custom ROM usually takes a lot of time, especially \
    on phones with Bootloader Spec B! Be sure that the battery of your phone is properly charged \
    before you start flashing a Custom ROM.";

/// What it says about separate partitions.
pub const FLASH_SEPARATE: &str = "To flash separate partitions, your bootloader needs to be \
    unlocked. You can flash an unlocked EFIESP partition, which you typically need to do only \
    once. Make sure you flash an EFIESP partition for exact model of the phone because this \
    partition contains model-specific information. After that you can flash an unlocked MainOS \
    partition or custom ROM as often as you want. Remember that the MainOS partition and Data \
    partition are tied together, so you need to flash both partitions together. When these \
    partitions are flashed, all apps, data and settings are removed from the phone!";

/// What the Download page of the original says about its downloads.
pub const DOWNLOAD: &str = "Files provided by LumiaDB (lumiadb.com), a community archive of the \
    Lumia firmware that Microsoft no longer hosts. When you choose \"Download all\", Windows \
    Phone Internals will download the newest FFU-file for the product code and the emergency \
    files for your phone, and add them to the repository. Use \"Search\" to choose another \
    FFU-file yourself.";

/// Where the product type and the product code of the Download page come
/// from. The original restarts the phone to read them; this program does not.
pub const DOWNLOAD_FIELDS: &str = "Both are filled in from the connected phone when it has told \
    them (see Info); the phone is not switched to another mode for it. You can always type \
    them: they are on the label of the phone. Without a product code the search lists every \
    FFU-file that is known for the product type.";

/// What a partial download of an FFU image is.
pub const DOWNLOAD_PARTIAL: &str = "Only the roughly 20 to 30 MB that unlocking and Mass \
    Storage mode need are downloaded, not the whole image of more than a GB. That is not enough \
    to restore the phone.";

/// Why a phone with the older boot loader gets no root access after an
/// unlock with its own SBL3. Asked for mass storage mode, such a phone fell
/// to emergency download mode (a Lumia 820, 2026-12-15).
pub const ROOT_NEEDS_ENGINEERING_SBL3: &str = "Root access needs mass storage mode. A phone \
    with the older boot loader (Bootloader Spec A) only has it after an unlock with an \
    engineering SBL3, and this unlock used the phone's own SBL3. Asked for mass storage mode, \
    such a phone stops answering until it is restarted by hand.";

/// The end of the unlock check for a phone that this tool unlocked before.
pub const UNLOCKED_ALREADY: &str = "The boot loader of this phone is unlocked already. \
    Unlocking it again is only needed when the earlier unlock was damaged.";

/// Added for an older phone without an engineering SBL3 in sight.
pub const UNLOCK_AGAIN_SAME_SBL3: &str = "Without an engineering SBL3 it writes the same boot \
    loaders again.";

/// What the assistants say about this program on their confirmation step.
pub const NEW_PORT: &str = "This program is a new port of Windows Phone Internals. It was \
    tried on only a few real phones so far.";

/// What to do when no complete FFU image of the phone is at hand, in the
/// interfaces: the command line tells its own command.
pub const RECOVERY_FFU_REMEDY: &str = "If a step after the first one fails, the phone may only \
    start Windows again after its stock FFU image is flashed in flash mode. Get the complete \
    image first: on the Get firmware page, untick \"Download only the needed part of an \
    FFU-file\".";

/// What the unlock check says about an older phone that this tool unlocked
/// with its own SBL3.
pub const UNLOCKED_WITHOUT_ENGINEERING_SBL3: &str = "It was unlocked without an engineering \
    SBL3, so it has no mass storage mode, and root access needs that mode. Unlocking it again \
    with an engineering SBL3 gives it the mode: choose one on the Unlock page of the Advanced \
    view.";

/// Why the root access page does not start on an older phone that this tool
/// unlocked with its own SBL3.
pub const NO_ROOT_ON_THIS_PHONE: &str = "Root access needs mass storage mode, and this phone \
    has none: it was unlocked without an engineering SBL3. Unlock it again with one first: \
    choose it on the Unlock page of the Advanced view.";

/// What the root access page says about a phone with the older boot loader.
pub const ROOT_ON_SPEC_A: &str = "This phone has the older boot loader (Bootloader Spec A). \
    Root access needs mass storage mode, which such a phone only has when it was unlocked with \
    an engineering SBL3. The program looks at the partition table of the phone first, and stops \
    without asking for mass storage mode when the unlock did not use one.";

/// The box about sharing flashing results: on the Download page, and
/// before a custom flash that uses a flashing profile.
pub const SHARE_FLASH_RESULTS: &str = "Share how custom flashes go on my phone";

/// What sharing flashing results is for.
pub const SHARE_FLASH_RESULTS_WHY: &str = "Finding the flashing profile of a phone takes many \
    tries, and every try restarts the phone. When people share the profiles that worked, the \
    next person with the same phone firmware can skip that search. No serial number, IMEI or \
    product code is sent. This is on by default; untick it and no \
    results are sent. Shared profiles are still looked up then, which sends the platform ID and \
    the firmware versions.";

/// The line about sharing in the question before an unlock with a custom flash.
pub const SHARE_FLASH_RESULTS_NOTICE: &str = "How the custom flash goes is shared, without serial \
    number or IMEI, to help others with the same phone. You can turn this off on the Download page.";

/// What is sent when flashing results are shared.
pub const SHARE_FLASH_RESULTS_SENT: [&str; 4] = [
    "To look up a profile, also when the box is not ticked: the platform ID of the phone and the firmware versions of the phone \
     and of the FFU-file.",
    "After each custom flash: the phone type (like RM-1045), the platform ID, both firmware \
     versions, the flashing settings that were used, whether the flash got through, how many \
     chunks it wrote, the version of this program and a random number that tells the reports of \
     this computer from those of others.",
    "It goes to https://wpinternals-flash-profiles.balcsida.workers.dev. The service keeps a \
     keyed hash of the network a report came from, to count from how many networks a profile \
     was confirmed. It does not keep the address.",
    "No serial number, IMEI, product code, file or anything from the storage of the phone is \
     sent.",
];

/// What the Download page says about the repository.
pub const REPOSITORY: &str = "The repository is the list of files that this program knows: FFU \
    images (the profile FFU of an unlock and the donor FFU are taken from it), Test Mode packages \
    (Secure WIM) for label mode, and emergency programmers. Adding a file lists it; removing it \
    takes it off the list and leaves the file where it is.";
