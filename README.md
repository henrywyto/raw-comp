# cr3pack

Shrinks Canon CR3 raw files in two ways. Tuned for the EOS R10; other CR3 cameras work too.

| | `pack` (lossless) | `dng` (lossy) |
|---|---|---|
| Saved on R10 test photos | 13% | 66%, or 75% with `--smaller` |
| Quality | identical, byte for byte | about 1% more noise (4% with `--smaller`) |
| Opens in RapidRAW | no, unpack first | yes, version 1.7.2 or later |
| Can the CR3 be rebuilt? | yes | no |

## Compact DNG for RapidRAW

    cr3pack dng PHOTOS -o SMALL              recommended setting
    cr3pack dng PHOTOS -o SMALL --smaller    smaller files, slightly more noise

- It measures the sensor noise in each photo and rounds raw values by half of it. Resolution,
  the colour mosaic, white balance, lens and shooting data are kept, so you edit it as a raw.
- Edits saved by RapidRAW next to the CR3 (`.rrdata` files) are copied for the DNG.
- Dropped: the full-size camera JPEG, the hidden second raw and Canon's private maker notes.
- If the camera used Auto Lighting Optimizer or Highlight Tone Priority, the DNG carries a
  brightness value that matches RapidRAW's default settings. If you changed RapidRAW's baseline
  exposure, such photos can open slightly brighter or darker than the CR3 did.
- Photos already shot as C-RAW gain much less, and burst or dual pixel files are refused.
- The files use JPEG XL (DNG 1.7). Older software may not open them.
- **This is permanent.** Try a few photos in RapidRAW before you delete any CR3.

## Download

Get the file for your machine from the [releases page](https://github.com/henrywyto/raw-comp/releases)
and unpack it.

| Machine | File |
|---|---|
| Windows PC | `cr3pack-windows-x86_64.zip` |
| Mac, M1 or newer | `cr3pack-mac-apple-silicon.tar.gz` |
| Mac, Intel | `cr3pack-mac-intel.tar.gz` |
| Linux, or Intel/AMD NAS | `cr3pack-linux-x86_64.tar.gz` |
| ARM NAS (64-bit) | `cr3pack-linux-arm64.tar.gz` |

The Mac builds are not signed by Apple, so macOS may ask you to allow the program in
Privacy & Security. Try one photo first and compare the restored file with the original.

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

## Lossless results on three public R10 samples

| File | CR3 | cr3pack | Saved |
|---|---|---|---|
| IMG_4276 | 31.0 MB | 26.9 MB | 13.3% |
| IMG_4279 | 41.5 MB | 36.6 MB | 11.7% |
| IMG_4361 | 30.2 MB | 25.8 MB | 14.6% |
| Total | 102.6 MB | 89.3 MB | 13.0% |

For comparison, `xz` and `zstd -19` save 0.8% on the same files.

Packing took about 20 s per photo and unpacking about 11 s, on two cloud processor cores.
It used up to about 375 MB of memory in testing.

## How the lossless mode works

1. Canon's CRX coding is undone to get the exact sample values. The original stream can be
   rebuilt from them bit for bit. If a file ever fails that check, that part is stored as is.
2. Each pixel is predicted from its neighbours in all four colour planes by least squares that
   keeps adapting to the image. What is left is coded with a range coder whose noise model
   follows local detail and brightness.
3. The R10 also stores a small second raw. It is a scaled copy of the main one, so only tiny
   corrections to Canon's scaling filter are kept: about 0.15 MB instead of 1.5 to 2 MB.
4. The embedded JPEGs are repacked losslessly with Lepton, the metadata with Brotli.

C-RAW files are supported: their wavelet coefficients are recoded in the same way.

The archive layout is described at the top of `src/archive.rs`.

## Build from source

Install the current stable Rust, then run `cargo build --release`. `cargo test --release` needs no photos.

## Making a release

1. Change `version` in `Cargo.toml`, run `cargo build` to update `Cargo.lock`, and commit both.
2. Tag that commit and push the tag:

       git tag v0.2.0
       git push origin v0.2.0

The workflow in `.github/workflows/release.yml` tests and builds every platform, then publishes
the downloads with checksums. It stops if the tag and `Cargo.toml` disagree.

## Credits and licence

AGPL-3.0, because the JPEG XL encoder (`jxl-encoder` by Imazen, based on libjxl) uses it.
DNG reading and writing: `rawler` from dnglab (LGPL-2.1), the library RapidRAW uses. The copy in
`vendor/rawler` has small changes, marked "CHANGED for cr3pack". The CRX coding in `src/crx.rs`
follows LibRaw's decoder by Alexey Danilchenko (LGPL-2.1) and Laurent Clévy's CR3 format notes.
Test photos: raw.pixls.us and public GitHub repositories.
