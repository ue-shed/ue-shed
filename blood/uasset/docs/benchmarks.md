# Speed, memory and size beside Rust

Measured on 23 December 2026 with a Ryzen 9 5950X on Windows 11, one core. Everything else
on the machine used about one of its 32 logical processors meanwhile. Rust is `crates/uasset-parser`
at `36288a19`, built as we ship it: rustc 1.100, fat link-time optimization, one codegen unit, mimalloc. Blood is 0.0.19 with
`--release --lto=full`. Both use LLVM 23.1.5. Times are medians.

Both programs load the files first and then do the same work. Where values are visited, both fold them into one number, and a
run only counts when the numbers agree. Blood reuses one `Decoder` for all packages, which its API is made for. Rust's API
gives every package storage of its own.

## Speed

**Fixtures**: 179 packages, 14.0 MB.

| Work                                                       | Rust ms | Blood ms | Rust / Blood |
| ---------------------------------------------------------- | ------: | -------: | -----------: |
| Read headers                                               |    2.88 |     0.69 |         4.20 |
| Headers with metadata, dependencies and texts, all visited |    6.12 |     5.64 |         1.09 |
| Search index: dependencies and class paths                 |    1.58 |     0.90 |         1.75 |
| Decode exports, headers already read                       |   16.69 |    10.30 |         1.62 |
| Read headers and decode exports                            |   20.19 |    11.13 |         1.81 |
| The same, and visit every value                            |   33.86 |    28.58 |         1.19 |
| The same with the text filter                              |   17.39 |    13.79 |         1.26 |
| Decode once and keep everything                            |   33.48 |    20.89 |         1.60 |

**Engine sample**: 1,053 packages from UE 4.27, 5.6, 5.7, 5.8 and one engine built from source, 148.5 MB.
Both parsers reject the same 14,257 of its 89,959 exports. Six in ten of those are from UE 4.27, and nearly all are of versions or
forms that neither supports.

| Work                                                       | Rust ms | Blood ms | Rust / Blood |
| ---------------------------------------------------------- | ------: | -------: | -----------: |
| Read headers                                               |   26.70 |     5.93 |         4.51 |
| Headers with metadata, dependencies and texts, all visited |   52.03 |    42.49 |         1.22 |
| Search index: dependencies and class paths                 |   19.58 |    10.59 |         1.85 |
| Decode exports, headers already read                       |     222 |      124 |         1.80 |
| Read headers and decode exports                            |     260 |      131 |         1.99 |
| The same, and visit every value                            |     364 |      262 |         1.39 |
| The same with the text filter                              |     245 |      176 |         1.39 |
| Decode once and keep everything                            |     409 |      205 |         2.00 |

**One kind of data at a time.** The first seven are made for this, and the last two are fixtures.

| Case                                  | Decode: Rust ms | Blood ms | Rust / Blood | Visit: Rust / Blood | Text filter: Rust ms | Blood ms | Rust / Blood |
| ------------------------------------- | --------------: | -------: | -----------: | ------------------: | -------------------: | -------: | -----------: |
| Table, every row alike                |            6.20 |     3.95 |         1.57 |                1.00 |                 1.62 |     2.30 |         0.70 |
| Array of structs, all alike           |            7.46 |     4.28 |         1.74 |                1.08 |                 2.84 |     2.44 |         1.16 |
| Rows with values of different lengths |           12.59 |     5.97 |         2.11 |                1.33 |                 2.24 |     1.97 |         1.14 |
| Rows that leave out different fields  |            6.18 |     2.64 |         2.34 |                1.38 |                 3.25 |     1.87 |         1.73 |
| One localized text in each row        |           24.27 |     8.49 |         2.86 |                1.32 |                12.34 |     8.86 |         1.39 |
| Many small exports of one class       |            1.10 |     0.72 |         1.54 |                1.09 |                 1.06 |     0.94 |         1.14 |
| Large arrays of numbers               |            9.04 |     2.45 |         3.68 |                1.73 |                0.003 |    0.002 |         1.36 |
| Curve and scalar table                |            2.88 |     1.58 |         1.82 |                1.16 |                 1.39 |     1.52 |         0.91 |
| Large level                           |           11.20 |     7.03 |         1.59 |                1.12 |                12.02 |     9.85 |         1.22 |

With the text filter nothing is decoded in most rows, and Rust replays the layout of a whole row where Blood looks at every
tag. That is why Rust wins when every row is alike.

**A new process for one package** takes 11.0 ms in Rust and 11.2 ms in Blood, almost all
of it Windows starting the process. Processor time is
9.8 and 8.1 ms, and peak private memory 12.8 and 4.5 MB.

Both parsers use one thread, so processor time is the time in the tables.

## Build settings

Milliseconds.

