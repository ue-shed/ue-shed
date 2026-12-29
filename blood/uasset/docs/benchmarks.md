# Speed, memory and size beside Rust

Measured on 23 December 2026 with a Ryzen 9 5950X on Windows 11, one core. Other programs used 14 to 21 of its 32 logical
processors meanwhile, so times are the fastest of many samples, which others disturb least, and the programs took turns.
Rust is `crates/uasset-parser` at `36288a19`, built as we ship it: rustc 1.100, fat link-time optimization, one codegen unit,
mimalloc. Blood is 0.0.19 with `--release --lto=full`. Both use LLVM 23.1.5.

Both programs load the files first and then do the same work. Where values are visited, both fold them into one number, and a
run only counts when the numbers agree. Blood reuses one `Decoder` for all packages, which its API is made for. Rust's API
gives every package storage of its own.

## Speed

**Fixtures**: 179 packages, 14.0 MB. The columns with a profile are [explained below](#with-a-profile).

| Work                                                       | Rust ms | Blood ms | Rust / Blood | Rust, profile ms | Blood, profile ms | Rust / Blood |
| ---------------------------------------------------------- | ------: | -------: | -----------: | ---------------: | ----------------: | -----------: |
| Read headers                                               |    2.86 |     0.67 |         4.27 |             2.45 |              0.60 |         4.06 |
| Headers with metadata, dependencies and texts, all visited |    6.11 |     5.63 |         1.09 |             5.59 |              4.37 |         1.28 |
| Search index: dependencies and class paths                 |    1.57 |     0.89 |         1.77 |             1.15 |              0.81 |         1.42 |
| Decode exports, headers already read                       |   16.70 |     5.82 |         2.87 |            15.76 |              5.28 |         2.98 |
| Read headers and decode exports                            |   20.27 |     6.66 |         3.05 |            18.51 |              6.10 |         3.04 |
| The same, and visit every value                            |   33.65 |    23.40 |         1.44 |            32.12 |             22.46 |         1.43 |
| The same with the text filter                              |   17.36 |    11.31 |         1.54 |            15.05 |             10.44 |         1.44 |
| Decode once and keep everything                            |   34.15 |    17.21 |         1.98 |                  |                   |              |

**Engine sample**: 1,013 packages from UE 4.27, 5.6, 5.7 and 5.8, 168.6 MB. Both parsers reject the same 6,505 of its 41,500
exports, nearly all because they are of versions or forms that neither supports.

| Work                                                       | Rust ms | Blood ms | Rust / Blood | Rust, profile ms | Blood, profile ms | Rust / Blood |
| ---------------------------------------------------------- | ------: | -------: | -----------: | ---------------: | ----------------: | -----------: |
| Read headers                                               |   14.09 |     3.11 |         4.53 |            11.85 |              2.59 |         4.57 |
| Headers with metadata, dependencies and texts, all visited |   27.33 |    22.07 |         1.24 |            24.64 |             17.15 |         1.44 |
| Search index: dependencies and class paths                 |   10.93 |     5.58 |         1.96 |             8.96 |              4.86 |         1.84 |
| Decode exports, headers already read                       |     128 |    43.61 |         2.92 |              112 |             37.21 |         3.01 |
| Read headers and decode exports                            |     148 |    46.32 |         3.19 |              128 |             40.28 |         3.17 |
| The same, and visit every value                            |     222 |      123 |         1.80 |              203 |               114 |         1.78 |
| The same with the text filter                              |     121 |    69.43 |         1.74 |            97.38 |             62.14 |         1.57 |
| Decode once and keep everything                            |     231 |    75.10 |         3.08 |                  |                   |              |

Decoding alone favours Blood more than the whole work does. It leaves arrays of numbers and native structs of numbers in the
file and only notes where they are, so part of the work moves to whoever reads the values. "Visit every value" pays for all of
it.

**One kind of data at a time.** The first seven are made for this, and the last two are fixtures.

| Case                                  | Decode: Rust ms | Blood ms | Rust / Blood | Visit: Rust / Blood | Text filter: Rust ms | Blood ms | Rust / Blood |
| ------------------------------------- | --------------: | -------: | -----------: | ------------------: | -------------------: | -------: | -----------: |
| Table, every row alike                |            6.03 |     1.83 |         3.30 |                1.29 |                 1.59 |     1.28 |         1.25 |
| Array of structs, all alike           |            7.68 |     1.87 |         4.10 |                1.33 |                 2.80 |     1.30 |         2.15 |
| Rows with values of different lengths |           12.58 |     2.40 |         5.24 |                1.83 |                 2.20 |     1.59 |         1.38 |
| Rows that leave out different fields  |            6.08 |     1.44 |         4.22 |                1.65 |                 3.11 |     1.49 |         2.09 |
| One localized text in each row        |           23.96 |     6.40 |         3.75 |                1.52 |                12.34 |     6.93 |         1.78 |
| Many small exports of one class       |            1.08 |     0.32 |         3.35 |                1.41 |                 1.05 |     0.72 |         1.47 |
| Large arrays of numbers               |            8.86 |     0.31 |        28.97 |                2.39 |                0.003 |    0.002 |         1.74 |
| Table of scalars                      |            2.87 |     0.93 |         3.09 |                1.33 |                 1.39 |     0.99 |         1.40 |
| Large level                           |           11.14 |     3.41 |         3.27 |                1.41 |                12.14 |     8.16 |         1.49 |

With the text filter nothing is decoded in most rows. Rust replays the layout of a whole row there, and Blood does the same
once two rows were equally long: the next one only has to have the same bytes between its values.

**A new process for one Blueprint** of 41 KB takes 11.8 ms in Rust and 9.3 ms in Blood, almost all of it Windows starting the
process. Peak private memory is 6.6 and 3.5 MB.

Both parsers use one thread, so processor time is the time in the tables.

## Build settings

Milliseconds.

| Build                                              | Fixtures: visit |  text | Engine: visit |  text |
| -------------------------------------------------- | --------------: | ----: | ------------: | ----: |
| Rust as shipped (mimalloc, any x86-64)             |           33.92 | 17.46 |           220 |   112 |
| Rust with the system heap                          |           46.31 | 27.56 |           281 |   146 |
| Rust with Blood's settings (AVX2, overflow checks) |           34.80 | 17.77 |           220 |   115 |
| Rust as shipped, with a profile                    |           31.78 | 14.88 |           204 | 96.14 |
| Blood, full link-time optimization (AVX2)          |           23.27 | 11.09 |           122 | 66.48 |
| Blood, any x86-64                                  |           23.41 | 11.16 |           121 | 66.87 |
| Blood, plain `--release`                           |           26.44 | 12.52 |           144 | 74.72 |
| Blood, full link-time optimization, with a profile |           22.47 | 10.47 |           113 | 60.49 |

Without full link-time optimization Blood splits the program, and calls between the parts are no longer inlined.

### With a profile

Both compilers can lay out a program by a profile of an earlier run. Here that was every operation over 699 other packages of
the same four engines and one of the made cases, so nothing in the two samples above was trained on. For Blood:

```
blood build <package> --release --lto=full --pgo generate=<folder> -o training.exe
training.exe ...                                      on packages like those it will read
llvm-profdata merge -o parser.profdata <folder>/*.profraw
blood build <package> --release --lto=full --pgo use=parser.profdata -o <program>
```

## Memory

Peak private memory in MB, less what the loaded files take. mimalloc takes memory ahead of need, which shows most when the
files are small.

Fixtures:

| Work                                        | Rust, mimalloc | Rust, system heap | Blood |
| ------------------------------------------- | -------------: | ----------------: | ----: |
| Search index: dependencies and class paths  |           21.0 |               1.0 |   0.6 |
| Read headers, decode, and visit every value |           24.5 |               9.8 |   7.5 |
| The same with the text filter               |           27.7 |               7.3 |   2.6 |
| Decode once and keep everything             |           44.9 |              41.5 |  21.4 |

Engine sample:

| Work                                        | Rust, mimalloc | Rust, system heap | Blood |
| ------------------------------------------- | -------------: | ----------------: | ----: |
| Search index: dependencies and class paths  |            0.3 |               1.4 |   0.2 |
| Read headers, decode, and visit every value |           36.0 |              35.9 |   2.4 |
| The same with the text filter               |            8.8 |               4.6 |   2.9 |
| Decode once and keep everything             |          228.3 |             227.4 |  64.7 |

What Blood keeps points into the file, so whoever keeps it must keep the file too: 14.0 MB for the fixtures and 168.6 MB for
the engine sample. Rust's results stand alone.

Allocations for one pass, once warm:

| Work                            | Fixtures: Rust | Blood | Engine: Rust |   Blood |
| ------------------------------- | -------------: | ----: | -----------: | ------: |
| Read headers                    |         71,792 |     0 |      277,521 |       0 |
| Search index                    |          6,284 |   181 |       55,449 |   1,092 |
| Read headers and decode exports |        211,415 |    70 |    1,275,945 |   9,301 |
| The same, and visit every value |        211,415 |   199 |    1,275,945 | 107,599 |
| Decode once and keep everything |        211,595 | 9,770 |    1,276,959 |  67,011 |

What Blood still allocates while it decodes and visits is wording: why a struct could not be read, and the message of an
export that failed. To keep everything it needs storage for each package.

## Size

KiB, and compressed with gzip. The library has one function that reads, decodes and visits a package. An empty library
still holds the language's runtime, so the parser alone is what is left without that.

| File                          |    Rust |  gzip |   Blood |  gzip |
| ----------------------------- | ------: | ----: | ------: | ----: |
| Benchmark program             | 1,498.5 | 645.3 | 1,082.5 | 534.6 |
| The same with a profile       | 2,054.0 | 883.5 | 1,331.0 | 663.6 |
| The same with the system heap | 1,393.0 | 600.5 |         |       |
| Library (DLL)                 | 1,204.0 | 519.3 | 1,035.0 | 509.6 |
| Library less an empty one     | 1,104.0 | 466.8 |   977.5 | 481.9 |
| Library made for size         |   975.5 | 431.7 |   908.0 | 456.8 |
| WebAssembly                   |   936.1 | 317.5 |   947.5 | 348.6 |
| WebAssembly made for size     |   735.0 | 264.9 |   853.2 | 319.9 |

## WebAssembly

Header, decode and visit in Node.

| Build            | Fixtures ms | Engine ms | Memory, fixtures MB | Memory, engine MB |
| ---------------- | ----------: | --------: | ------------------: | ----------------: |
| Rust, for speed  |        46.4 |     287.7 |                18.9 |              36.2 |
| Blood, for speed |        39.7 |     213.6 |                16.3 |               9.7 |
| Rust, for size   |        51.9 |     326.9 |                18.9 |              36.2 |
| Blood, for size  |        38.8 |     201.2 |                16.3 |               9.7 |

Blood refuses full link-time optimization for WebAssembly.

## Building

A clean build of the dump tool with 16 jobs, the faster of two. Rust's includes its dependencies; Blood's has none.

| Build   |   Rust |  Blood |
| ------- | -----: | -----: |
| Release | 64.9 s | 13.9 s |
| Debug   | 24.7 s |  3.7 s |

## Scanning without opening files

`scan --raw` reads the volume's file table and then the packages' own places on the drive, instead of opening each file. It
needs an administrator. On a project of 970,370 packages on a 4 TB NVMe drive, with an 80% full volume whose file table is
10.8 GB, both ways wrote the same index, byte for byte:

| Scan                                   | File table s |  Packages s |     Total s |
| -------------------------------------- | -----------: | ----------: | ----------: |
| Opens every file, packages not cached  |              |             |        48.9 |
| Opens every file, some packages cached |              |             |        28.8 |
| `--raw`, two runs                      |  11.5 / 12.6 |  8.5 / 20.0 | 29.1 / 35.5 |
| Whole drive (`--image`, `--start`)     |   9.5 / 10.2 | 17.6 / 20.1 | 27.5 / 31.0 |

The totals of `--raw` include 9 and 3 s spent before the table read starts. The raw scan reads the whole table, for every
file on the volume, so it gains little here, and it is not worth asking for an administrator.

Check the disk priority before timing a scan. Windows' Task Scheduler starts programs at low disk priority unless told
otherwise, and all they start inherits it. Here that cut reads from about 26,000 a second to 2,600.

## With Blood 0.0.23

The tables above are of 0.0.19, built from source. On 25 December 2026 the same code was built with both, 0.0.23 being the
official Windows download. Both read 179 fixtures and a new random sample of 1,012 engine packages (165.1 MB); every
value matched Rust's with 0.0.23. This sample differs from the one above, so compare only within this section.

| KiB                       | Rust, gzip | Blood 0.0.19, gzip | Blood 0.0.23, gzip |
| ------------------------- | ---------: | -----------------: | -----------------: |
| Benchmark program         |      645.3 |              534.7 |              538.5 |
| WebAssembly               |      317.5 |              350.0 |              319.8 |
| WebAssembly made for size |      264.9 |              323.0 |              252.2 |

| Engine sample, ms                   |  Rust | Blood 0.0.19 | Blood 0.0.23 |
| ----------------------------------- | ----: | -----------: | -----------: |
| Decode exports                      | 100.8 |         39.5 |         39.2 |
| Decode and visit every value        | 165.0 |        103.1 |        102.1 |
| The same in WebAssembly             | 225.1 |        177.7 |        180.2 |
| The same in WebAssembly, small ones | 261.5 |              |        226.4 |

## With Blood 0.0.26

On 29 December 2026 the same code was built with 0.0.23 and 0.0.26. The answers still match Rust's. Speed is the same
within the noise of the machine: 40.2 and 40.4 ms to decode the engine sample, 103.0 and 102.6 ms to visit every value,
and the answers below differ by 4% at most, in either direction. The libraries got smaller:

| Library, gzip          | Blood 0.0.23 | Blood 0.0.26 |
| ---------------------- | -----------: | -----------: |
| Answers                |     481.2 KB |     469.6 KB |
| Answers, made for size |     384.1 KB |     373.6 KB |

One thing got slower. A package made to be as slow as possible, with one very wide section, is refused after 2.3 s and
not 1.6 s.

## Answers for UE Shed

`blood/inspection` answers four of the seven questions that UE Shed's WebAssembly package takes, in the same JSON:
`inspect`, everything in a package, `extractAuthoringTable`, its DataTable, `extractBlueprints`, its graphs and
definition, and `extractLevelSequences`, its timeline. Both readers in Node 26, from a package's
bytes to the JSON as a string, median of 7 rounds:

| Packages                                 |     Rust | Blood 0.0.23 | Blood, made for size |
| ---------------------------------------- | -------: | -----------: | -------------------: |
| Inspect 179 fixtures                     |  58.6 ms |      54.1 ms |              72.7 ms |
| Inspect 1,012 of the engines' content    | 273.4 ms |     212.3 ms |             287.6 ms |
| Inspect 799 of a project                 | 222.8 ms |     117.0 ms |             168.2 ms |
| DataTables of 12 authoring fixtures      |  26.2 ms |      11.5 ms |              16.2 ms |
| DataTables of 64 in the engines' content | 187.1 ms |      97.4 ms |             121.7 ms |
| DataTables of 749 of a project           | 341.9 ms |     133.0 ms |             181.0 ms |
| Blueprints of 150 in a project           |  93.2 ms |      42.7 ms |              55.9 ms |
| Blueprints of 106 in UE 5.8              | 285.2 ms |     102.1 ms |             127.5 ms |
| Blueprints of the engines' 749 readable  | 207.6 ms |      67.2 ms |              84.3 ms |
| Blueprints of 799 that are other assets  | 140.5 ms |      10.2 ms |              12.4 ms |
| Sequences of 75 in a project             | 881.2 ms |      48.1 ms |              63.6 ms |
| Sequences of the engines' 84             |  39.0 ms |      26.4 ms |              34.3 ms |
| Library, gzip. Rust's answers all seven  | 536.5 KB |     481.2 KB |             384.1 KB |

KB are 1,000 bytes. UE Shed's website needs only these four, so with the switch on it loads just the
Blood library. Texts, textures and animations still take Rust.

Inspecting the fixtures first took a tenth longer than Rust. Copying is a call in WebAssembly, so a short constant such as
a key is now inlined as a few stores, and a name goes straight into the JSON. That made it 18% faster. Keeping every path
that was written once gained at most 2% and was dropped. Checking how long a text gets before it is written,
which keeps the memory bounded near the output limit, came after these times and costs about 2%.

A Blueprint's parts refer to each other, so unlike the others that answer keeps what it decoded. It decodes an export only
when something asks for it, which is why assets that are no Blueprints take next to no time. After reading 631 Blueprints
of UE 5.8, the WebAssembly memory is 59 MB for Blood and 86 MB for Rust.

The project's sequences are full of keys, where Rust takes longer the larger the file is. After reading 600 of them the
memory is 5 MB for Blood and 28 MB for Rust. Of the engines' 84, many are Blueprints and maps that were saved in an older
format and only give a list of errors. Blood takes up to a quarter longer than Rust for some of those.

`compare-answers.mjs` found every answer the same, byte for byte: those packages, 90 more of 8 to 64 MB, and about 90,000
damaged copies, with errors and limits. For Blueprints that is 1,904 packages of a project and of UE 4.27, 5.7 and 5.8, and
about 35,000 damaged copies, and for sequences 814 packages of a project and of UE 4.27, 5.6, 5.7 and 5.8, and about 40,000
damaged copies, with two exceptions. Rust lists the nodes that it could not read in an order that changes from call to
call, and Blood sorts them by path. And of a package with too many exports and broken tables Rust's plain call tells the
second, but its package handle and Blood the first.

Files made to be slow or large are bounded too. One with 60,000 graphs that all list the same nodes is refused after 0.7 s,
and one with a very long name in every path after 0.4 s; Rust was not done with either in 25 s. A sequence of
17 KB whose tracks list one section a million times is refused after 0.3 s, and Rust was not done in 50 s. Blood refuses
packages whose paths have over 1 GiB of text in all, those whose exports share their bytes so often that decoding them
would take minutes or fill the memory, and sequences whose tracks share large sections too often. No package above
reaches any of these limits.

Both keep every digit of 64-bit whole numbers.

## Measuring again

In `tools/benchmarks/uasset-decode`: `make-speed-cases.py` writes the made cases, `build-speed.py` builds every variant and lists
the sizes, `run-speed.py --fastest` measures speed and memory, and `wasm-speed.mjs` measures the WebAssembly libraries.
`compare-answers.mjs` and `answers-speed.mjs` compare and time the answers for UE Shed. For
`build-speed.py --blood`, put the folders `uasset`, `dump`, `speed` and `probe` side by side.
