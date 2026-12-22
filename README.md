# Paka

A fast file archiver for Windows, with its own `.paka` format built on [zstd](https://github.com/facebook/zstd) and
[LZMA2](https://tukaani.org/xz/). It packs on every processor core, and works out by itself how to compress each
part of the data.

<p>
<img src="docs/packing.png" width="34.6%" alt="The window that packs, once it is done: the speed, a map of the blocks and what each setting packed">
<img src="docs/archive.png" width="63%" alt="The main window with an archive open: its folders, how it was compressed and the types of its files">
</p>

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
- **Encryption with a password.** It covers the names, sizes and dates of the files as well as their contents; see
  [Encryption](#encryption).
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
run of each, the fixed levels and 7-Zip up to three days earlier.

The data: source code of 675 libraries (898 MiB), an Android app with its build (245 MiB), a .NET solution with
its builds (1.9 GiB), a Rust project with its builds (4.7 GiB), installed command-line tools (393 MiB) and a
database backup (2.7 GiB).

### Packing

Each adaptive level stands above the level of 7-Zip that matches it in strength: 3 (Fast), 5 (Normal), 7 (Maximum)
and 9 (Ultra). The smaller archive and the shorter time of each pair are in bold.

|              |                         Source code |                         Android app |                      .NET solution |                       Rust project |                  Command-line tools |                Database backup |
|--------------|------------------------------------:|------------------------------------:|-----------------------------------:|-----------------------------------:|------------------------------------:|-------------------------------:|
| Paka&nbsp;a1 | **79.2&nbsp;MiB**<br>**1.9&nbsp;s** |     **26.6&nbsp;MiB**<br>1.5&nbsp;s | **342&nbsp;MiB**<br>**1.3&nbsp;s** | **806&nbsp;MiB**<br>**2.4&nbsp;s** | **74.7&nbsp;MiB**<br>**0.9&nbsp;s** | 871&nbsp;MiB<br>**1.6&nbsp;s** |
| 7-Zip&nbsp;3 |         88.1&nbsp;MiB<br>4.3&nbsp;s |     41.1&nbsp;MiB<br>**1.4&nbsp;s** |          423&nbsp;MiB<br>11&nbsp;s |          957&nbsp;MiB<br>16&nbsp;s |        102.8&nbsp;MiB<br>3.0&nbsp;s |  **818&nbsp;MiB**<br>13&nbsp;s |
| Paka&nbsp;a3 |     73.9&nbsp;MiB<br>**6.5&nbsp;s** | **23.6&nbsp;MiB**<br>**4.2&nbsp;s** | **318&nbsp;MiB**<br>**5.2&nbsp;s** |  **518&nbsp;MiB**<br>**15&nbsp;s** | **63.9&nbsp;MiB**<br>**5.6&nbsp;s** |  740&nbsp;MiB<br>**14&nbsp;s** |
| 7-Zip&nbsp;5 |      **71.9&nbsp;MiB**<br>19&nbsp;s |         35.1&nbsp;MiB<br>9.7&nbsp;s |          331&nbsp;MiB<br>39&nbsp;s |          606&nbsp;MiB<br>61&nbsp;s |          84.9&nbsp;MiB<br>30&nbsp;s |  **706&nbsp;MiB**<br>38&nbsp;s |
| Paka&nbsp;a4 |     69.4&nbsp;MiB<br>**9.0&nbsp;s** |     23.4&nbsp;MiB<br>**5.2&nbsp;s** |     289&nbsp;MiB<br>**7.9&nbsp;s** |  **447&nbsp;MiB**<br>**33&nbsp;s** | **61.3&nbsp;MiB**<br>**8.5&nbsp;s** |  729&nbsp;MiB<br>**19&nbsp;s** |
| 7-Zip&nbsp;7 |      **62.8&nbsp;MiB**<br>40&nbsp;s |      **22.1&nbsp;MiB**<br>24&nbsp;s |      **283&nbsp;MiB**<br>82&nbsp;s |         471&nbsp;MiB<br>115&nbsp;s |          62.5&nbsp;MiB<br>63&nbsp;s |  **681&nbsp;MiB**<br>44&nbsp;s |
| Paka&nbsp;a5 |      65.8&nbsp;MiB<br>**11&nbsp;s** |     22.9&nbsp;MiB<br>**5.9&nbsp;s** |  **260&nbsp;MiB**<br>**14&nbsp;s** |  **423&nbsp;MiB**<br>**49&nbsp;s** |     61.0&nbsp;MiB<br>**9.8&nbsp;s** |  705&nbsp;MiB<br>**32&nbsp;s** |
| 7-Zip&nbsp;9 |      **62.4&nbsp;MiB**<br>41&nbsp;s |      **22.1&nbsp;MiB**<br>23&nbsp;s |          275&nbsp;MiB<br>79&nbsp;s |         448&nbsp;MiB<br>117&nbsp;s |      **57.0&nbsp;MiB**<br>56&nbsp;s |  **678&nbsp;MiB**<br>44&nbsp;s |

- Paka a1 packs 2.2 to 8.3 times faster than 7-Zip 3, but the Android app as fast. Its archives are 10% to 35%
  smaller, but for the database backup, 7% larger.
- Paka a3 packs 2.3 to 7.6 times faster than 7-Zip 5, into archives from 33% smaller to 5% larger.
- Paka a4 packs 2.3 to 10.4 times faster than 7-Zip 7, into archives from 5% smaller to 10% larger.
- Paka a5 packs 1.4 to 5.7 times faster than 7-Zip 9, into archives from 6% smaller to 7% larger.

On a 4-thread Intel Core i5-7600T a3 packs 2.1 to 3.8 times faster than 7-Zip 5, into archives from 33% smaller to
9% larger, a4 packs 1.7 to 4 times faster than 7-Zip 7, into archives from 6% smaller to 6% larger, and a5 packs 1.1
to 3.5 times faster than 7-Zip 9, into archives from 10% smaller to 4% larger.

### Extracting the whole archive

Over the files of an earlier extraction:

|              | Source code | Android app | .NET solution | Rust project | Command-line tools | Database backup |
|--------------|------------:|------------:|--------------:|-------------:|-------------------:|----------------:|
| Paka&nbsp;a3 |  2.1&nbsp;s |  0.4&nbsp;s |    1.3&nbsp;s |   1.6&nbsp;s |         0.8&nbsp;s |      1.8&nbsp;s |
| Paka&nbsp;a4 |  2.1&nbsp;s |  0.4&nbsp;s |    1.4&nbsp;s |   1.8&nbsp;s |         0.8&nbsp;s |      1.7&nbsp;s |
| Paka&nbsp;a5 |  2.1&nbsp;s |  0.4&nbsp;s |    1.5&nbsp;s |   1.7&nbsp;s |         0.8&nbsp;s |      1.8&nbsp;s |
| 7-Zip&nbsp;3 |  5.0&nbsp;s |  0.7&nbsp;s |    3.1&nbsp;s |   4.3&nbsp;s |         1.5&nbsp;s |      1.5&nbsp;s |
| 7-Zip&nbsp;5 |  5.3&nbsp;s |  1.0&nbsp;s |    4.2&nbsp;s |   4.9&nbsp;s |         2.4&nbsp;s |      2.2&nbsp;s |
| 7-Zip&nbsp;7 |  5.6&nbsp;s |  1.1&nbsp;s |    4.9&nbsp;s |   5.3&nbsp;s |         2.7&nbsp;s |      2.9&nbsp;s |
| 7-Zip&nbsp;9 |  5.5&nbsp;s |  1.1&nbsp;s |    5.0&nbsp;s |   5.3&nbsp;s |         2.6&nbsp;s |      3.0&nbsp;s |

### Fixed levels

|             |                 Source code |                 Android app |              .NET solution |               Rust project |          Command-line tools |            Database backup |
|-------------|----------------------------:|----------------------------:|---------------------------:|---------------------------:|----------------------------:|---------------------------:|
| Paka&nbsp;1 | 85.4&nbsp;MiB<br>0.9&nbsp;s | 29.7&nbsp;MiB<br>0.3&nbsp;s | 343&nbsp;MiB<br>1.0&nbsp;s | 806&nbsp;MiB<br>2.2&nbsp;s | 78.2&nbsp;MiB<br>0.6&nbsp;s | 871&nbsp;MiB<br>1.4&nbsp;s |
| Paka&nbsp;2 | 78.8&nbsp;MiB<br>1.4&nbsp;s | 28.6&nbsp;MiB<br>0.5&nbsp;s | 323&nbsp;MiB<br>2.1&nbsp;s | 706&nbsp;MiB<br>4.9&nbsp;s | 73.4&nbsp;MiB<br>1.0&nbsp;s | 821&nbsp;MiB<br>4.4&nbsp;s |
| Paka&nbsp;3 | 89.1&nbsp;MiB<br>4.5&nbsp;s | 25.1&nbsp;MiB<br>4.5&nbsp;s |  276&nbsp;MiB<br>11&nbsp;s |  497&nbsp;MiB<br>11&nbsp;s | 65.6&nbsp;MiB<br>8.7&nbsp;s |  737&nbsp;MiB<br>16&nbsp;s |
| Paka&nbsp;4 | 76.4&nbsp;MiB<br>6.7&nbsp;s | 23.7&nbsp;MiB<br>6.5&nbsp;s |  262&nbsp;MiB<br>18&nbsp;s |  455&nbsp;MiB<br>19&nbsp;s |  62.2&nbsp;MiB<br>14&nbsp;s |  714&nbsp;MiB<br>30&nbsp;s |
| Paka&nbsp;5 |  62.8&nbsp;MiB<br>24&nbsp;s |  22.3&nbsp;MiB<br>17&nbsp;s |  245&nbsp;MiB<br>37&nbsp;s |  423&nbsp;MiB<br>44&nbsp;s |  58.2&nbsp;MiB<br>30&nbsp;s |  693&nbsp;MiB<br>44&nbsp;s |

Level 5 makes archives from 11% smaller to 2% larger than 7-Zip 9, and packs 1.4 to 2.6 times faster, but the
database backup as fast.

## How Paka chooses the compression

An adaptive level gives each block one of five settings, from zstd 5 to strong LZMA2; a5 has the strongest LZMA2
as well.

- **A quick probe** compresses slices spread over the block, and tells how well it compresses. Blocks that
  compress alike form a class, whichever file they come from.
- **Learning**: for each class Paka learns how small and how fast every setting packs it, and now and then tries
  the setting above or below to see whether a move pays off.
- **Time against size**: each level takes a slower setting as long as a second of one thread saves at least 12.5 MB
  for a1, 1 MB for a2, 250 kB for a3, 70 kB for a4 and 12.5 kB for a5. Time counts per thread, so a computer with
  fewer threads picks the same settings and takes longer. `--min-speed` sets a speed to keep.
- **The first seconds are free**, as 5 feel no longer than none: 3 + 48 / threads at a3, which makes 5 on 24 threads
  and 15 on 4, and for each level above twice as long, for each below half. A block that packs within them is
  compressed with zstd first, which shows what it compresses to and how fast, then again with the setting picked from
  that, and the smaller result is kept.
- **Little data takes all of them**: up to about 2 GB on 24 threads, each thread gets a block or so, and there is
  nothing to learn from yet. A block then takes the strongest setting expected to end within the free seconds.
- **The disk and the computer are measured** before packing, the disk on samples of the files. While the threads
  would wait for a slow disk, the codec takes that time for a smaller archive; a slow or busy computer starts with
  faster settings.
- **Data that does not compress**, such as photos, videos or archives, is packed with the fastest setting. A block
  that the first compression leaves more than 60% of is not tried with LZMA2, which would take many times as long
  for 3% at most.
- **Alike files lie together**: files that share contents go next to each other, and the rest by type, where one
  block finds what they have in common.
- **Block size** follows the data and the threads: from 64 MB to 256 MB for a1 to a3, and to 128 MB for a4 and a5. Data
  too short to give each thread 64 MB, 1.5 GB on 24 threads, takes blocks of 32 MB, so that fewer threads idle.
- **Memory**: packing takes at most four fifths of the free memory. When little is free, an adaptive level takes
  smaller blocks, then fewer threads pack, and the blocks packed with LZMA2 wait for one another.

The fixed levels pack every block with one setting: 1 and 2 with zstd 5 and 9, in blocks of 64 MB; 3, 4 and 5 with
LZMA2 fast, normal and max, in blocks of 128 MB.

## Encryption

To encrypt a new archive, type a password in the window that packs it, or pack with `--encrypt`. Paka asks for the
password whenever the archive is opened, extracted or added to.

An archive packed with a password is encrypted whole with AES-256-GCM, with a random key of its own. The password
unlocks that key through Argon2id, which takes 256 MiB of memory for every try, so that guessing is expensive. A
change to any part of the archive is found when that part is read. The cipher and the random numbers are those of
Windows.

- **It costs little time.** Every try of a password takes 0.3 s on the 24-thread computer above and 0.5 s on the
  4-thread one, however large the archive; encrypting the data adds next to nothing.
- **The password is the weakest part.** Take six random words or twelve random characters: a short or guessable
  one can be found by trying. A lost password cannot be recovered.
- **Without the password** one can still see that the file is an encrypted Paka archive, how large it is, and about
  how it is split into blocks.
- **An older copy** of the archive put in its place is not noticed: it is a true archive with the same password.
- **A file opened from the window** lies unencrypted in the temporary folder until the window is closed, and stays
  there if a program still has it open then.
- Files added to an encrypted archive are encrypted with it. An archive packed without a password cannot be
  encrypted later; pack it anew.
- Paka 0.5.5 and older do not open encrypted archives.

The encryption has not been audited by anyone independent.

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
| `--encrypt`         | pack only: encrypt the archive with a password, which is asked for twice |
| `--existing E`      | extract only: `skip` leaves the files already at the destination and reports them as skipped, `replace` puts the extracted files in their place once they are written whole; default `skip` |
| `-t, --threads N`   | worker threads; default: one per logical processor |
| `-p, --priority P`  | `low` lets other programs have the processor first, `normal` competes with them; default `low` |
| `-h, --help`        | show the usage |
| `--version`         | show the version of Paka |

SIZE is a number of bytes, or of the unit that follows it: `256K`, `4M`, `1G`.

The password of an encrypted archive is asked for when a command needs it. Scripts give it in the environment
variable `PAKA_PASSWORD`; there is no option for it, as other programs can read the command line.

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

Every push is checked by CI; a tag such as `v1.2.3` publishes a release with both zips and the installer.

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
