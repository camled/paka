# Paka

A fast file archiver for Windows, with its own `.paka` format built on [zstd](https://github.com/facebook/zstd) and
[LZMA2](https://tukaani.org/xz/). It packs on every processor core, and works out by itself how to compress each
part of the data.

## Why Paka

- **No settings to guess.** Paka picks the codec and its setting for every block, from what the block holds, how
  fast the disk gives it and how fast the computer compresses at the moment. All you choose is how much time a
  smaller archive is worth: one of five adaptive levels, from a1 (fast) through a3 (normal) to a5 (strong). Five
  fixed levels, 1 to 5, and settings of your own are there too.
- **It learns as it packs.** Paka measures what each setting really gives on blocks like the one at hand, and
  corrects itself block by block.
- **A slow disk costs nothing.** Where the cores would wait for the disk anyway, they spend that time on stronger
  compression.
- **Every copy stored once.** Files with the same contents take the space of one, and so do parts that files
  share, such as two versions of one log, however far apart they lie in the archive.
- **Large archives open at once.** Listing and searching read only the index, and extracting one file reads only
  the blocks that hold it. New files are added without rewriting the archive.
- **At home in Windows.** The Explorer menus pack and extract, also by dragging with the right mouse button. The
  window browses and searches an archive, and files dragged out of it come straight from the archive, with no
  temporary copy. It speaks English and Polish, and follows the light or dark theme of the system.
- **You see what happens.** While packing and after, the window shows what each setting packed and to what size,
  the duplicates, the speed of the disk and how busy the processors were.
- **It stays out of the way.** Paka runs at low priority, so the computer stays as quick to use as before, and
  on an idle one packing goes just as fast.
- **A command line**, `paka`, for scripts.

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

## Compared with 7-Zip

Measured on a 24-thread Intel Core Ultra 7, data read from the system cache, archives written to a RAM disk;
7-Zip 26.02 with its default `.7z` settings of each level, Paka with its default threads at normal priority. One
run of each, 7-Zip 5 to 9 on all but the source code a day earlier, when 7-Zip 3 packed within 3% as fast as
on the day of Paka.

The data: source code of 675 libraries (898 MiB), an Android app with its build (245 MiB), a .NET solution with
its builds (1.8 GiB), a Rust project with its builds (4.5 GiB), installed command-line tools (393 MiB) and a
database backup (2.7 GiB).

### Packing

Each adaptive level stands above the level of 7-Zip that matches it in strength: 3 (Fast), 5 (Normal), 7 (Maximum)
and 9 (Ultra). The smaller archive and the shorter time of each pair are in bold.

|              |                         Source code |                         Android app |                      .NET solution |                       Rust project |                  Command-line tools |                Database backup |
|--------------|------------------------------------:|------------------------------------:|-----------------------------------:|-----------------------------------:|------------------------------------:|-------------------------------:|
| Paka&nbsp;a1 | **78.2&nbsp;MiB**<br>**4.1&nbsp;s** |   **23.4&nbsp;MiB**<br>4.6&nbsp;s\* | **323&nbsp;MiB**<br>**3.0&nbsp;s** | **771&nbsp;MiB**<br>**4.0&nbsp;s** |   **72.7&nbsp;MiB**<br>3.8&nbsp;s\* | 821&nbsp;MiB<br>**4.1&nbsp;s** |
| 7-Zip&nbsp;3 |         88.1&nbsp;MiB<br>4.2&nbsp;s |     41.1&nbsp;MiB<br>**1.4&nbsp;s** |          423&nbsp;MiB<br>11&nbsp;s |          957&nbsp;MiB<br>16&nbsp;s |    102.8&nbsp;MiB<br>**2.9&nbsp;s** |  **818&nbsp;MiB**<br>12&nbsp;s |
| Paka&nbsp;a3 | **71.4&nbsp;MiB**<br>**9.9&nbsp;s** | **23.1&nbsp;MiB**<br>**5.7&nbsp;s** | **288&nbsp;MiB**<br>**6.6&nbsp;s** |  **532&nbsp;MiB**<br>**14&nbsp;s** | **64.3&nbsp;MiB**<br>**6.7&nbsp;s** |  739&nbsp;MiB<br>**14&nbsp;s** |
| 7-Zip&nbsp;5 |          71.9&nbsp;MiB<br>19&nbsp;s |         35.1&nbsp;MiB<br>9.7&nbsp;s |          331&nbsp;MiB<br>39&nbsp;s |          606&nbsp;MiB<br>61&nbsp;s |          84.9&nbsp;MiB<br>30&nbsp;s |  **706&nbsp;MiB**<br>38&nbsp;s |
| Paka&nbsp;a4 |      68.0&nbsp;MiB<br>**12&nbsp;s** |     23.1&nbsp;MiB<br>**5.7&nbsp;s** |     284&nbsp;MiB<br>**8.1&nbsp;s** |  **464&nbsp;MiB**<br>**31&nbsp;s** |      62.8&nbsp;MiB<br>**11&nbsp;s** |  723&nbsp;MiB<br>**24&nbsp;s** |
| 7-Zip&nbsp;7 |      **62.8&nbsp;MiB**<br>40&nbsp;s |      **22.1&nbsp;MiB**<br>24&nbsp;s |      **283&nbsp;MiB**<br>82&nbsp;s |         471&nbsp;MiB<br>115&nbsp;s |      **62.5&nbsp;MiB**<br>63&nbsp;s |  **681&nbsp;MiB**<br>44&nbsp;s |
| Paka&nbsp;a5 |      64.9&nbsp;MiB<br>**15&nbsp;s** |     22.6&nbsp;MiB<br>**6.3&nbsp;s** |  **250&nbsp;MiB**<br>**24&nbsp;s** |  **436&nbsp;MiB**<br>**49&nbsp;s** |      60.4&nbsp;MiB<br>**15&nbsp;s** |  709&nbsp;MiB<br>**33&nbsp;s** |
| 7-Zip&nbsp;9 |      **62.4&nbsp;MiB**<br>41&nbsp;s |      **22.1&nbsp;MiB**<br>23&nbsp;s |          275&nbsp;MiB<br>79&nbsp;s |         448&nbsp;MiB<br>117&nbsp;s |      **57.0&nbsp;MiB**<br>56&nbsp;s |  **678&nbsp;MiB**<br>44&nbsp;s |

\* Up to 3.3 seconds slower than 7-Zip on purpose: the adaptive levels spend the first 5 seconds of packing, which feel
no longer than none, on a smaller archive. The fixed level 1 packs these sets in 0.3 to 2.1 s, into archives 5% to
27% larger than those of a1.

- Paka a1 packs 3.0 to 3.9 times faster than 7-Zip 3 on the .NET solution, the Rust project and the database
  backup. Its archives are 11% to 43% smaller, but for the database backup, as large.
- Paka a3 packs 1.7 to 5.9 times faster than 7-Zip 5, into archives 1% to 34% smaller, but for the database
  backup, 5% larger.
- Paka a4 packs 1.8 to 10.2 times faster than 7-Zip 7, into archives from 1% smaller to 8% larger.
- Paka a5 packs 1.4 to 3.7 times faster than 7-Zip 9, into archives from 9% smaller to 6% larger.

On a 4-thread Intel Core i5-7600T a3 packs 2.0 to 4.1 times faster than 7-Zip 5, into archives from 32% smaller to
10% larger, and a5 packs 1.1 to 3.0 times faster than 7-Zip 9, into archives from 11% smaller to 6% larger.

### Extracting the whole archive

Over the files of an earlier extraction:

|              | Source code | Android app | .NET solution | Rust project | Command-line tools | Database backup |
|--------------|------------:|------------:|--------------:|-------------:|-------------------:|----------------:|
| Paka&nbsp;a3 |  1.9&nbsp;s |  0.5&nbsp;s |    1.3&nbsp;s |   1.6&nbsp;s |         0.8&nbsp;s |      1.7&nbsp;s |
| Paka&nbsp;a4 |  1.9&nbsp;s |  0.5&nbsp;s |    1.3&nbsp;s |   1.7&nbsp;s |         0.8&nbsp;s |      1.7&nbsp;s |
| Paka&nbsp;a5 |  1.9&nbsp;s |  0.5&nbsp;s |    1.5&nbsp;s |   1.6&nbsp;s |         0.8&nbsp;s |      1.7&nbsp;s |
| 7-Zip&nbsp;3 |  5.2&nbsp;s |  0.7&nbsp;s |    3.2&nbsp;s |   4.4&nbsp;s |         1.6&nbsp;s |      1.4&nbsp;s |
| 7-Zip&nbsp;5 |  5.3&nbsp;s |  1.0&nbsp;s |    4.2&nbsp;s |   4.9&nbsp;s |         2.4&nbsp;s |      2.2&nbsp;s |
| 7-Zip&nbsp;7 |  5.6&nbsp;s |  1.1&nbsp;s |    4.9&nbsp;s |   5.3&nbsp;s |         2.7&nbsp;s |      2.9&nbsp;s |
| 7-Zip&nbsp;9 |  5.5&nbsp;s |  1.1&nbsp;s |    5.0&nbsp;s |   5.3&nbsp;s |         2.6&nbsp;s |      3.0&nbsp;s |

### Fixed levels

|             |                 Source code |                 Android app |              .NET solution |               Rust project |          Command-line tools |            Database backup |
|-------------|----------------------------:|----------------------------:|---------------------------:|---------------------------:|----------------------------:|---------------------------:|
| Paka&nbsp;1 | 86.5&nbsp;MiB<br>0.9&nbsp;s | 29.6&nbsp;MiB<br>0.3&nbsp;s | 344&nbsp;MiB<br>1.0&nbsp;s | 812&nbsp;MiB<br>2.1&nbsp;s | 79.1&nbsp;MiB<br>0.5&nbsp;s | 871&nbsp;MiB<br>1.5&nbsp;s |
| Paka&nbsp;2 | 79.7&nbsp;MiB<br>1.3&nbsp;s | 28.4&nbsp;MiB<br>0.5&nbsp;s | 323&nbsp;MiB<br>2.1&nbsp;s | 714&nbsp;MiB<br>4.7&nbsp;s | 74.3&nbsp;MiB<br>0.9&nbsp;s | 821&nbsp;MiB<br>4.0&nbsp;s |
| Paka&nbsp;3 | 89.9&nbsp;MiB<br>5.4&nbsp;s | 25.0&nbsp;MiB<br>3.6&nbsp;s |  275&nbsp;MiB<br>11&nbsp;s |  511&nbsp;MiB<br>11&nbsp;s | 65.7&nbsp;MiB<br>8.5&nbsp;s |  737&nbsp;MiB<br>15&nbsp;s |
| Paka&nbsp;4 | 77.0&nbsp;MiB<br>7.7&nbsp;s | 23.7&nbsp;MiB<br>5.1&nbsp;s |  260&nbsp;MiB<br>18&nbsp;s |  467&nbsp;MiB<br>22&nbsp;s |  62.4&nbsp;MiB<br>13&nbsp;s |  714&nbsp;MiB<br>29&nbsp;s |
| Paka&nbsp;5 |  63.2&nbsp;MiB<br>26&nbsp;s |  22.3&nbsp;MiB<br>12&nbsp;s |  244&nbsp;MiB<br>35&nbsp;s |  436&nbsp;MiB<br>45&nbsp;s |  58.7&nbsp;MiB<br>30&nbsp;s |  693&nbsp;MiB<br>41&nbsp;s |

Level 5 makes archives from 11% smaller to 3% larger than 7-Zip 9, and packs 1.6 to 2.6 times faster, but the
database backup only 7% faster.

## How Paka chooses the compression

An adaptive level gives each block one of five settings, from zstd 5 to strong LZMA2; a5 has the strongest LZMA2
as well, and packs nearly all with it.

- **A quick probe** compresses slices spread over the block, and tells how well it compresses. Blocks that
  compress alike form a class, whichever file they come from.
- **Learning**: for each class Paka learns how small and how fast every setting packs it, and now and then tries
  the setting above or below to see whether a move pays off.
- **Time against size**: each level takes a slower setting as long as a second of one thread saves at least 12.5 MB
  for a1, 1 MB for a2, 250 kB for a3, 70 kB for a4 and 12.5 kB for a5. Time counts per thread, so a computer with
  fewer threads picks the same settings and takes longer. `--min-speed` sets a speed to keep.
- **The first 5 seconds are free**, as they feel no longer than none. a2 to a5 count them as 5 seconds of 24 threads,
  which fewer threads take longer to spend; a1 keeps to 5 seconds. A block that packs within them is compressed
  with zstd first, which shows what it compresses to, then again with the setting picked from that, and the smaller
  result is kept.
- **Little data has a time limit**: up to about 2 GB on 24 threads, each thread gets a block or so, and there is
  nothing to learn from yet. Each thread may then take 5, 8, 12, 16 or 60 seconds, by the level, and a block takes
  the strongest setting expected to end in time.
- **The disk and the computer are measured** before packing, the disk on samples of the files. While the threads
  would wait for a slow disk, the codec takes that time for a smaller archive; a slow or busy computer starts with
  faster settings.
- **Data that does not compress**, such as photos, videos or archives, is packed with the fastest setting. A block
  that the first compression leaves more than 60% of is not tried with LZMA2, which would take many times as long
  for 3% at most.
- **Block size** follows the data and the threads: from 64 MB to 256 MB for a1 to a3, and to 128 MB for a4 and a5.
- **Memory**: packing takes at most four fifths of the free memory. When little is free, an adaptive level takes
  smaller blocks, then fewer threads pack, and the blocks packed with LZMA2 wait for one another.

The fixed levels pack every block with one setting: 1 and 2 with zstd 5 and 9, in blocks of 64 MB; 3, 4 and 5 with
LZMA2 fast, normal and max, in blocks of 128 MB.

## Command line

```text
paka pack    <archive> <source>... [options]
paka list    <archive> [directory]
paka find    <archive> <fragment>
paka extract <archive> <destination> [path]... [options]
```

| Option              | Meaning |
|---------------------|---------|
| `-l, --level L`     | `a1` to `a5`: adaptive, from the fastest packing to the smallest archive; `1` to `5`: fixed, one setting for every block; default `a3` |
| `--min-speed SIZE`  | with an adaptive level: keep packing at SIZE a second at least, at the cost of the size of the archive |
| `-c, --codec C[:L]` | instead of a level: one codec for every block, `zstd` from -7 (fastest) to 22 (strongest), default 5, or `lzma` (LZMA2) at `fast`, `normal`, `strong` or `max`, default `normal`; for example `zstd:9` |
| `-b, --block SIZE`  | with a fixed level or a codec: the largest block, from 4K to 1G, default 4M with a codec; smaller blocks make one file faster to extract, larger ones compress better |
| `--existing E`      | extract only: `skip` leaves the files already at the destination and reports them as skipped, `replace` puts the extracted files in their place once they are written whole; default `skip` |
| `-t, --threads N`   | worker threads; default: one per logical processor |
| `-p, --priority P`  | `low` lets other programs have the processor first, `normal` competes with them; default `low` |
| `-h, --help`        | show the usage |
| `--version`         | show the version of Paka |

SIZE is a number of bytes, or of the unit that follows it: `256K`, `4M`, `1G`.

Exit codes: 0 done, 1 done but some files were skipped, 2 failed.

## Building

With [Rust](https://rustup.rs) stable and [LLVM](https://releases.llvm.org) in its default folder,
`C:\Program Files\LLVM` (`winget install LLVM.LLVM`), whose clang compiles the C libraries:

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

[MIT](LICENSE). The licenses of the libraries in the programs are in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
