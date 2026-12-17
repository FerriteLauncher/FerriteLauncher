# modern-mc-launcher

A Minecraft: Java Edition launcher written in Rust. The goal is a modern
desktop launcher with a gpui user interface.

Work happens in stages. **Stage 1** (this one) contains no UI: it covers
everything from reading Mojang's metadata to starting the game, and you drive
it from a small command line tool. The gpui UI will be added later on top of
the same crates.

| Stage | Scope | State |
| --- | --- | --- |
| 1 | Core crates and a CLI: install a version, pick Java, sign in, launch | Done |
| 2 | gpui desktop UI on top of `mcl-launcher` | Not started |

## Crate layout

Each crate has one job. Lower crates know nothing about higher ones, and only
the CLI (and later the UI) is a binary.

```text
front ends   mcl-cli                       (stage 2: a gpui UI crate)
facade       mcl-launcher
pipelines    mcl-install   mcl-jre   mcl-accounts
features     mcl-versions  mcl-libraries  mcl-assets  mcl-java
             mcl-auth  mcl-launch-args  mcl-process
transport    mcl-download  mcl-net
data         mcl-meta  mcl-maven  mcl-rules  mcl-paths
```

A crate only depends on crates in its own layer or below. The data crates do no I/O,
and every networked crate talks through the `mcl-net` `Transport` trait, so
all of them are tested without network access.

| Crate | Responsibility | Does I/O |
| --- | --- | --- |
| `mcl-paths` | Directory layout (`versions/`, `libraries/`, `assets/`, `runtimes/`) | No |
| `mcl-rules` | OS / architecture / feature rule evaluation | No |
| `mcl-maven` | Maven coordinates and repository paths | No |
| `mcl-meta` | Serde models for the version manifest, version JSON and asset index; `inheritsFrom` merging | No |
| `mcl-net` | Blocking HTTP `Transport` trait, a `ureq` implementation and an in-memory one for tests | Network |
| `mcl-download` | Parallel downloads with SHA-1 / size checks, retries, progress, cancellation | Network, disk |
| `mcl-versions` | Fetch and cache the manifest and version JSON files; resolve inheritance chains | Network, disk |
| `mcl-libraries` | Classpath, native archives and library download plan; native extraction | Disk |
| `mcl-assets` | Asset index, object downloads, legacy `virtual` / `resources` copies | Network, disk |
| `mcl-java` | Find installed Java runtimes, read their version, pick one | Runs `java` |
| `mcl-jre` | Download the Java runtime that Mojang publishes for a version | Network, disk |
| `mcl-auth` | Offline sessions and the Microsoft / Xbox Live / Minecraft services sign-in chain | Network |
| `mcl-accounts` | Store accounts (and refresh tokens) in a JSON file | Disk |
| `mcl-launch-args` | Build JVM and game arguments from a version JSON | No |
| `mcl-process` | Spawn the game and stream its output | Process |
| `mcl-install` | Install pipeline: manifest, version, client and libraries, assets, natives | Network, disk |
| `mcl-launcher` | Ties everything together for front ends and reports `LaunchEvent`s | All |
| `mcl-cli` | The `mcl` command line tool | All |

## Usage

```sh
cargo build --release
target/release/mcl versions                 # release versions (--all for snapshots)
target/release/mcl install 1.21.1           # download without starting
target/release/mcl launch latest-release --offline Steve
target/release/mcl launch 1.21.1 --memory 4096 --width 1280 --height 720
target/release/mcl launch 1.21.1 --dry-run --offline Steve   # print the command line
target/release/mcl java                     # list Java runtimes found
```

Microsoft accounts (needed for online servers and Realms):

```sh
target/release/mcl login --client-id <azure-application-id>
target/release/mcl accounts                 # list, add-offline, select, remove
target/release/mcl launch 1.21.1            # uses the selected account
```

`login` prints a URL and a code. You open the URL in a browser, enter the
code and sign in there; the launcher never sees your password.

Data goes to the platform data directory (`~/.local/share/modern-mc-launcher`
on Linux, `~/Library/Application Support/modern-mc-launcher` on macOS,
`%APPDATA%\modern-mc-launcher` on Windows). Use `--root` or `MCL_ROOT` to
change it. `--manifest-url`, `--assets-url` and `--runtime-index-url` (or the
`MCL_*` environment variables) point the launcher at a mirror.

## Testing

```sh
cargo test --workspace        # unit tests; no network needed
bash tests/e2e/run.sh         # end-to-end launch against a local fake mirror
```

