# Paka

A fast file archiver for Windows, with its own `.paka` format built on [zstd](https://github.com/facebook/zstd) and
[LZMA2](https://tukaani.org/xz/).

Paka packs files and folders on every processor core, and works out by itself how to compress each part of them.

## Why Paka

- **No settings to guess.** Most archivers ask for a method and a level up front and pack everything with them:
  a database dump, a folder of source code and a pile of photos alike. Paka picks the codec and its setting for
  every block, from what the block holds, how fast the disk gives it and how fast the computer compresses at the
  moment. All you choose is how much time a smaller archive is worth: one of five adaptive levels, from fast to
  strong. When you want the same setting for every block instead, five fixed levels are there too.
- **It learns as it packs.** Paka does not trust a table made for an average computer and average data: it
  measures what each setting really gives on blocks like the one at hand, and corrects itself block by block.
- **Small archives come out small.** A few seconds of packing feel no longer than none, so Paka spends them on a
  smaller archive, whichever level packs it.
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
priority. The median of two or three runs. The adaptive levels of Paka stand beside the levels of 7-Zip in the order
of their strength.

| Data | Paka a1 (fast) | 7-Zip 3 (Fast) | Paka a3 (normal) | 7-Zip 5 (Normal) | Paka a4 | 7-Zip 7 (Maximum) | Paka a5 (strong) | 7-Zip 9 (Ultra) |
|---|---|---|---|---|---|---|---|---|
| Source code of 720 libraries, 1.0 GiB | 78.9 MiB, 5.1 s | 89.7 MiB, 4.6 s | 71.8 MiB, 13 s | 72.4 MiB, 21 s | 68.5 MiB, 17 s | 62.7 MiB, 42 s | 65.4 MiB, 20 s | 62.3 MiB, 44 s |
| Android app with its build, 251 MiB | 23.6 MiB, 5.2 s | 41.1 MiB, 1.4 s | 23.1 MiB, 8.0 s | 35.1 MiB, 10 s | 23.1 MiB, 8.2 s | 22.1 MiB, 24 s | 22.6 MiB, 9.3 s | 22.1 MiB, 24 s |
| .NET solution with its builds, 1.8 GiB | 324 MiB, 3.2 s | 423 MiB, 12 s | 292 MiB, 8.2 s | 331 MiB, 41 s | 285 MiB, 10 s | 283 MiB, 86 s | 251 MiB, 29 s | 275 MiB, 86 s |
| Rust project with its builds, 4.5 GiB | 772 MiB, 4.1 s | 957 MiB, 16 s | 555 MiB, 15 s | 606 MiB, 64 s | 479 MiB, 32 s | 471 MiB, 116 s | 436 MiB, 65 s | 448 MiB, 119 s |
| Installed command-line tools, 393 MiB | 73.5 MiB, 4.4 s | 102.8 MiB, 3.1 s | 65.1 MiB, 8.9 s | 84.9 MiB, 31 s | 62.8 MiB, 14 s | 62.5 MiB, 63 s | 60.4 MiB, 20 s | 57.0 MiB, 57 s |
| Database backup, 2.7 GiB | 821 MiB, 4.8 s | 818 MiB, 13 s | 753 MiB, 17 s | 706 MiB, 40 s | 721 MiB, 24 s | 681 MiB, 45 s | 703 MiB, 43 s | 678 MiB, 47 s |

- Paka a1 packs 2.6 to 3.9 times faster than 7-Zip 3 on the .NET solution, the Rust project and the database
  backup; on the smaller sets it spends up to 4 seconds more. Its archives are 12% to 42% smaller, but for the
  database backup, as large.
- Paka a3 packs 1.3 to 5.1 times faster than 7-Zip 5, into archives 1% to 34% smaller, but for the database
  backup, 7% larger.
- Paka a4 packs 1.8 to 8.4 times faster than 7-Zip 7, into archives 1% to 9% larger.
- Paka a5 packs 1.1 to 3.0 times faster than 7-Zip 9, into archives from 9% smaller to 6% larger.

Extracting the whole archive, over the files of an earlier extraction:

| Data | Paka a3 | Paka a4 | Paka a5 | 7-Zip 3 (Fast) | 7-Zip 5 (Normal) | 7-Zip 7 (Maximum) | 7-Zip 9 (Ultra) |
|---|---|---|---|---|---|---|---|
| Source code of 720 libraries | 2.6 s | 2.6 s | 2.5 s | 5.7 s | 6.1 s | 6.1 s | 6.2 s |
| Android app with its build | 0.7 s | 0.7 s | 0.6 s | 0.7 s | 1.1 s | 1.2 s | 1.2 s |
| .NET solution with its builds | 1.5 s | 1.5 s | 1.9 s | 3.2 s | 4.5 s | 4.9 s | 5.1 s |
| Rust project with its builds | 1.9 s | 2.1 s | 2.1 s | 4.7 s | 5.2 s | 5.4 s | 5.3 s |
| Installed command-line tools | 1.1 s | 1.1 s | 1.0 s | 1.7 s | 2.5 s | 2.8 s | 2.7 s |
| Database backup | 2.6 s | 2.5 s | 2.5 s | 1.5 s | 2.2 s | 3.0 s | 3.1 s |

A small folder takes the adaptive levels a few seconds, because they spend them on a smaller archive; the fixed
levels 1 and 2 pack it at once. The Android app takes a1 5.2 s, packed to 23.6 MiB, and level 2 0.5 s, packed to
28.4 MiB.

The fixed levels of Paka, which pack every block with one setting, on the same data:

| Data | Paka 1 | Paka 2 | Paka 3 | Paka 4 | Paka 5 |
|---|---|---|---|---|---|
| Source code of 720 libraries | 87.2 MiB, 1.1 s | 80.4 MiB, 1.5 s | 99.5 MiB, 6.4 s | 77.6 MiB, 9.9 s | 63.8 MiB, 33 s |
| Android app with its build | 29.6 MiB, 0.4 s | 28.4 MiB, 0.5 s | 26.0 MiB, 4.2 s | 23.7 MiB, 6.9 s | 22.3 MiB, 18 s |
| .NET solution with its builds | 344 MiB, 1.1 s | 324 MiB, 2.3 s | 289 MiB, 12 s | 262 MiB, 22 s | 246 MiB, 40 s |
| Rust project with its builds | 814 MiB, 2.2 s | 716 MiB, 4.9 s | 536 MiB, 14 s | 468 MiB, 28 s | 435 MiB, 60 s |
| Installed command-line tools | 79.1 MiB, 0.6 s | 74.3 MiB, 1.1 s | 69.2 MiB, 9.6 s | 62.4 MiB, 18 s | 58.7 MiB, 39 s |
| Database backup | 871 MiB, 1.5 s | 821 MiB, 4.1 s | 756 MiB, 24 s | 714 MiB, 38 s | 693 MiB, 52 s |

Level 5 makes archives from 11% smaller to 3% larger than 7-Zip 9, and packs 1.3 to 2.2 times faster, but for the
database backup, which takes it 11% longer.

## Features

- **Fast packing and extracting** on every core. The adaptive levels 1 to 5 (1 fast, 3 normal, 5 strong)
  choose zstd or LZMA2 and their setting for each block from its data and from how fast the disk reads it; the
  fixed levels 1 to 5 pack every block with one setting, from zstd 5 to the strongest LZMA2; and the Custom
  preset with one codec, level and block size the user picks. The window offers what was picked last. While
  packing and after, the window shows what each setting packed and to what size, the duplicates, the data that
  does not compress, the trials of neighbouring settings, how fast the disk gave samples of the files and how
  busy the processors were; the figures of an archive show what each codec packed.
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

## How the adaptive levels choose the codec

They do not compress every block with one setting. They choose for each block from five settings, from
zstd level 5 to strong LZMA2; level 5 has the strongest LZMA2 as well, and packs nearly all with it:

- **A quick probe** compresses slices spread over the block before it is packed, and tells how well it compresses.
  Blocks that compress alike, whichever file they come from, form a class.
- **Learning as it packs**: for each class Paka learns, block by block, how small and how fast every setting packs
  it, and now and then tries a block with the setting above and the one below to see whether a move pays off.
- **Time weighed against size**: level 1 spends little time for a smaller archive. Levels 2, 3 and 4 aim to save a
  quarter, half and three quarters of what strong LZMA2 saves over it where that pays off, by sharing the blocks
  between two settings; where every block gets a setting of its own instead, as up to about 10 GB on 24 threads,
  they save more than that. Level 5 goes on as long as a second saves 0.3 MB; the smallest archive at any cost is
  what the fixed level 5 is for. `--min-speed` keeps packing at a speed at least.
- **Seconds no one notices are free**: packing that takes up to 5 seconds feels no longer than packing that takes
  none, and so does extracting. A block that packs within them is compressed first with zstd 9, or zstd 5 where
  that is too slow, which shows what the data compresses to, where the probe can miss it far; then again with the
  setting the level picks from that, and the smaller result is kept.
- **Short data has a time limit instead**: where each thread gets a block or so, as up to about 2 GB on 24
  threads, every block has its setting before any is learned from. There each thread may take 5, 8, 12, 16 or 60
  seconds for its share of the data, by the level, and a block takes the strongest setting expected to end in time.
- **The disk's waiting is free**: Paka measures the disk before packing, on samples spread over the files, and
  shows what it measured. While the threads would wait for a slow disk anyway, the codec takes that time for a
  smaller archive at no cost; on a fast disk, or on data the system has in its cache, it chooses faster settings.
- **The computer as it is now**: before packing Paka measures how fast the computer compresses at the moment, so
  a slower or busy one starts with faster settings; and a block that would finish alone after the rest of the
  archive is packed again with a faster setting, so that a few slow blocks do not hold the end up.
- **Data that does not compress**, such as photos, videos or archives, is packed with the fastest setting,
  which still finds the same files packed twice; and a block that the first compression leaves more than 60% of is
  not tried with LZMA2, which would take many times as long for 3% at most.
- **Block size** follows the data and the threads: from 64 MB to 256 MB for levels 1 to 3 and to 128 MB for
  levels 4 and 5, so that every thread of a large archive has a few blocks.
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
| `-l, --level L`    | `a1` to `a5`: adaptive, the codec and its setting chosen for each block from its data, from the fastest packing to the smallest archive, in blocks sized to the data and the threads, from 64M to 256M; `1` to `5`: fixed, the same for every block: zstd 5 and 9 in blocks of 64M, LZMA2 fast, normal and max in blocks of 128M; default `a3` |
| `--min-speed SIZE` | with an adaptive level: keep packing at SIZE a second at least, at the cost of the size of the archive |
| `-c, --codec C[:L]` | instead of a level: one codec for every block, `zstd` from -7 (fastest) to 22 (strongest), default 5, or `lzma` (LZMA2: slower, but packs databases and similar data far smaller) at `fast`, `normal`, `strong` or `max`, default `normal`; for example `zstd:9` |
| `-b, --block SIZE` | with a fixed level or a codec: files shorter than SIZE share blocks of up to SIZE, longer ones are cut into blocks of SIZE; smaller blocks make one file faster to extract, larger ones compress better; from 4K to 1G, default 4M with a codec |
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
