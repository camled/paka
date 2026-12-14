# Paka

A fast file archiver for Windows, with its own `.paka` format built on [zstd](https://github.com/facebook/zstd) and
[LZMA2](https://tukaani.org/xz/).

Paka packs files and folders on all processor cores, stores files with the same contents once, and opens even
large archives at once: it reads only the index at the end of the file, so listing, searching and extracting a
single file do not touch the rest of the archive.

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