The end-to-end test compiles a stand-in for the game (a
`net.minecraft.client.main.Main` that prints what it received), serves a fake
manifest, version JSON, libraries, natives, assets and Java runtime on
`127.0.0.1`, runs `mcl launch` and checks that the game got the right
classpath, natives directory, asset directory, log configuration and
arguments. It then stops the mirror and checks that relaunching works
offline.

## Limitations

### Stage 1: core crates and CLI

What was verified and what was not:

- The whole launch path was verified end to end against the local fake
  mirror described above, on Linux x86_64. It was **not** run against
  Mojang's real servers, because the development environment could not
  reach them, and the real game window was not opened (no display). The
  data models follow the published file formats and are covered by fixture
  tests, but a real download of a current version is still to be confirmed.
- The Microsoft sign-in chain is covered by tests against recorded-shape
  responses only. It has not been run against the live Microsoft, Xbox Live
  and Minecraft services.
- Windows and macOS code paths (path layout, `javaw.exe`,
  `-XstartOnFirstThread`, classpath separator) are written but untested.

Functional limits:

- **Sign-in needs your own approved client id.** Mojang only lets
  applications it has approved call the Minecraft services API, so no client
  id is bundled. Without one, use offline mode.
- **Offline mode** works for singleplayer and offline-mode servers only.
- **Tokens are stored in plain JSON** (`accounts.json`, owner-only
  permissions on Unix). The OS keychain is not used.
- **Java selection:** an exact major version match is preferred. For
  versions that need Java 16 or newer, a newer Java is accepted; versions
  that need Java 8 only accept Java 8. If nothing fits, the Java runtime
  published by Mojang is downloaded. Mojang does not publish runtimes for
  every platform (for example Linux on ARM), so there you must install Java
  yourself or pass `--java`.
- **Runtime downloads** use the uncompressed files from Mojang's runtime
  index, not the LZMA ones, so they are larger than necessary.
- **Mod loaders:** a version JSON that uses `inheritsFrom` (for example a
  Fabric or Quilt profile placed in `versions/<id>/`) is resolved and
  launched. Installers that run post-processing steps (Forge, NeoForge) are
  not supported.
- **OS version is not detected**, so rules that match on `os.version` never
  apply. In the official data this only affects an old Windows 10
  workaround argument.
- **Natives are extracted to `versions/<id>/natives`**, so starting the
  same version twice at the same time is not supported.
- **One game directory per launch**; there is no instance management yet
  (use `--game-dir`).
- **Downloads are not resumed.** An interrupted file starts again from
  zero. Progress counts bytes of retried attempts twice.
- **Quick Play:** `--world` and `--server` are supported; the Quick Play
  log file (`quickPlayPath`) is not.
- **Very old versions** (before 1.6, which use `map_to_resources`) are
  handled by the code but untested, and they may try to reach skin and
  sound servers that no longer exist.
- The CLI has no cancel command; stopping it with Ctrl+C stops downloads
  but may leave `*.mcl-part` files behind (they are replaced on the next
  run).

### Stage 2: gpui UI

Not started. Known constraints will be recorded here once the UI exists.

### Because of library

Limits that come from a dependency rather than from this code:

- **`ureq` is blocking and HTTP/1.1 only.** Downloads run on a pool of OS
  threads (16 by default) instead of async tasks, and each asset is a
  separate request without HTTP/2 multiplexing. The future UI will have to
  run installs on background threads rather than on gpui's executor.
- **`ureq` proxy support reads environment variables only**
  (`ALL_PROXY`, `HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`). System proxy
  settings, PAC files and the Windows registry proxy are not used (the
  optional `win-system-proxy` feature is not enabled).
- **`zip` is built with the `deflate` method only.** Native archives that
  use other compression methods (bzip2, zstd, LZMA) cannot be extracted.
  Mojang's archives use deflate.
- **`serde` untagged enums** are used for the argument and argument-value
  shapes in version JSON. An argument in an unexpected shape fails the whole
  file with a generic "did not match any variant" message instead of
  pointing at the bad entry.
- **`regex`** has no look-around or back-references. An `os.version`
  pattern that uses them fails to compile and its rule is treated as not
  matching.
- **`rustls-platform-verifier`** (through `ureq`) trusts the operating
  system's certificate store. HTTPS through an intercepting proxy works only
  if its certificate is installed system-wide.

## License

MIT OR Apache-2.0
