# cr3pack

Shrinks Canon CR3 raw files in two ways. Tuned for the EOS R10; other CR3 cameras work too.

| | `pack` (lossless) | `dng` (lossy) |
|---|---|---|
| Saved on eight R10 test photos | 12-27%, average 17% | 54-74%, average 63%, or 73% with `--smaller` |
| Quality | identical, byte for byte | about 1% more noise (4% with `--smaller`) |
| Opens in RapidRAW | no, unpack first | yes, version 1.7.2 or later |
| Can the CR3 be rebuilt? | yes | no |

## The app

Open cr3pack, drop in a folder and press the green button.

- Click photos to leave them out. Hold Shift to change a whole run of them.
- Each photo shows its size before and after.
- **Restore** unpacks or checks archives made with the Archive format.
- The **...** menu has the light, dark and Liquid Glass looks. **Copy as a command** there gives you the same job for the command line.
- Your originals are never changed or deleted.

The app and the command line run the same code and write identical files. A NAS without a
screen only needs `cr3pack`.

## Compact DNG for RapidRAW

    cr3pack dng PHOTOS -o SMALL              recommended setting
    cr3pack dng PHOTOS -o SMALL --smaller    smaller files, slightly more noise

- It measures the sensor noise in each photo and rounds raw values by half of it. Resolution,
  the colour mosaic, white balance, lens and shooting data are kept, so you edit it as a raw.
- Edits saved by RapidRAW next to the CR3 (`.rrdata` files) are copied for the DNG.
- `--exact` keeps every raw value unchanged and still opens directly. It saved 20% on average.
- Dropped: the masked sensor border, the full-size camera JPEG and the hidden second raw.
- Metadata is kept: shooting data, lens, dates, GPS, star rating, copyright, and Canon's maker
  notes (focus points, Picture Style and so on), which ExifTool can read from the DNG.
- If the camera used Auto Lighting Optimizer or Highlight Tone Priority, the DNG carries a
  brightness value that matches RapidRAW's default settings. If you changed RapidRAW's baseline
  exposure, such photos can open slightly brighter or darker than the CR3 did.
- Photos already shot as C-RAW gain much less, and burst or dual pixel files are refused.
- The files use JPEG XL (DNG 1.7). Older software may not open them.
- **This is permanent.** Try a few photos in RapidRAW before you delete any CR3.

## Download