| Build                                              | Fixtures: visit |  text | Engine: visit |  text |
| -------------------------------------------------- | --------------: | ----: | ------------: | ----: |
| Rust as shipped (mimalloc, any x86-64)             |           33.99 | 17.41 |         363.9 | 244.8 |
| Rust with the system heap                          |           45.63 | 25.75 |         454.7 | 315.0 |
| Rust with Blood's settings (AVX2, overflow checks) |           34.52 | 17.76 |         367.8 | 248.8 |
| Blood, full link-time optimization (AVX2)          |           28.86 | 13.94 |         261.4 | 178.5 |
| Blood, any x86-64                                  |           28.74 | 14.00 |         264.4 | 178.9 |
| Blood, plain `--release`                           |           35.23 | 16.18 |         300.7 | 200.9 |

Without full link-time optimization Blood splits the program, and calls between the parts are no longer inlined.

## Memory

Peak private memory in MB, less what the loaded files take. mimalloc takes memory ahead of need, which shows most when the
files are small.

Fixtures:

| Work                                       | Rust, mimalloc | Rust, system heap | Blood |
| ------------------------------------------ | -------------: | ----------------: | ----: |
| Search index: dependencies and class paths |           21.1 |               1.5 |   0.6 |
| The same, and visit every value            |           24.5 |               9.7 |   6.5 |
| The same with the text filter              |           27.8 |               7.4 |   2.9 |
| Decode once and keep everything            |           45.0 |              41.6 |  21.1 |

Engine sample:

| Work                                       | Rust, mimalloc | Rust, system heap | Blood |
| ------------------------------------------ | -------------: | ----------------: | ----: |
| Search index: dependencies and class paths |            0.3 |               1.5 |   0.1 |
| The same, and visit every value            |           14.9 |              17.2 |  13.8 |
| The same with the text filter              |            0.7 |               3.4 |   1.4 |
| Decode once and keep everything            |          349.4 |             364.8 | 168.7 |

What Blood keeps points into the file, so whoever keeps it must keep the file too: 14.0 MB for the fixtures and 148.5 MB for
the engine sample. Rust's results stand alone.

Allocations for one pass, once warm:

| Work                            | Fixtures: Rust |  Blood | Engine: Rust |   Blood |
| ------------------------------- | -------------: | -----: | -----------: | ------: |
| Read headers                    |         71,792 |      0 |      537,649 |       0 |
| Search index                    |          6,284 |    181 |       93,492 |   1,472 |
| Read headers and decode exports |        211,415 |     83 |    2,453,391 |  28,361 |
| The same, and visit every value |        211,415 |    212 |    2,453,391 | 213,819 |
| Decode once and keep everything |        211,595 | 10,704 |    2,454,445 | 112,994 |

What Blood still allocates while it decodes and visits is wording: why a struct could not be read, and the message of an
export that failed. To keep everything it needs storage for each package.

## Size

KiB, and compressed with gzip. The library has one function that reads, decodes and visits a package. An empty library
still holds the language's runtime, so the parser alone is what is left without that.

| File                          |    Rust |  gzip | Blood |  gzip |
| ----------------------------- | ------: | ----: | ----: | ----: |
| Benchmark program             | 1,498.5 | 645.3 | 999.0 | 491.5 |
| The same with the system heap | 1,393.0 | 600.5 |       |       |
| Library (DLL)                 | 1,204.0 | 519.3 | 938.5 | 463.1 |
| Library less an empty one     | 1,104.0 | 466.8 | 881.0 | 435.4 |
| Library made for size         |   975.5 | 431.7 | 804.0 | 406.9 |
| WebAssembly                   |   936.1 | 317.5 | 872.9 | 320.7 |
| WebAssembly made for size     |   735.0 | 264.9 | 772.4 | 293.4 |

## WebAssembly

Header, decode and visit in Node.

| Build            | Fixtures ms | Engine ms | Memory, fixtures MB | Memory, engine MB |
| ---------------- | ----------: | --------: | ------------------: | ----------------: |
| Rust, for speed  |        43.2 |     494.7 |                18.9 |              14.1 |
| Blood, for speed |        46.6 |     426.6 |                16.3 |              15.3 |
| Rust, for size   |        52.1 |     565.3 |                18.9 |              14.1 |
| Blood, for size  |        47.3 |     428.5 |                16.3 |              15.3 |

Blood refuses full link-time optimization for WebAssembly.

## Building

A clean build of the dump tool with 16 jobs. Rust's includes its dependencies; Blood's has none.

| Build   |   Rust |  Blood |
| ------- | -----: | -----: |
| Release | 51.8 s | 11.8 s |
| Debug   | 21.0 s |  4.3 s |

## Measuring again

In `tools/benchmarks/uasset-decode`: `make-speed-cases.py` writes the made cases, `build-speed.py` builds every variant and lists
the sizes, `run-speed.py` measures speed and memory, and `wasm-speed.mjs` measures the WebAssembly libraries. For
`build-speed.py --blood`, put the folders `uasset`, `dump`, `speed` and `probe` side by side.
