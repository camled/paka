# Paka

A fast file archiver for Windows, with its own `.paka` format built on [zstd](https://github.com/facebook/zstd) and
[LZMA2](https://tukaani.org/xz/).

Paka packs files and folders on every processor core, and works out by itself how to compress each part of them.

## Why Paka

- **No settings to guess.** Most archivers ask for a method and a level up front and pack everything with them:
  a database dump, a folder of source code and a pile of photos alike. Paka picks the codec and its setting for
  every block, from what the block holds, how fast the disk gives it and how fast the computer compresses at the
  moment. All you choose is how much time a smaller archive is worth: Fast, Normal, Good or Strong.
- **It learns as it packs.** Paka does not trust a table made for an average computer and average data: it
  measures what each setting really gives on blocks like the one at hand, and corrects itself block by block.
- **Small archives come out small.** A few seconds of packing feel no longer than none, so Paka spends them on a
  smaller archive, whichever preset packs it.
- **A slow disk costs nothing.** Where the cores would wait for the disk anyway, they spend that time on stronger
  compression; on a fast disk Paka picks faster settings instead.
- **Large archives open at once.** The index sits at the end of the archive: listing and searching read only it,
  and extracting one file reads only the blocks that hold it, not everything stored before it, as a `.tar.gz`
  or a solid archive needs.
- **Every copy stored once.** Files with the same contents take the space of one, and so do parts that files
  share, such as the files an installer package holds or two versions of one log, however far apart they lie in
  the archive.
- **Drag files straight out** to the Explorer: they come from the archive with no temporary copy.
- **It stays out of the way.** Paka runs at low priority, so the computer stays as quick to use as before, and
  on an idle one packing goes just as fast.
- **Free and open**, under the MIT license.

## Compared with 7-Zip

Archive size and packing time on a 24-thread Intel Core Ultra 7, data read from the system cache, archives written
to a RAM disk; 7-Zip 26.02 with its default `.7z` settings of each level, Paka with its default threads at normal
priority. The median of two or three runs. Each Paka preset stands beside the 7-Zip level of a like name or place.

| Data | Paka Fast | 7-Zip 3 (Fast) | Paka Normal | 7-Zip 5 (Normal) | Paka Good | 7-Zip 7 (Maximum) | Paka Strong | 7-Zip 9 (Ultra) |
|---|---|---|---|---|---|---|---|---|
| Source code of 720 libraries, 1.0 GiB | 80.4 MiB, 6.1 s | 89.7 MiB, 4.6 s | 71.8 MiB, 12 s | 72.4 MiB, 21 s | 68.5 MiB, 16 s | 62.7 MiB, 42 s | 68.5 MiB, 16 s | 62.3 MiB, 44 s |
| Android app with its build, 251 MiB | 23.9 MiB, 3.5 s | 41.1 MiB, 1.4 s | 23.1 MiB, 7.6 s | 35.1 MiB, 10 s | 23.1 MiB, 7.6 s | 22.1 MiB, 24 s | 23.1 MiB, 7.6 s | 22.1 MiB, 24 s |
| .NET solution with its builds, 1.8 GiB | 325 MiB, 3.0 s | 423 MiB, 12 s | 288 MiB, 12 s | 331 MiB, 41 s | 287 MiB, 12 s | 283 MiB, 86 s | 264 MiB, 18 s | 275 MiB, 86 s |
| Rust project with its builds, 4.5 GiB | 785 MiB, 3.8 s | 957 MiB, 16 s | 560 MiB, 12 s | 606 MiB, 64 s | 512 MiB, 22 s | 471 MiB, 116 s | 459 MiB, 38 s | 448 MiB, 119 s |
| Installed command-line tools, 393 MiB | 73.5 MiB, 4.1 s | 102.8 MiB, 3.1 s | 67.8 MiB, 6.9 s | 84.9 MiB, 31 s | 67.0 MiB, 13 s | 62.5 MiB, 63 s | 62.8 MiB, 13 s | 57.0 MiB, 57 s |
| Database backup, 2.7 GiB | 842 MiB, 3.9 s | 818 MiB, 13 s | 752 MiB, 20 s | 706 MiB, 40 s | 746 MiB, 20 s | 681 MiB, 45 s | 716 MiB, 31 s | 678 MiB, 47 s |

- Paka Fast packs 3.3 to 4.2 times faster than 7-Zip Fast and into archives up to 42% smaller; on data of a few
  seconds' work it spends those seconds on a smaller archive, and the database backup comes out 3% larger.
- Paka Normal packs 1.3 to 5 times faster than 7-Zip Normal, into smaller archives but for the database backup,
  7% larger.
- Paka Good packs 2.2 to 7 times faster than 7-Zip Maximum, into archives from 1% to 10% larger.
- Paka Strong packs 1.5 to 4.7 times faster than 7-Zip Ultra, into archives from 4% smaller to 10% larger.

Extracting the whole archive, over the files of an earlier extraction:

| Data | Paka Normal | Paka Good | Paka Strong | 7-Zip 3 (Fast) | 7-Zip 5 (Normal) | 7-Zip 7 (Maximum) | 7-Zip 9 (Ultra) |
|---|---|---|---|---|---|---|---|
| Source code of 720 libraries | 2.2 s | 2.2 s | 2.2 s | 5.7 s | 6.1 s | 6.1 s | 6.2 s |
| Android app with its build | 0.6 s | 0.6 s | 0.6 s | 0.7 s | 1.1 s | 1.2 s | 1.2 s |
| .NET solution with its builds | 1.7 s | 1.8 s | 1.7 s | 3.2 s | 4.5 s | 4.9 s | 5.1 s |
| Rust project with its builds | 1.9 s | 2.3 s | 2.2 s | 4.7 s | 5.2 s | 5.4 s | 5.3 s |
| Installed command-line tools | 1.1 s | 1.1 s | 1.0 s | 1.7 s | 2.5 s | 2.8 s | 2.7 s |
| Database backup | 2.0 s | 2.1 s | 2.0 s | 1.5 s | 2.2 s | 3.0 s | 3.1 s |

A small folder takes Paka a few seconds whichever preset packs it, because Paka spends them on a smaller
archive: C++ build output of 143 MiB takes Paka Fast 4.3 s, packed to 11.4 MiB, and 7-Zip Fast 1.0 s, packed to
16.9 MiB.

## Features

- **Fast packing and extracting** on every core. The presets Fast, Normal, Good and Strong choose zstd or
  LZMA2 and their setting for each block from its data and from how fast the disk reads it; the Custom preset
  packs every block with one codec, level and block size the user picks. The window offers the preset and the
  settings picked last. While packing and after, the window shows
  what each setting packed and to what size, the duplicates, the data that does not compress, the trials of
  neighbouring settings, how fast the disk gave samples of the files and how busy the processors were; the figures of
  an archive show what each codec packed.
- **Duplicates stored once**: files with the same contents take the space of one.
- **Quick access to single files**: small files share blocks, large ones are cut into blocks, so a file is
  extracted without unpacking everything before it.
- **Adding to an archive**: new files are appended to an existing archive without rewriting it.
- **A window** to browse and search an archive, extract all or the selected files, or drag files straight out to
  the Explorer, which reads them from the archive with no temporary copy. Light and dark themes follow the system;
  the window speaks English and Polish.
- **Explorer menus**: pack the selected items, extract archives, or drag them with the right mouse button to
  extract them here or into folders named after them.
- **Low priority by default**: other programs get the processor as soon as they need it, and on an otherwise idle
  computer the work goes as fast.
- **A command line**, `paka`, for scripts.

## How the presets choose the codec

The presets do not compress every block with one setting. They choose for each block from five settings, from
zstd level 5 to strong LZMA2:

- **A quick probe** compresses slices spread over the block before it is packed, and tells how well it compresses.
  Blocks that compress alike, whichever file they come from, form a class.
- **Learning as it packs**: for each class Paka learns, block by block, how small and how fast every setting packs
  it, and now and then tries a block with the setting above and the one below to see whether a move pays off.
- **Time weighed against size**: Fast spends little time for a smaller archive, Strong much, and Normal
  and Good save a third and two thirds of what Strong saves over Fast, on any kind of data, by sharing its blocks
  between two settings; none goes on where a second of packing saves too little, which the Custom preset is
  for. `--min-speed` keeps packing at a speed at least.
- **Seconds no one notices are free**: packing that takes up to 5 seconds feels no longer than packing that takes
  none, and so does extracting. A block that packs within them is compressed first with the fastest setting,
  which shows what the data compresses to, where the probe can miss it far; then again with the setting the
  preset picks from that, the rest of those seconds free, and the smaller result is kept.
- **The disk's waiting is free**: Paka measures the disk before packing, on samples spread over the files, and
  shows what it measured. While the threads would wait for a slow disk anyway, the codec takes that time for a
  smaller archive at no cost; on a fast disk, or on data the system has in its cache, it chooses faster settings.
- **The computer as it is now**: before packing Paka measures how fast the computer compresses at the moment, so
  a slower or busy one starts with faster settings; and a block that would finish alone after the rest of the
  archive is packed again with a faster setting, so that a few slow blocks do not hold the end up.
- **Data that does not compress**, such as photos, videos or archives, is packed with the fastest setting,
  which still finds the same files packed twice.
- **Block size** follows the data and the threads: from 64 MB to 256 MB for Fast and Normal and to 128 MB for
  Good and Strong, so that every thread of a large archive has a few blocks.
- **Memory**: packing takes at most four fifths of the free memory. When little is free, the blocks packed with
  LZMA2, which takes several hundred megabytes for each, wait for one another while the other threads go on.

## Download

Get the latest version from [Releases](../../releases/latest):

- `Paka-<version>-setup.exe`: the installer. It installs for the current user, with no administrator rights, adds
  Paka to the Start menu and to the Explorer menus, and opens `.paka` files with Paka. It picks the faster AVX2
  build on processors that have AVX2 (Intel since 2013, AMD since 2015).
- `Paka-<version>-x64-avx2.zip`: the programs alone, for processors with AVX2; `Paka-<version>-x64.zip`: for any
  64-bit processor, a few percent slower. To add the Explorer menus, run `regsvr32 paka_shell.dll` in the folder of
  the programs (for the current user, no administrator rights); `regsvr32 /u paka_shell.dll` removes them.

The programs are not signed yet, so Windows SmartScreen may warn on the first start: choose **More info**, then
**Run anyway**.

**Requirements:** 64-bit Windows 10 or 11.

## Command line

```text
paka pack    <archive> <source>... [options]
paka list    <archive> [directory]
paka find    <archive> <fragment>
paka extract <archive> <destination> [path]... [options]
```

| Option             | Meaning                                                                       |
|--------------------|-------------------------------------------------------------------------------|
| `-t, --threads N`  | worker threads; default: one per logical processor                            |
| `-p, --priority P` | `low` lets other programs have the processor first, `normal` competes with them; default `low` |
| `--prefer P`       | the codec and its setting are chosen for each block from its data: `fast`, `normal`, `good` or `strong`, from the fastest packing to the smallest archive; default `normal`. Blocks are sized to the data and the threads, from 64M to 256M |
| `--min-speed SIZE` | with the choice above: keep packing at SIZE a second at least, at the cost of the size of the archive |
| `-c, --codec C`    | fixed compression, the same for every block, as with `-l` and `-b`, which do not go with `--prefer` and `--min-speed`: `zstd` (fast) or `lzma` (LZMA2: slower, but packs databases and similar data far smaller); default `zstd` |
| `-l, --level L`    | zstd: from -7 (fastest) to 22 (strongest), default 5; lzma: `fast`, `normal`, `strong` or `max`, default `normal` |
| `-b, --block SIZE` | files shorter than SIZE share blocks of up to SIZE, longer ones are cut into blocks of SIZE; smaller blocks make one file faster to extract, larger ones compress better; from 4K to 1G, default 4M |
| `--existing E`     | extract only: what becomes of the files already at the destination: `skip` leaves them and reports them as skipped, `replace` puts the extracted files in their place once they are written whole; default `skip` |

SIZE is a number of bytes, or of the unit that follows it: `256K`, `4M`, `1G`.

While packing, `paka` draws the block map coloured by the setting that packed each part; after packing it prints
the summary of the window: settings, result, size, time, speed, duplicates, codecs, processors and disk.

Exit codes: 0 done, 1 done but some files were skipped, 2 failed.

## Building

With [Rust](https://rustup.rs) stable:

```powershell
cargo build --release
```

The programs land in `target\release`: `paka.exe`, `paka-gui.exe` and `paka_shell.dll`. The zstd library is
compiled for AVX2 (see `.cargo\config.toml`). The build for older processors overrides that setting:

```powershell
$env:CFLAGS_x86_64_pc_windows_msvc = '/arch:SSE2'
cargo build --release -p paka -p paka-gui --target-dir target\no-avx2
```

The installer, which takes both builds, is built with [Inno Setup](https://jrsoftware.org/isinfo.php) 6:

```powershell
iscc /DAppVersion=1.2.3 installer\paka.iss
```

Every push is checked by CI; a tag such as `v1.2.3` publishes a release with the zip and the installer.

## Layout

| Crate         | What it is                                                         |
|---------------|--------------------------------------------------------------------|
| `paka`        | the library and the `paka` command line                            |
| `paka-gui`    | the window                                                         |
| `paka-shell`  | the Explorer menus, loaded into the Explorer                       |
| `paka-naming` | the names given to new archives, shared by the window and the menus |

## License

[MIT](LICENSE)