From the [releases page](https://github.com/henrywyto/raw-comp/releases/latest):

| Machine | File |
|---|---|
| Windows 10 or later | `cr3pack-windows-x86_64-setup.exe` |
| Mac, M1 or newer | `cr3pack-mac-apple-silicon.dmg` |
| Mac, Intel | `cr3pack-mac-intel.dmg` |
| Fedora | `cr3pack-fedora-x86_64.rpm` or `cr3pack-fedora-arm64.rpm` |
| Other Linux, or a NAS | `cr3pack-linux-x86_64.tar.gz` or `cr3pack-linux-arm64.tar.gz` |
| Windows, without installing | `cr3pack-windows-x86_64.zip` |

- **Windows:** the installer needs no administrator password. The programs are not signed, so if
  Windows shows a warning, choose **More info**, then **Run anyway**.
- **Mac:** open the disk image and drag cr3pack to Applications. The first time, macOS blocks it because
  it is not signed. Open **System Settings > Privacy & Security** and choose **Open Anyway**.
- **Fedora:** `sudo dnf install ./cr3pack-fedora-x86_64.rpm`

Every download holds the app and the command line tool. On a Mac the tool is
`/Applications/cr3pack.app/Contents/MacOS/cr3pack`.

Try one photo first and compare the restored file with the original.

## Lossless archive

    cr3pack pack   PHOTOS -o ARCHIVE     compress a folder and its subfolders
    cr3pack verify ARCHIVE               test every archive, writing nothing
    cr3pack unpack ARCHIVE -o RESTORED   rebuild the original CR3 files

- `-j 2` limits it to two processor threads. `-v` shows where the savings come from.
- Interrupted? Run the same command again. Finished files are skipped.
- It never deletes or changes your CR3 files. Delete them yourself after `verify` passes.
- Photo apps cannot open `.cr3p` files. Unpack them first.

## Safety

- Every archive is fully restored in memory and compared with the original before it is saved.
- Each archive holds a SHA-256 checksum of the original. Unpacking stops if it does not match.
- Damage is detected, not repaired: a damaged archive cannot be restored. Keep a second copy.
- Keep a copy of the program and this source code with your archives. You need them to unpack.
- Edits stored in `.xmp` sidecar files are not touched. Copy those separately.

## Results on eight R10 photos

| Photo | CR3 | `pack` | `dng --exact` | `dng` | `dng --smaller` |
|---|---|---|---|---|---|
| ISO 640 | 33.8 MB | 24.7 MB (27%) | 25.7 MB (24%) | 12.5 MB (63%) | 9.5 MB (72%) |
| ISO 400 | 30.4 MB | 23.7 MB (22%) | 23.5 MB (23%) | 12.4 MB (59%) | 9.3 MB (69%) |
| ISO 500 | 23.3 MB | 19.8 MB (15%) | 19.1 MB (18%) | 10.7 MB (54%) | 7.7 MB (67%) |
| ISO 4000 | 23.9 MB | 20.7 MB (14%) | 18.6 MB (22%) | 7.1 MB (71%) | 5.3 MB (78%) |
| ISO 250 | 28.8 MB | 24.6 MB (15%) | 22.9 MB (21%) | 12.5 MB (57%) | 9.4 MB (67%) |
| ISO 1600 | 31.0 MB | 26.9 MB (13%) | 25.7 MB (17%) | 10.1 MB (67%) | 7.3 MB (77%) |
| ISO 32000 | 41.5 MB | 36.6 MB (12%) | 33.3 MB (20%) | 10.9 MB (74%) | 8.0 MB (81%) |
| ISO 200 | 30.2 MB | 25.8 MB (15%) | 24.9 MB (17%) | 12.6 MB (58%) | 9.5 MB (68%) |
| **Saved overall** | | **17%** | **20%** | **63%** | **73%** |

For comparison, `xz` and `zstd -19` save 0.8% on the three public samples (the last three rows).

Packing takes about 20 s per photo and unpacking about 11 s, on two cloud processor cores.

## How the lossless mode works

1. Canon's CRX coding is undone to get the exact sample values. The original stream can be
   rebuilt from them bit for bit. If a file ever fails that check, that part is stored as is.
2. Each pixel is predicted from its neighbours in all four colour planes by least squares that
   keeps adapting to the image. What is left is coded with a range coder whose noise model
   follows local detail and brightness.
3. At some ISO settings (400 and 640 in the test photos) the R10 records coarser steps than
   14 bits, then multiplies every sensor column by its own gain. The tool measures those gains,
   follows them down the frame and stores the step number instead of the full value. This alone
   made ISO 640 raw data 16% smaller. Clipped areas cost one cheap yes/no per pixel.
4. The R10 also stores a small second raw. It is a scaled copy of the main one, so only tiny
   corrections to Canon's scaling filter are kept: about 0.15 MB instead of 1.5 to 2 MB.
5. The embedded JPEGs are repacked losslessly with Lepton, the metadata with Brotli.

C-RAW files are supported: their wavelet coefficients are recoded in the same way.

Archives made by version 0.2 can still be unpacked. The archive layout is described at the top of `src/archive.rs`.

## Build from source

Install the current stable Rust, then run `cargo build --release`. Add `--features app` for the app. `cargo test --release` needs no photos.

## Making a release

1. Change `version` in `Cargo.toml` and run `cargo build` to update `Cargo.lock`.
2. Describe what's new in `RELEASE_NOTES.md`.
3. Push both to `main`.

The workflow in `.github/workflows/release.yml` tests and builds every platform. If they all pass and
that version has no tag yet, it creates the tag and publishes the downloads with checksums.
Other pushes are only tested.

## Credits and licence

AGPL-3.0, because the JPEG XL encoder (`jxl-encoder` by Imazen, based on libjxl) uses it.
DNG reading and writing: `rawler` from dnglab (LGPL-2.1), the library RapidRAW uses. The copy in
`vendor/rawler` has small changes, marked "CHANGED for cr3pack". The CRX coding in `src/crx.rs`
follows LibRaw's decoder by Alexey Danilchenko (LGPL-2.1) and Laurent Clévy's CR3 format notes.
The app uses egui (MIT or Apache-2.0) and the Barlow typeface (OFL). Its Liquid Glass look follows the lens maths of
[AndroidLiquidGlass](https://github.com/Kyant0/AndroidLiquidGlass) by Kyant (Apache-2.0).
Test photos: raw.pixls.us and public GitHub repositories.
