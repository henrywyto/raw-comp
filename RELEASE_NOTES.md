Installers for Windows, Mac and Fedora. The conversions are the same as in 0.4.0.

| Computer | File |
|---|---|
| Windows 10 or later | `cr3pack-windows-x86_64-setup.exe` |
| Mac, M1 or newer | `cr3pack-mac-apple-silicon.dmg` |
| Mac, Intel | `cr3pack-mac-intel.dmg` |
| Fedora | `cr3pack-fedora-x86_64.rpm`, or `arm64` |
| Other Linux, or a NAS | `cr3pack-linux-x86_64.tar.gz`, or `arm64` |
| Windows, without installing | `cr3pack-windows-x86_64.zip` |

- The programs are not signed. On Windows, choose **More info**, then **Run anyway**. On a Mac, open it once,
  then go to **System Settings > Privacy & Security** and choose **Open Anyway**.
- On Fedora: `sudo dnf install ./cr3pack-fedora-x86_64.rpm`
- The app has an icon, and the Windows version no longer needs Microsoft's C++ runtime.
- Each installer is now installed and opened on a test machine before release.

**Before you delete any originals:** only Archive files can be turned back into a CR3. Try a few photos in your
editor first.
