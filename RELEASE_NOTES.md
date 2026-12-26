The first release: smaller Canon CR3 photos, with an app and a command line tool.
Tested with photos from the EOS R10.

| Format | Typical saving | |
|---|---|---|
| Compact | 63% | A DNG that opens directly, with about 1% more noise |
| Smaller | 73% | A DNG that opens directly, with about 4% more noise |
| Exact | 20% | A DNG that opens directly, with every pixel value unchanged |
| Archive | 17% | Restores the identical CR3, byte for byte |

- **App** (`cr3pack-app`): drop in a folder, choose a format and convert. Light, dark and Liquid Glass looks.
- **Command line** (`cr3pack`): the same conversions, for a NAS or scripts.
- Canon's camera and lens details are kept in the DNGs.

**Before you delete any originals:** only Archive files can be turned back into a CR3. Try a few photos in your
editor first.

The programs are not signed, so Windows and macOS may warn you the first time you open them.
The app has been run on Linux. On Windows and Mac it has only been built and has not been tried yet.
