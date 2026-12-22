# Ferrite

<img src="assets/icons/ferrite.svg" alt="Ferrite icon" width="96" height="96">

Ferrite is a Minecraft: Java Edition launcher written in Rust. The goal is a
modern desktop launcher with a gpui user interface.

Work happens in stages. **Stage 1** contains no UI: it covers everything
from reading Mojang's metadata to starting the game, and you drive it from
the `ferrite` command line tool. **Stage 2** adds the desktop window
(`ferrite-ui`, see [Desktop app](#desktop-app)) on top of the same crates;
both front ends share one data directory and behave the same.

| Stage | Scope | State |
| --- | --- | --- |
| 1 | Core crates and a CLI: install a version, pick Java, sign in, launch | Done |
| 1b | Mod loaders: Fabric and NeoForge | Done |
| 1c | Launch profiles: named, saved launch settings | Done |
| 1d | Game sandbox: confine the started game to its files, optionally offline | Done (Linux), unverified (macOS, Windows) |
| 1e | Mods: search Modrinth and CurseForge, add, update and remove mods of a profile | Done, unverified against the real services |
| 1f | Mods check: every jar's required mods, versions and incompatibilities, on demand and before each launch | Done |
| 1g | Dependency overrides: make the loader ignore what a mod declares about another mod, without changing its jar | Done; real loaders read the files, games not started with them |
| 1h | Git history: keep a profile's whole game directory in git, committed before each launch and after the game exits, optionally pushed | Done (Linux, with the git command) |
| 1i | Changing what a profile runs: Minecraft and loader versions (checked before saving), the Java version, and the version's libraries (another version, a local jar, left out, added) | Done |
| 1j | Modpacks: import a Modrinth `.mrpack` or a CurseForge modpack (from a file or by name) as a new profile | Done; Modrinth packs tried for real (Fabric and NeoForge games started), CurseForge only against a fake API |
| 1k | Resource packs and shaders: search Modrinth and CurseForge, add (or copy a local `.zip`), switch on, update and remove per profile; Iris added for shaders | Done; Modrinth tried for real (pack and shader loaded in a started game), CurseForge only against a fake API |
| 1p | Profile templates: a mod loader, mods, packs and settings saved apart from any Minecraft version; a new profile from a template gets the versions that fit its Minecraft version | Done; against a fake Modrinth only |
| 1q | Profile servers: a dedicated server per profile (vanilla, Fabric, NeoForge) that shares the profile's mods that work on a server, with mods left out or added for the server alone; console, EULA, server.properties | Done; real servers installed and started up to their EULA stop, a full run only against a fake server |
| 2 | gpui desktop UI on top of `ferrite-launcher`: profiles, play and console, accounts, mods, resource packs and shaders, modpack import, sandbox, libraries and git history | Done on Linux (Wayland, tried under sway); not built or run on Windows or macOS |

## Crate layout

Each crate has one job. Lower crates know nothing about higher ones, and only
the CLI and the UI are binaries.

```text
front ends   ferrite-cli   ferrite-ui (ui/, its own workspace)
app          ferrite-app
facade       ferrite-launcher
pipelines    ferrite-install   ferrite-jre   ferrite-accounts  ferrite-loaders
             ferrite-loader-installer  ferrite-profiles  ferrite-confine
             ferrite-mods  ferrite-loader-overrides  ferrite-modpack-import
             ferrite-mod-list  ferrite-server
features     ferrite-versions  ferrite-libraries  ferrite-assets  ferrite-java
             ferrite-auth  ferrite-launch-args  ferrite-process
             ferrite-fabric  ferrite-neoforge  ferrite-processors  ferrite-jar
             ferrite-sandbox-linux  ferrite-sandbox-macos  ferrite-sandbox-windows
             ferrite-seccomp  ferrite-modrinth  ferrite-curseforge
             ferrite-mod-scan  ferrite-mod-check  ferrite-library-patch
             ferrite-mrpack  ferrite-cfpack  ferrite-skin
transport    ferrite-download  ferrite-net
data         ferrite-meta  ferrite-maven  ferrite-rules  ferrite-paths
             ferrite-maven-metadata  ferrite-install-profile  ferrite-profile
             ferrite-templates
             ferrite-sandbox  ferrite-mod  ferrite-url  ferrite-mod-version
             ferrite-mod-metadata  ferrite-dep-override  ferrite-library-override
             ferrite-modpack
```

A crate only depends on crates in its own layer or below. The data crates do
no I/O, and every networked crate talks through the `ferrite-net` `Transport` trait, so
all of them are tested without network access.

| Crate | Responsibility | Does I/O |
| --- | --- | --- |
| `ferrite-paths` | Directory layout (`versions/`, `libraries/`, `assets/`, `runtimes/`) | No |
| `ferrite-rules` | OS / architecture / feature rule evaluation | No |
| `ferrite-maven` | Maven coordinates and repository paths | No |
| `ferrite-meta` | Serde models for the version manifest, version JSON and asset index; `inheritsFrom` merging | No |
| `ferrite-net` | Blocking HTTP `Transport` trait, a `ureq` implementation and an in-memory one for tests | Network |
| `ferrite-download` | Parallel downloads with SHA-1 / size checks, retries, progress, cancellation | Network, disk |
| `ferrite-versions` | Fetch and cache the manifest and version JSON files; resolve inheritance chains | Network, disk |
| `ferrite-libraries` | Classpath, native archives and library download plan; native extraction | Disk |
| `ferrite-assets` | Asset index, object downloads, legacy `virtual` / `resources` copies | Network, disk |
| `ferrite-java` | Find installed Java runtimes, read their version, pick one | Runs `java` |
| `ferrite-jre` | Download the Java runtime that Mojang publishes for a version, or for a Java version | Network, disk |
| `ferrite-auth` | Offline sessions and the Microsoft / Xbox Live / Minecraft services sign-in chain | Network |
| `ferrite-accounts` | Store accounts in a JSON file and their tokens in the OS keychain | Disk, keychain |
| `ferrite-launch-args` | Build JVM and game arguments from a version JSON | No |
| `ferrite-process` | Spawn the game (or let a sandbox backend spawn it) and stream its output | Process |
| `ferrite-install` | Install pipeline: manifest, version, client and libraries, assets, natives | Network, disk |
| `ferrite-maven-metadata` | Parse `maven-metadata.xml` (version lists) | No |
| `ferrite-install-profile` | Models for a Forge-format `install_profile.json`; token and data-value resolution | No |
| `ferrite-jar` | Read jar files from disk or memory: entries, size-limited reads, extraction, `Main-Class` from the manifest | Disk |
| `ferrite-fabric` | Fabric meta API: game and loader versions, profile JSON install | Network, disk |
| `ferrite-neoforge` | NeoForge version list, Minecraft version mapping, installer download | Network |
| `ferrite-processors` | Run installer processors (`java -cp ... Main`) and check their outputs | Runs `java` |
| `ferrite-loader-installer` | Install from a Forge-format installer jar: bundled libraries, downloads, processors, version JSON | Network, disk |
| `ferrite-loaders` | Loader pipeline: pick a version, get the installer or profile, install the base game first, fall back to what is installed when offline | Network, disk |
| `ferrite-profile` | Launch profile model: settings, validation, ids, partial edits | No |
| `ferrite-profiles` | Store profiles as JSON files; selection, unique names, safe deletes | Disk |
| `ferrite-templates` | Profile templates: a loader, mods and packs named by project (not file), settings for new profiles; validation and a JSON file store | Disk |
| `ferrite-sandbox` | Sandbox levels and the policy for a launch: which paths, devices and sockets the game may use, its environment and extra JVM arguments | No |
| `ferrite-seccomp` | Build and install a seccomp BPF filter that refuses network sockets | Process (Linux) |
| `ferrite-sandbox-linux` | Turn a policy into a Landlock ruleset (plus the seccomp filter) that the child applies to itself | Process (Linux) |
| `ferrite-sandbox-macos` | Turn a policy into a Seatbelt profile and wrap the command in `sandbox-exec` | No |
| `ferrite-sandbox-windows` | Give an AppContainer access to the policy's paths and start the game in it with a job object | Disk, process (Windows) |
| `ferrite-confine` | Pick the mechanism for the current OS, create the game's private directories, apply the sandbox to a launch | Disk |
| `ferrite-url` | Percent-encoding, path segments and query strings, so user input cannot change the shape of an API URL | No |
| `ferrite-mod` | Source-independent mod model: projects, versions, files, dependencies, the `ModProvider` trait, version choice, safe jar names and the installed-mods record | No |
| `ferrite-mod-version` | Compare mod version strings; Fabric version predicates and Maven version ranges | No |
| `ferrite-mod-metadata` | Parse `fabric.mod.json`, `neoforge.mods.toml` / `mods.toml` and jar-in-jar lists: mod ids, versions, provided ids, every relation (required, recommended, optional, incompatible, discouraged) and the language loader | No |
| `ferrite-mod-scan` | Read the mods inside a jar (following nested jars, with size and depth limits) and index a `mods` folder by the ids it provides | Disk |
| `ferrite-mod-check` | Check an indexed `mods` folder against the game (Minecraft, loader, FancyModLoader and Java versions): missing or out-of-range requirements, incompatible mods, wrong-loader and duplicate jars; dependency overrides are applied as the loader applies them | No |
| `ferrite-dep-override` | Dependency override model ("mod `a` ignores what it declares about `b`"), parsing and validation | No |
| `ferrite-loader-overrides` | Write dependency overrides into Fabric's `config/fabric_loader_dependencies.json` and NeoForge's `config/fml.toml`, keep entries written by hand, remove what no longer applies, refuse symbolic links | Disk |
| `ferrite-library-override` | Library override model ("use version `x` of `group:artifact`", a local jar, leave it out, add one), parsing and validation | No |
| `ferrite-library-patch` | Apply library overrides to a version's libraries and to the JVM arguments that name library files (NeoForge's module path) | No |
| `ferrite-modrinth` | Modrinth API v2: search, project, versions filtered by loader and Minecraft version (mods, resource packs, shaders); modpacks and their versions, versions by file hash, projects by id | Network |
| `ferrite-curseforge` | CurseForge Core API (with an API key): search, mod, files filtered by loader and Minecraft version (mods, resource packs, shaders); modpacks and their files, files and projects (with their class) by id | Network |
| `ferrite-mods` | Mods of one game directory: plan with dependencies (from the services and from the jars), checksum-verified download, record, update, remove | Network, disk |
| `ferrite-pack` | Resource pack and shader pack model: the two kinds and their folders, which versions fit (Minecraft version, shader format), the `PackProvider` trait, safe `.zip` names and the installed-packs record | No |
| `ferrite-packs` | Resource packs and shaders of one game directory: search, plan, checksum-verified download, record, update, remove; copy a local `.zip` in with a look at its contents; list files added by hand | Network, disk |
| `ferrite-pack-options` | Switch resource packs on and off in `options.txt` and pick the shader pack in Iris's or Oculus's settings file, keeping every other line | Disk |
| `ferrite-modpack` | Format-independent modpack model: pack details and loader, the files a pack installs, safe paths inside the game directory, the hosts a pack may download from, the record of an imported pack | No |
| `ferrite-mrpack` | Parse `modrinth.index.json` of a Modrinth `.mrpack` | No |
| `ferrite-cfpack` | Parse `manifest.json` of a CurseForge modpack zip | No |
| `ferrite-modpack-import` | Import a pack into an empty game directory: open the zip, look up its files, download them with checksums, copy the overrides (with size limits), write the installed-mods, installed-packs and pack records, put hand-downloaded files in place | Network, disk |
| `ferrite-mod-list` | Mod lists: write a game directory's mods as a Modrinth `.mrpack` or CurseForge zip that names where each mod comes from (no jar files), and plan adding such a list to a profile with version and dependency checks | Network, disk |
| `ferrite-skin` | Skins and capes: read skin and cape pictures as the game does (old 64 x 32 skins, opaque base layer), the default skin the game picks for a UUID, a software renderer of the player model for previews, and the Minecraft services calls that read and change a Microsoft account's skin and cape | Network |
| `ferrite-server` | The dedicated server of a profile: server files for vanilla (Mojang's server jar), Fabric (its server libraries) and NeoForge (its installer with `--installServer`), the record of the install, which profile mods the server shares (what Modrinth or a Fabric jar says about servers, then what the user left out or kept) and copying them into the server's `mods` folder, `eula.txt`, `server.properties`, the start command | Disk, process |
| `ferrite-git` | Git history of a game directory through the `git` command, with the git directory kept outside it: create, commit when something changed, remotes, push | Disk, process, network |
| `ferrite-launcher` | Ties everything together for front ends and reports `LaunchEvent`s | All |
| `ferrite-app` | What both front ends share: settings of the app, background jobs with cancellation and per-profile locks, progress folding, errors turned into a title, causes and a hint, and flows (sign-in, play, profile saving, mods, packs, modpack import, git history, skin and cape) | All |
| `ferrite-cli` | The `ferrite` command line tool | All |
| `ferrite-ui` | The desktop window, built with gpui and gpui-component; views and view state only | All |

## Usage

```sh
cargo build --release
target/release/ferrite versions                 # release versions (--all for snapshots)
target/release/ferrite install 1.21.1           # download without starting
target/release/ferrite launch latest-release    # as the selected account
target/release/ferrite launch 1.21.1 --memory 4096 --width 1280 --height 720
target/release/ferrite launch 1.21.1 --dry-run --offline Steve   # print the command line
target/release/ferrite java                     # list Java runtimes found
```

Starting the game needs a Microsoft account that owns Minecraft: Java
Edition:

```sh
target/release/ferrite login --client-id <azure-application-id>
target/release/ferrite accounts                 # list, add-offline, select, remove
target/release/ferrite launch 1.21.1            # uses the selected account
target/release/ferrite launch 1.21.1 --offline Steve   # without a network, under any name
```

**Offline play is for owners of the game.** `--offline`, stored offline
accounts and the command line that `--dry-run` prints all need a
Microsoft account that is signed in here and confirmed to own Minecraft:

- *Confirmed* means that Minecraft services returned the account's
  Minecraft profile at its last sign-in or token refresh. They answer
  "not found" for an account without the game, and such a sign-in fails.
- `accounts.json` remembers which services address confirmed it
  (`ownership_service`), and the account's tokens must still be in the
  keychain. Expired tokens are fine and nothing is sent, so an owner can
  play without a network for as long as they stay signed in.
- Removing the account ends offline play, unless another owner is signed
  in. So does a token refresh that finds the account no longer has the
  game; the next one that finds it again restores it. Services that do not
  answer change nothing.
- An address given with `--services-url` or in the settings confirms
  nothing, and an account signed in only through one cannot start the game.
- Offline accounts stored by earlier versions stay in the list and follow
  the same rule.

The check is in `ferrite-launcher` (`Launcher::require_owner`, called by
`Launcher::command`, which every start goes through), so the command and
the desktop app cannot differ. A profile's server is not affected.

Skin and cape of a Microsoft account (the selected one, or `--account`):

```sh
target/release/ferrite skin show                        # skin, arm model, cape, owned capes
target/release/ferrite skin set my-skin.png --model slim  # upload (64 x 64 or 64 x 32 PNG)
target/release/ferrite skin set --model classic         # same picture, other arms
target/release/ferrite skin reset                       # back to the default skin
target/release/ferrite cape                             # list owned capes
target/release/ferrite cape use Migrator                # by name or id
target/release/ferrite cape hide
target/release/ferrite skin preview my-skin.png --model slim --yaw 180 -o back.png
target/release/ferrite skin preview -o me.png           # the account's skin and cape
target/release/ferrite skin keep                        # put this skin and cape back at every launch
target/release/ferrite skin keep --off
target/release/ferrite skin library                     # skins to choose from later
target/release/ferrite skin library add a.png b.png     # named after the files; --name, --model
target/release/ferrite skin library rename a "Red Knight"
target/release/ferrite skin library remove "Red Knight"
target/release/ferrite skin use "Red Knight"            # upload a library skin with its arms
```

`skin preview` draws the player with the outer layer (and a cape) from
any side and saves a PNG; it needs no account when given a file. An
offline account always shows the default skin the game picks from its
name (one of the nine characters since 1.19.3); `skin show` names it, and
there is nothing to change. `--services-url` (`FERRITE_SERVICES_URL`)
replaces `https://api.minecraftservices.com` for the sign-in's
Minecraft steps and for these calls, for tests.

`skin keep` is for a skin that other launchers, the Minecraft website or
another device keep changing: Ferrite remembers the account's skin
picture, arm model and cape as they are now (in `kept-looks/<uuid>.json`
and `.png` under the data directory, out of a sandboxed game's reach),
and before every launch with that account it reads the profile from
Minecraft services and sends back only what differs. A launch with the
look in place costs one request. Skins and capes changed later with
Ferrite (the commands above or the desktop app) become the kept ones. A
failure (no network, a refused sign-in, a cape the account no longer
owns) is a warning, and the game starts anyway. It is kept per account,
not per profile, because Minecraft services hold one skin per account
for every game; removing the account forgets it. The desktop app has the
same switch on the skin and cape page.

The skin library keeps skins to choose from later, shared by all
accounts, in `skin-library/` under the data directory (`library.json`
and one PNG per skin). Skins come in two ways: added from files (`skin
library add`, or the desktop page), and by themselves when Ferrite reads
an account's skin (`skin show`, `skin set`, the desktop page, a kept look
put back): the own skin in use and any other own skin the profile still
lists. Minecraft services keep no history of earlier skins and the
documented profile lists only the skin in use, so the skins listed are
the ones Ferrite has seen since; skins used before Ferrite are not
there. A skin is listed once however often it is added or seen: its id is
a hash of its pixels as the game draws them, and a skin uploaded from the
library stays one entry even when Minecraft services store the file
changed. `skin use` uploads a library skin like `skin set` does, so with
a kept look the chosen skin becomes the kept one. The game's default
skins stay out (`skin reset` reaches them), and removing a skin from the
library changes no account.

`login` prints a URL and a code. You open the URL in a browser, enter the
code and sign in there; the launcher never sees your password.

The account's tokens (the Minecraft access token and the Microsoft refresh
token) are kept in the system keychain: the login keychain on macOS,
Credential Manager on Windows, and the Secret Service (GNOME Keyring,
KWallet) on Linux. They appear there under the service `ferrite` as
`<uuid>/access-token` and `<uuid>/refresh-token`. `accounts.json` holds only
the name, UUID, token expiry and client id. `login` checks that the
keychain works before it shows the code, and `accounts remove` deletes the
account's entries. Offline accounts have no tokens of their own.

Data goes to the platform data directory (`~/.local/share/ferrite`
on Linux, `~/Library/Application Support/ferrite` on macOS,
`%APPDATA%\ferrite` on Windows). Use `--root` or `FERRITE_ROOT` to
change it. `--manifest-url`, `--assets-url` and `--runtime-index-url` (or the
`FERRITE_*` environment variables) point the launcher at a mirror.

Mod loaders:

```sh
target/release/ferrite loader list fabric --game 1.21.1     # loader versions (--all for betas)
target/release/ferrite loader list neoforge --game 1.21.1
target/release/ferrite loader install fabric 1.21.1         # prints the id to launch
target/release/ferrite loader install neoforge --loader-version 21.1.77
target/release/ferrite launch 1.21.1 --loader neoforge --offline Steve   # install and launch in one step
target/release/ferrite launch fabric-loader-0.16.9-1.21.1 --offline Steve
```

Without `--loader-version`, the newest stable loader for that Minecraft
version is used. A loader install first installs the Minecraft version it
is based on (and its Java runtime, which the NeoForge installer needs).
`--fabric-meta-url` and `--neoforge-maven-url` (`FERRITE_FABRIC_META_URL`,
`FERRITE_NEOFORGE_MAVEN_URL`) point at mirrors.

How NeoForge is installed: the launcher downloads the NeoForge installer
jar but never runs the installer's own program. It reads
`install_profile.json` and `version.json` from the jar, copies the libraries
bundled in it, downloads the rest, and runs each client-side processor
listed in the profile with `java -cp <classpath> <Main-Class> <args>`. A
processor whose outputs already exist with the expected SHA-1 is skipped.
The version JSON is written last, so an interrupted install is not
launchable and is redone on the next run. Fabric needs no installer: its
profile JSON comes from the Fabric meta service.

Profiles (saved launch settings, one game directory each by default):

```sh
target/release/ferrite profile create "Modded 1.21" 1.21.1 --loader fabric --memory 4096
target/release/ferrite profile create PvP 1.8.9 --game-dir shared --resolution 1280x720
target/release/ferrite profile list                  # * marks the selected profile
target/release/ferrite profile show "Modded 1.21"    # --json for scripts
target/release/ferrite profile edit pvp --loader neoforge --loader-version 21.1.77 --memory default
target/release/ferrite profile copy pvp "PvP test"   # settings only, not game files
target/release/ferrite profile select pvp
target/release/ferrite profile launch --offline Steve          # the selected profile
target/release/ferrite profile launch "Modded 1.21" --dry-run
target/release/ferrite profile delete "PvP test" --delete-game-dir
```

A profile stores the Minecraft version (or `latest-release` /
`latest-snapshot`), the mod loader and an optional pinned loader version,
the game directory (`instance`: its own `instances/<id>`, `shared`: the
launcher-wide `game`, or a path), the Java (`auto`, a Java version such as
`21`, or a path) and whether a runtime may be downloaded, changes to the
version's libraries, maximum and initial memory, window size, extra
JVM and game arguments, and the account to play as. On `edit`, only the
flags given change; `default` resets a value (`--memory default`,
`--account default`), `--loader none` removes the loader and
`--loader-version latest` unpins it. Profiles are found by id or by name
(ignoring case).

Each profile is a file `profiles/<id>.json` under the data directory, and
the selected profile is kept in `profiles/_state.json`. The id comes from
the name when the profile is created and never changes, so renaming a
profile keeps its files. Front ends use the same data through
`ferrite-launcher`: `Launcher::profiles()` returns the store,
`LauncherConfig::apply_profile` takes over a profile's settings and
`Launcher::prepare_profile` installs its version and loader.

Changing what an existing profile runs:

```sh
target/release/ferrite profile edit "Modded 1.21" --version 1.21.4      # checked before it is saved
target/release/ferrite profile edit "Modded 1.21" --loader-version 0.16.14
target/release/ferrite profile edit "Modded 1.21" --java 21             # a Java version, `auto` or a path
target/release/ferrite profile install "Modded 1.21"                    # download it now instead of at launch
target/release/ferrite profile library list --profile "Modded 1.21"     # * marks what an override put there
target/release/ferrite profile library set org.lwjgl:lwjgl 3.3.4 --repo https://repo1.maven.org/maven2/ --profile "Modded 1.21"
target/release/ferrite profile library set org.ow2.asm:asm 9.11.1 --profile neo     # from the same repository
target/release/ferrite profile library set com.example:lib --file ./lib-patched.jar --profile "Modded 1.21"
target/release/ferrite profile library add org.example:extra:1.0 --repo https://maven.example.org/ --profile "Modded 1.21"
target/release/ferrite profile library remove org.example:unwanted --profile "Modded 1.21"
target/release/ferrite profile library reset org.lwjgl:lwjgl --profile "Modded 1.21"   # or --all
```

When `create` or `edit` changes the Minecraft version, the loader or its
version, or Java, the launcher first checks the result against the version
manifest and the loader's version list: an unknown Minecraft version, a
loader that does not support it, or a pinned loader version that does not
exist (or, for NeoForge, is for another Minecraft version) stops the edit
and nothing is saved; `--force` saves anyway. A Java version or Java path
that is not the one the Minecraft version asks for only warns. Without a
network, the checks that need one are skipped with a warning.

Changing the Minecraft version of a NeoForge profile unpins its NeoForge
version (every NeoForge build is made for one Minecraft version) unless
`--loader-version` is given in the same edit; the newest NeoForge for the
new version is used. A pinned Fabric Loader stays, because it runs on
many Minecraft versions. The new version and loader are installed at the
next launch or with `ferrite profile install`; the old ones stay on disk
for other profiles. After the change the CLI says how many of the
profile's mods were added for the old version (`ferrite mod update` gets
versions for the new one; the mods check before the launch catches the
rest) and reminds you of library overrides, which may not fit the new
version.

`--java 21` (also `java21`, or `1.8` for Java 8) makes the profile run on
exactly that Java version, whatever the Minecraft version asks for: an
installed Mojang runtime of that version, then a Java found on the system,
then Mojang's runtime of that version downloaded (unless downloads are
off for the profile). Mojang publishes Java 8, 16, 17, 21 and 25 runtimes
(not every one for every platform). `--java auto` goes back to what the
version asks for, and a path still picks one executable. `ferrite launch
--java 21` works the same for one launch.

Library overrides change the libraries of the version a profile launches
(the game's own and its mod loader's), and are applied every time it is
installed or launched; the files in `libraries/` that other profiles use
are not touched. `set` names a library as `group:artifact` (the jar and
all its natives) or `group:artifact:classifier` (only that one). A new
version is downloaded from the repository the library came from, or from
`--repo`; its checksum is taken from the `.sha1` file the repository
publishes next to the jar, and a jar with none is downloaded unchecked
with a warning. `--file` copies a jar into
`libraries/ferrite-local/<sha1>/` and checks that SHA-1 before each launch;
it replaces only the jar without a classifier, or the one whose classifier
is named. `remove` leaves a library out and `add` puts a new one at the
end of the classpath (from Mojang's library server unless `--repo` is
given). JVM arguments that name a replaced jar by path, like NeoForge's
module path (`-p`), are changed to the new path. When the version is
installed, `set`, `add` and `remove` say right away when an override
matches no library, would leave out a module-path jar, or names a version
the repository does not have. Overrides are kept in the profile
(`library_overrides`), one per library.

Front ends use the same pieces: `Launcher::check_versions` for the checks
before saving, `JavaSetting::Version` for a Java version,
`Profile::set_library_override` and `Launcher::profile_libraries` for the
libraries, and `Launcher::prepare_profile` to install.

Sandbox (keeps untrusted mods away from the rest of your files):

```sh
target/release/ferrite sandbox                                  # what this machine supports
target/release/ferrite launch 1.21.1 --sandbox filesystem --offline Steve
target/release/ferrite profile create "Untrusted pack" 1.21.1 --loader fabric --sandbox filesystem
target/release/ferrite profile edit "Untrusted pack" --sandbox strict
target/release/ferrite profile launch "Untrusted pack" --sandbox off   # override once
```

Levels:

- `off` (default): the game runs like with any other launcher.
- `filesystem`: the game can read and write only its game directory, read
  (but not change) the shared `versions`, `libraries` and `assets`
  directories and its Java runtime, and use the system files, devices and
  display, audio and GPU connections a game needs. Your home directory,
  other profiles, `accounts.json` and other programs' data are out of
  reach. It gets a clean environment (no tokens or keys from your shell)
  and private `HOME`, temp and native-library directories under
  `<game dir>/.ferrite-sandbox/`.
- `strict`: `filesystem`, and the game cannot open network connections
  (IPv4, IPv6 and other non-local sockets). Singleplayer works; online
  servers, LAN worlds, skins and Realms do not.

The sandbox is applied by the launcher when it starts the game, with no
extra program to install: Landlock and seccomp on Linux, the system
`sandbox-exec` on macOS, an AppContainer on Windows. If the level asked
for cannot be applied, the launch fails with a message; it never
silently runs unconfined. See the Stage 1d limits for what each level
does not cover.

Mods (for profiles with a mod loader):

```sh
target/release/ferrite mod search sodium                    # Modrinth, selected profile
target/release/ferrite mod search jei --source curseforge --profile "Modded 1.21"
target/release/ferrite mod versions sodium                  # fitting versions, newest first
target/release/ferrite mod add sodium lithium               # newest release + required dependencies
target/release/ferrite mod add curseforge:jei --channel beta
target/release/ferrite mod add modrinth:sodium --version <version-id> --dry-run
target/release/ferrite mod list                             # --json for scripts
target/release/ferrite mod update --check                   # then without --check to apply
target/release/ferrite mod remove iris                      # --with-unused also removes Sodium
target/release/ferrite mod check                            # requirements of every jar in mods/
target/release/ferrite mod check --profile "Modded 1.21" --json
target/release/ferrite mod export                           # <profile>.mrpack, a Modrinth mod list
target/release/ferrite mod export --format curseforge -o mods.zip
target/release/ferrite mod import friends.mrpack --dry-run  # add a list's mods to the profile
```

Mods are looked up for the profile's Minecraft version and loader
(`latest-release` is resolved through the version manifest first), so
search results and the picked file always fit the profile. A project is
named by its id or slug; `modrinth:` or `curseforge:` in front picks the
source (default: `--source`, which defaults to Modrinth). Without
`--version`, the newest version in the `--channel` (release by default)
is used; required dependencies come along unless `--no-deps` is given,
and optional ones are only listed. Every file is checked against the
SHA-1 the service publishes before it is kept, and nothing is recorded
unless all files of an install arrived.

Before installing, the launcher also reads each new jar (its
`fabric.mod.json` or `neoforge.mods.toml`, and the jars bundled inside
it) and every jar already in `mods/`, including ones put there by hand.
A mod the jar requires but no jar provides is looked up by its mod id,
first on the mod's own source and then on the other one, and installed
with the rest. A dependency that a jar in the folder already contains is
not downloaded again, the same mod is not installed from two sources,
and a mod id that cannot be found anywhere is printed as a `warning:`
with the mods that need it. Files read during planning are kept in
`<root>/cache/mods` until they are installed, so nothing is downloaded
twice.

A profile's mods can be shared as a **mod list**: `mod export` writes a
Modrinth `.mrpack` (the default; the Modrinth App, Prism Launcher,
ATLauncher and others read it) or a CurseForge modpack zip (the
CurseForge app, Prism Launcher and others). The list holds only where
each mod is downloaded from, never a jar: for Modrinth, every jar is
looked up on Modrinth by its SHA-1 and listed with its CDN address,
SHA-1 and SHA-512, also when it was installed from CurseForge or by hand;
for CurseForge, mods from CurseForge are listed by their project and file
ids and other jars are looked up by CurseForge's fingerprint (with an API
key). A jar the source does not know is left out and named, with the
reason. `mod import` adds a list (from Ferrite or another launcher) to
an existing profile: mods already installed stay, a listed version that
does not fit the profile's Minecraft version or loader is replaced by the
newest fitting version of the same mod, required dependencies come along
as with `mod add`, and mods with no fitting version or that CurseForge
keeps to its own site are named. A list's overrides (configs and files
it carries) are not copied; `modpack import` does that for a new profile.

The launcher records what it installed in `<game dir>/ferrite-mods.json`
(source, project, version, file, checksum, target, and whether it was
asked for or pulled in as a dependency). `list` also shows jar files in
`mods/` that it did not install; those are never changed or removed, and
installing a mod whose file name is already taken by such a file fails.
`list` names, for each mod, the installed mods that require it; it does
not mark mods that came in as dependencies, since many of them (Sodium,
pulled in by Iris) are ones you use on their own. `remove` refuses to
remove a mod that another installed mod requires (unless `--force`). It
keeps the mods that only the removed one still needed and names them;
`--with-unused` removes those too. `update` moves every mod to the
newest version in its own channel, also after the profile's Minecraft
version changed.

`mod check` reads every jar in the profile's `mods` folder, also ones
added by hand, and checks what each mod (and each mod bundled inside it)
declares against the other jars and the game:

- **error**: a required mod is missing or no copy has a fitting version
  (Minecraft, the loader, FancyModLoader and Java included); a mod
  declared incompatible (Fabric `breaks`, NeoForge `incompatible`) is
  installed; NeoForge's language loader range does not fit; two jars
  contain the same mod; a jar is no valid zip file.
- **warning**: a recommended mod is missing or at another version; a
  discouraged mod (Fabric `conflicts`, NeoForge `discouraged`) is
  installed; a jar is for another loader (Quilt, Forge, Fabric on
  NeoForge, ...), so the loader skips it; a version could not be compared.
- **note** (shown with `-v`): an optional mod is missing, or a jar holds
  no mod at all.

It prints one block per jar and a summary, and exits with status 1 when
there are errors. `--json` prints the whole report (environment, every
jar with its mods, every problem) for scripts and a future UI. It neither
downloads nor installs anything: the loader version is the installed one
(or the profile's pinned one), and Java and the FancyModLoader version are
known only once the version has been installed or launched once.

The same check runs before every launch with a mod loader (`ferrite
launch --loader ...` and `ferrite profile launch`), after the install and
before the game starts. Problems are printed. What happens next is the
profile's `--mod-check` setting:

```sh
target/release/ferrite profile edit "Modded 1.21" --mod-check warn   # strict (default), warn or off
target/release/ferrite profile launch "Modded 1.21" --skip-mod-check # this launch only
```

- `strict` (default): errors stop the launch, warnings and notes do not.
- `warn`: everything is printed and the game starts anyway.
- `off`: no check.

`--skip-mod-check` turns the check off for one launch. Reading the jars
takes well under a second for a typical folder (0.16 s with a debug
build for four mods, including Fabric API's 50 bundled modules).

Some mods declare stricter requirements than they need (a Minecraft range
that leaves out a release they work on, a mod that is only needed for one
feature), and the loader refuses to start. A dependency override tells the
loader to ignore what one mod declares about another, without changing the
mod's jar:

```sh
target/release/ferrite mod override add create:flywheel          # <mod>:<dependency>, several allowed
target/release/ferrite mod override add sodium:minecraft --profile "Modded 1.21"
target/release/ferrite mod override list
target/release/ferrite mod override remove create:flywheel
```

An override drops every relation the mod declares on the other id:
required, recommended, optional, incompatible and discouraged. Overrides
are saved in the profile. Right before each launch the launcher writes
them into the loader's own override file in the game directory, which
both loaders support for exactly this purpose:

- Fabric Loader (0.12.12 and later): `config/fabric_loader_dependencies.json`,
  as `"-depends": {"<dependency>": "*"}` and the same for the other kinds.
  Fabric Loader does not build a load order from dependencies (mods load
  sorted by id, shuffled in development), so dropping a relation changes
  nothing about the order.
- NeoForge (FancyModLoader 4 and later, that is NeoForge for Minecraft
  1.21.1 and later): `dependencyOverrides.<mod> = ["-<dependency>"]` in
  `config/fml.toml`. Dropping a dependency there also drops the load
  order it declared, so the launcher reads the jars in `mods/` at launch
  and writes that order back: `AFTER` as `"+<dependency>"` in the mod's
  list, `BEFORE` as `<dependency> = ["+<mod>"]`. The mod then loads in
  the same order as before, but the other mod is no longer required.

The jars in `mods/` stay as they were downloaded. Entries written by hand
in those files are kept; what the launcher wrote is recorded in
`<game dir>/ferrite-dependency-overrides.json` and taken out again at the
next launch when the override is removed, when the profile switches loader,
or when another profile (or a vanilla launch) uses the same game directory.
The launch prints `Dependency overrides: ...`, and warns when the installed
loader is too old to read the file. The mods check (on demand and before a
launch) applies the same overrides and lists what each one dropped, and
which ones do nothing.

CurseForge needs an API key. CurseForge gives keys to applications
through its developer console (<https://console.curseforge.com/>), and
this project does not ship one. Pass yours with `--curseforge-api-key` or
`FERRITE_CURSEFORGE_API_KEY`; without one, CurseForge commands fail with a
message and nothing is sent to CurseForge. Modrinth needs no key.
`--modrinth-url` and `--curseforge-url` (`FERRITE_MODRINTH_URL`,
`FERRITE_CURSEFORGE_URL`) point at other servers. Requests carry the
User-Agent `ferrite/<version>`, as Modrinth asks applications to identify
themselves.

Resource packs and shaders (any profile; shaders need a mod loader):

```sh
target/release/ferrite resourcepack search faithful                 # Modrinth, selected profile
target/release/ferrite resourcepack add faithful-32x                # download and switch on
target/release/ferrite resourcepack add ~/Downloads/MyPack.zip      # copy a local zip in
target/release/ferrite resourcepack add old-pack --any-version      # made for another Minecraft version
target/release/ferrite resourcepack list                            # what is there, what is on
target/release/ferrite resourcepack enable faithful-32x             # on, at the highest priority
target/release/ferrite resourcepack disable MyPack.zip
target/release/ferrite resourcepack update
target/release/ferrite resourcepack remove faithful-32x
target/release/ferrite shader search complementary
target/release/ferrite shader add complementary-reimagined          # adds Iris (and Sodium) when missing
target/release/ferrite shader add bsl --source curseforge --no-shader-mod
target/release/ferrite shader disable                               # shaders off, the pick is kept
```

`resourcepack` (also `rp`) and `shader` take the same subcommands and
options as `mod`: `search`, `versions`, `add`, `list`, `update`, `remove`,
plus `enable` and `disable`. Packs go into the profile's game directory,
`resourcepacks/` or `shaderpacks/`; the ones Ferrite downloaded are
recorded in `ferrite-packs.json` there, so `update` and `remove` know
them. Defaults:

- **Only versions for the profile's Minecraft version** are searched and
  taken; `--any-version` takes the newest version for any. A pack added
  that way stays "any version" on `update`. After the profile's
  Minecraft version changes, `update` moves each pack to a version for the
  new one, and leaves (and names) those that have none yet.
- **Shader versions must be made for Iris or OptiFine** (Modrinth's
  `iris` and `optifine` formats, which Iris and Oculus both load).
  Versions made only for Canvas or as vanilla core shaders are not
  offered. CurseForge says nothing about the format, so all its shader
  files are offered.
- **`add` switches the pack on**: a resource pack goes to the top of
  the list in `options.txt` (with several packs, the first one named ends
  on top), and the first shader pack named becomes the one Iris (or Oculus)
  uses, with shaders on. `--no-enable` only puts the files in place.
  `update` keeps packs that were on switched on under their new file
  names, and `remove` takes them out of the settings.
- **Shaders need a shader mod.** When the profile has a mod loader and no
  Iris or Oculus in its `mods` folder, `shader add` adds Iris from Modrinth
  (with Sodium, which it requires) through the profile's mods, or Oculus
  where Iris has no version; it says so, and `ferrite mod remove iris`
  takes it out again. `--no-shader-mod` skips that and only warns. A
  profile without a mod loader gets the pack and a warning that shaders
  will not load.
- **Local files**: an argument that ends in `.zip` is a file to copy in
  under its own name. It counts as added by hand: it is listed and can be
  switched on, but never replaced or updated. Before copying, Ferrite
  looks at the zip's list of files and warns when it does not look like
  the kind of pack it is added as (no `pack.mcmeta` at the top of a
  resource pack, no `shaders/` folder at the top of a shader pack, or the
  pack one folder down, as happens when a folder is zipped from outside).
- **Files added by hand are never touched** by `add` or `update`. `remove`
  deletes one only when its exact file name is given, and never a folder.

How a pack is switched on: Minecraft keeps the list of packs that are on
in `options.txt` (`resourcePacks`, lowest priority first) and drops a pack
whose format does not fit unless it is also listed in
`incompatibleResourcePacks`; Ferrite lists it in both, and the game takes
it out of the second list by itself when the pack fits. Iris keeps the
chosen shader pack in `config/iris.properties` (`shaderPack`,
`enableShaders`), Oculus in `config/oculus.properties`. Every other line
of those files is kept. The game rewrites both when it saves its
settings, so make changes while it is not running.

Modpacks (each one becomes a new profile):

```sh
target/release/ferrite modpack import "Fabulously Optimized-6.5.0.mrpack"   # a file you downloaded
target/release/ferrite modpack import modrinth:fabulously-optimized         # newest release from Modrinth
target/release/ferrite modpack import modrinth:fabulously-optimized --version 6.5.0
target/release/ferrite modpack import curseforge:all-the-mods-10 --select   # needs a CurseForge API key
target/release/ferrite modpack import pack.zip --name "My pack" --no-optional --dry-run
target/release/ferrite modpack status --profile "My pack"                   # what was imported, what is missing
target/release/ferrite modpack fill --profile "My pack" --from ~/Downloads  # files downloaded by hand
target/release/ferrite profile launch "My pack"
```

A pack is a Modrinth `.mrpack` or a CurseForge modpack zip; which one is
read from the file itself, not its name. `modrinth:` or `curseforge:` in
front of a slug (or project id) downloads the pack first: the newest
release (or the newest version of any channel when there is none), or the
version `--version` names (a Modrinth version id or version number, a
CurseForge file id). The download is checked against the published
SHA-1 and deleted after the import.

The import creates a profile named after the pack (`"Name (2)"` when the
name is taken, or `--name`) with the pack's Minecraft version and its mod
loader **pinned to the pack's loader version**, its own game directory,
and, for CurseForge packs that say so, the maximum memory the author
recommends. Into that (empty) game directory it downloads every file the
pack lists, each checked against its SHA-1, then copies the pack's
overrides (`overrides/`, then `client-overrides/` on top for Modrinth;
the folder the manifest names for CurseForge). The game, the loader and
Java are installed at the first launch, as for any profile; the version
check of `profile create` runs before anything is created (`--force`
imports anyway).

Defaults the import picks:

- Files the pack marks optional are installed; `--no-optional` leaves
  them out. Server-only files and files the CurseForge pack's author
  switched off are never installed. All of them are listed.
- CurseForge files go to the folder of their kind: mods to `mods/`,
  resource packs to `resourcepacks/`, shaders to `shaderpacks/`. A file of
  another kind (a world, a data pack) is not installed and is named in a
  warning.
- Mods that Modrinth or CurseForge knows are written to
  `ferrite-mods.json`, so `ferrite mod list`, `update` and `remove` work
  on them like on mods added with `ferrite mod add`. For Modrinth
  packs they are found by their SHA-1; when Modrinth cannot be asked, the
  pack is installed anyway and the mods count as added by hand.
- Resource packs and shaders that Modrinth or CurseForge knows are
  written to `ferrite-packs.json` the same way (for Modrinth packs found
  by their SHA-1), so `ferrite resourcepack` and `ferrite shader` list
  and update them. Which of them are on is left to the pack's own
  `options.txt` and shader settings.
- `ferrite-modpack.json` in the game directory records the pack (name,
  version, source, loader, files) for `modpack status`.

Packs that cannot be imported stop with a message before anything is
created: a loader Ferrite does not run (Forge, Quilt, NeoForge for
Minecraft 1.20.1), more than one loader, a Modrinth pack that downloads
from a host the format does not allow (only `cdn.modrinth.com`,
`github.com`, `raw.githubusercontent.com` and `gitlab.com`, plus the
Modrinth mirror set with `FERRITE_MODRINTH_URL`), a file path that leaves
the game directory or names the launcher's own files, a symbolic link in
the zip, and a CurseForge pack without an API key. When a download fails,
the new profile and its game directory are removed again.

**Files that may only be downloaded from CurseForge itself.** Some mod
authors forbid downloads through other launchers; CurseForge then gives no
download URL. Those files are not skipped silently: the import says how
many there are and ends with a list of each file, its mod and the page to
download it from, plus the command to run afterwards. Download them with a
browser, then `ferrite modpack fill` finds them in your Downloads folder
(or the folders given with `--from`) by their SHA-1, so a browser that
renamed `mod.jar` to `mod (1).jar` does not matter, and copies them into
place. A file with the right name but other contents is not used and is
named. `import` runs the same search right after installing, so files
you downloaded before importing are picked up at once. Until every file
is there, the game most likely does not start, and the mods check before
the launch names what is missing.

Profile templates (a starting point for new profiles):

```sh
target/release/ferrite template new "Fabric performance" --from "Modded 1.21"
target/release/ferrite template new Empty --loader fabric --description "Just a start"
target/release/ferrite template show "Fabric performance"
target/release/ferrite template add "Fabric performance" sodium lithium
target/release/ferrite template add "Fabric performance" --kind resource-pack faithful-32x --on
target/release/ferrite template remove "Fabric performance" lithium
target/release/ferrite template edit "Fabric performance" --memory 6144 --sandbox filesystem
target/release/ferrite profile create "Old world" 1.20.1 --template "Fabric performance" --dry-run
target/release/ferrite profile create "Old world" 1.20.1 --template "Fabric performance"
target/release/ferrite template list                   # --json for scripts
target/release/ferrite template delete "Fabric performance"
```

A template holds a mod loader (Fabric, NeoForge or none), mods, resource
packs and shader packs, and the settings a new profile gets (memory, JVM
and game arguments, sandbox level, mods check). It holds no Minecraft
version and no files: each mod and pack is named by its project on
Modrinth or CurseForge. `--from` takes them from a profile: its loader,
the mods added on purpose (a mod only installed because another needs it
is left out and named), the recorded resource and shader packs with
which of them are on, and its settings. Jars and packs added by hand
cannot be named by a project and are left out with a note.

`profile create --template` picks, for the Minecraft version given, the
newest version of each mod and pack that fits (in the channel the
template allows) and plans the mods together with the mods they require,
as `mod add` does. A mod or pack without a fitting version, or one whose
author only allows downloads on CurseForge's site, is left out and
named, so the profile can still be made; `--dry-run` shows the list
first. The loader is the newest stable one for that version, and the
versions are checked before anything is saved (`--force` makes the
profile anyway). The packs the template has on are switched on in the new
profile. Templates live in `<root>/templates/<id>.json`; deleting one
leaves the profiles made from it as they are.

A profile's server (a dedicated server with the profile's Minecraft
version, loader and mods):

```sh
target/release/ferrite server create --profile "Modded 1.21" --memory 4096
target/release/ferrite server eula --profile "Modded 1.21"           # where to read the Minecraft EULA
target/release/ferrite server eula --profile "Modded 1.21" --agree   # only if you agree to it
target/release/ferrite server start --profile "Modded 1.21"          # console in the terminal; type `stop`
target/release/ferrite server start --profile "Modded 1.21" --dry-run  # install, copy mods, print the command
target/release/ferrite server show --profile "Modded 1.21"
target/release/ferrite server set --profile "Modded 1.21" --port 25570 --motd "Our world" --max-players 8
target/release/ferrite server mod list --profile "Modded 1.21"       # --json for scripts
target/release/ferrite server mod leave-out --profile "Modded 1.21" "Mod Menu"
target/release/ferrite server mod share --profile "Modded 1.21" zoomify    # also a client-only mod
target/release/ferrite server mod add --profile "Modded 1.21" ledger      # for the server alone
target/release/ferrite server mod remove --profile "Modded 1.21" ledger
target/release/ferrite server delete --profile "Modded 1.21" --delete-world
target/release/ferrite server git enable "Modded 1.21" --push --remote git@github.com:me/modded-server.git
target/release/ferrite server git status "Modded 1.21"
target/release/ferrite server git run --profile "Modded 1.21" -- log --oneline
```

A server runs in `<root>/servers/<profile id>`, apart from the profile's
game directory, with the profile's Minecraft version and loader:
Mojang's server jar for vanilla; Fabric's server libraries (into the
launcher's libraries folder) and Mojang's server jar, started through
Fabric's `KnotServer`; or the NeoForge installer run with
`--installServer`, started from the argument file it writes. The install
happens at the first start, and again when the profile's version or
loader changed. The world, `server.properties`, `eula.txt` and the mods
stay across installs. Java and memory are the server's own settings.

The server only starts once you agree to the Minecraft EULA
(<https://aka.ms/MinecraftEULA>). Ferrite never agrees for you: `server
eula --agree` (or the button in the desktop app) records your agreement
in the server's `eula.txt`; until then `server start` stops before
downloading anything.

The server's mods are the profile's mods that work on a server, plus
mods it has alone. Whether a mod works on a server is what Modrinth says
(`server_side`, kept in the profile's mods record, and asked for mods
recorded before it was kept), else what a Fabric jar says
(`environment`); NeoForge jars and CurseForge do not say, and such mods
are shared. Client-only mods (Sodium, Mod Menu, ...) are left out. `mod
leave-out` drops a shared mod from the server, `mod share` puts one back,
or puts a client-only mod on the server anyway; both are kept in the
profile (`server.left_out`, `server.kept`). The list names shared mods
whose requirements only a left-out mod provides. Before each start the
shared jars are copied into the server's `mods` folder and the ones no
longer shared are taken out; files the server has of its own (mods added
with `server mod add`, recorded in the server folder's
`ferrite-mods.json`, and jars put there by hand) are never touched. The
mods check runs on the server's folder as the server loads mods
(relations declared for the client only are skipped), with the profile's
mods check setting; `--force` starts anyway. Typed lines go to the
server's console; stopping sends `stop` and ends the server if it has
not exited a minute later. Deleting a profile with its files deletes its
server too.

The server has a git history of its own, apart from the profile's (see
Git history below): `ferrite server git` takes the same commands as
`ferrite profile git` (`enable`, `disable`, `status`, `commit`, `push`,
`run`), with its own remote and push setting (`server.git` in the
profile). Its repository is `repos/servers/<id>.git`, outside the server
folder, and it keeps the server folder: the world, `server.properties`,
`eula.txt`, the player lists, the mods, `ferrite-server.json` (what was
installed) and a copy of the server's settings
(`ferrite-server-setting.json`). The `.gitignore` written when it is
turned on leaves out logs, crash reports and caches, and the server jar
and libraries, which the install downloads again. `server start` commits
right before the server starts (`Before starting the server of <name>
(<version>, <loader>)`) and after it stops (`After the server of <name>
stopped (exit code 0)`), each time only when something changed, and
pushes as the game's history does. Launching the game never touches the
server's history, nor starting the server the game's. `server delete`
keeps the server's history (turning the server on again and committing
records the deletion, and the world can be brought back from an earlier
commit); deleting the profile with its files deletes it.

Git history (keeps a profile's whole game directory in git):

```sh
target/release/ferrite profile git enable "Modded 1.21"                  # commit before each launch and after exit
target/release/ferrite profile git enable "Modded 1.21" --push --remote git@github.com:me/modded.git
target/release/ferrite profile git status "Modded 1.21"
target/release/ferrite profile git commit "Modded 1.21" -m "Before trying Iris"
target/release/ferrite profile git push "Modded 1.21"
target/release/ferrite profile git run --profile "Modded 1.21" -- log --oneline
target/release/ferrite profile git disable "Modded 1.21"                 # history is kept
```

With git history on, `ferrite profile launch` commits the profile's game
directory right before the game starts and again after it exits, each
time only when something changed (`History: committed ...` or `History:
nothing changed`). The first commit gives the changes made between two
sessions (a mod added, an option edited by hand), the second what the
game itself changed (saves, options, configs that mods wrote). Commit
messages say which it is: `Before launching <name> (<version>, <loader>)`
and `After <name> exited (exit code 0)`. `enable` makes the first commit
right away; `commit` makes one by hand.

What is kept is the whole game directory (`mods`, `config`, `saves`,
`options.txt`, `resourcepacks`, `shaderpacks`, `screenshots`, ...) plus a
copy of the profile's settings, written as `ferrite-profile.json` into the
game directory before each commit (without the last-played time, which
changes on every launch). `enable` writes a `.gitignore` when the
directory has none, leaving out what changes on every start or what the
game rebuilds: `logs/`, `crash-reports/`, `debug/`, Fabric's `.fabric/`
cache, `.mixin.out/`, `.cache/`, `usercache.json`,
`usernamecache.json`, worlds' `session.lock`, the sandbox's
`.ferrite-sandbox/` and unfinished downloads. Edit that file to keep more
or less (for example add `saves/` to keep worlds out of the history).

The git directory is `repos/<id>.git` under the data directory, not
`.git` in the game directory. The game may write to its game directory
(and does inside the sandbox), while git runs hooks and reads settings
from its git directory outside any sandbox; keeping it out of reach means
a mod cannot plant a hook or setting that runs when the launcher commits.
Use `ferrite profile git run -- <git arguments>` to run any git command on
the history (`log`, `diff`, `restore`, `checkout`, ...).

With `--push`, the launcher pushes the current branch (`main`) to the
remote after each commit: the push after the commit before the launch
runs in the background while the game plays, and the one after the exit
waits until it is done. `--remote <url>` sets the remote's URL (in the
repository's own settings, so a token in it never gets into a commit or
the profile file, and `status` shows it as `***`); `--remote-name` picks
another remote than `origin`; `--no-push` turns pushing off again. Pushes
use your own git setup (SSH keys, credential helper). Git is told not to
ask for a password on the terminal, so a remote that needs one fails
instead of waiting.

Git problems never stop a launch: when git is not installed, a commit
fails or a push is refused, the launch prints `warning: git history: ...`
and the game starts (or the launcher finishes) as usual. History needs a
game directory of the profile's own or a custom one; the shared `game`
directory holds other profiles' files and is refused. Copying a profile
does not copy its history setting. `profile delete --delete-game-dir`
deletes the history together with a profile's own game directory; without
it, both are kept.

Front ends use `Launcher::enable_history`, `commit_history`,
`push_history` and `profile_repo`; `Launcher::launch` makes the commit
before the launch and `Launcher::after_exit` the one after it. The `_of`
versions (`enable_history_of`, ...) take a `HistoryKind`, `Game` or
`Server`; `Launcher::server_history_before_start` and
`server_history_after_exit` commit around a server's run
(`ferrite_app::flows::server::run` calls them).

## Desktop app

`ferrite-ui` is the desktop window. It does everything the command does:
create, edit, copy and delete profiles (with the version check before
saving), install and play with live progress and the game's console, sign
in with Microsoft, add offline accounts once an owner is signed in, search and add mods, resource
packs and shaders with a plan to confirm first, check for updates, run the
mods check, set dependency and library overrides, import a Modrinth or
CurseForge modpack (including the files CurseForge does not allow to
download), choose the sandbox, keep and push the git history, and run the
profile's server (the Server tab: start and stop with a console, the
EULA, settings, the profile mods it shares and its own mods). Both
front ends use the same data directory, so profiles made in one show up in
the other.

```sh
cargo run --release --manifest-path ui/Cargo.toml
```

The UI lives in `ui/`, a workspace of its own with its own `Cargo.lock`:
gpui needs the newest stable Rust (1.100 or later) and newer versions of
some shared dependencies, while the core crates keep Rust 1.85. Build it
with `--manifest-path ui/Cargo.toml` (or from inside `ui/`); a plain
`cargo build` at the top builds the core crates and the command only.

- **Linux needs a Wayland session.** There is no X11 backend; without
  Wayland the program says so and exits. Building needs the development
  files of libxkbcommon, Wayland, Vulkan and fontconfig (on Debian and
  Ubuntu: `libxkbcommon-dev libwayland-dev libvulkan-dev libfontconfig-dev
  pkg-config`); running needs a Vulkan driver (Mesa's, including the
  software `lavapipe`, works).
- **Settings** (at the bottom of the sidebar) hold the theme, the
  Microsoft client ID used for sign-in (see "Microsoft accounts" under
  Usage), the CurseForge API key (kept in the OS keychain), the number of
  parallel downloads and other download addresses. They are saved in
  `settings.json` in the data directory.
- `FERRITE_ROOT` and the variables for other servers
  (`FERRITE_MANIFEST_URL`, `FERRITE_ASSETS_URL`,
  `FERRITE_RUNTIME_INDEX_URL`, `FERRITE_FABRIC_META_URL`,
  `FERRITE_NEOFORGE_MAVEN_URL`, `FERRITE_MODRINTH_URL`,
  `FERRITE_CURSEFORGE_URL`, `FERRITE_CURSEFORGE_API_KEY`) work as for the
  command, which is how the UI is tried against the fake servers.
- Text is in English for now; every string is in `ui/src/strings.rs`, so a
  translation can follow.

### Installing

Each script builds the window and the command in release mode, then
packages them with the icon. Add `--no-build` (`-NoBuild` on Windows) to
package builds you already made.

| OS | Command | Result |
| --- | --- | --- |
| Linux | `packaging/linux/install.sh` | Installs `ferrite-ui`, `ferrite`, the `.desktop` entry and the icons into `~/.local` (`PREFIX`, `DESTDIR` and `--uninstall` are supported), so Ferrite appears in the desktop's app list |
| macOS | `packaging/macos/bundle.sh` | `dist/macos/Ferrite.app` and a zip of it; set `SIGN_IDENTITY` (and `BUNDLE_ID`) to sign with your Developer ID, otherwise it is signed ad hoc |
| Windows | `powershell -ExecutionPolicy Bypass -File packaging\windows\package.ps1` | A portable zip in `dist\windows`, and an installer when Inno Setup's `iscc` is on `PATH` (per user by default, Start menu entry, optional desktop icon) |

On Windows the icon is embedded into the `.exe` by `ui/build.rs`, and
release builds open no console window. See "Stage 2: gpui UI" under
Limitations for what has not been tried.

## App icon

The icon is an isometric block of rust-coloured (iron oxide) voxels with its
front top voxel taken out and the inside of that notch glowing, on a dark
rounded square. It is original artwork and uses no Minecraft or Mojang art.
Everything lives in `assets/icons/`:

| Path | Use |
| --- | --- |
| `ferrite.svg` | Source of the main icon (48 px and up) |
| `ferrite-small.svg` | Variant with less padding, used for 16 to 32 px |
| `ferrite-macos.svg` | Variant on Apple's icon grid (824 px tile on a 1024 px canvas) |
| `ferrite-mark.svg` | The block alone on a transparent background, for web pages and docs |
| `png/ferrite-<size>.png` | 16, 24, 32, 48, 64, 128, 256, 512 and 1024 px |
| `ferrite.ico` | Windows icon with 16, 24, 32, 48, 64, 128 and 256 px images |
| `ferrite.icns` | macOS icon (32 to 1024 px images) |
| `macos/ferrite.iconset/` | Every macOS size, with drop shadow, for `iconutil` |
| `linux/hicolor/` | freedesktop icon theme layout, 16 to 512 px plus `scalable/apps/ferrite.svg` |

Every file except `build.py` is generated. To change the icon, edit the
geometry or palette in `assets/icons/build.py` and run it again:

```sh
python3 -m pip install cairosvg pillow
python3 assets/icons/build.py
```

`ferrite.icns` is written by Pillow, which leaves out the 1x 16 and 32 px
images; macOS scales the larger ones down. On a Mac, `iconutil -c icns
assets/icons/macos/ferrite.iconset` builds an `.icns` with every size. On
Linux, copy `linux/hicolor` into `~/.local/share/icons/` (or
`/usr/share/icons/`) and use `Icon=ferrite` in the `.desktop` file.

## Testing

```sh
cargo test --workspace        # unit tests; no network needed
bash tests/e2e/run.sh         # end-to-end launch against a local fake mirror
bash tests/e2e/offline.sh     # offline play only with a signed-in owner of the game
bash tests/e2e/mods.sh        # end-to-end mod commands against fake Modrinth/CurseForge APIs
bash tests/e2e/modpack.sh     # end-to-end modpack import against the same fake APIs
bash tests/e2e/packs.sh       # end-to-end resource pack and shader commands against the same fake APIs
bash tests/e2e/modlist.sh     # end-to-end mod list export and import against the same fake APIs
bash tests/e2e/skins.sh       # end-to-end skin and cape commands against fake Minecraft services
bash tests/e2e/kept_skin.sh   # a kept skin and cape put back before launches of the fake game
bash tests/e2e/skin_library.sh  # the skin library against fake Minecraft services
bash tests/e2e/templates.sh   # profile templates against the fake Modrinth API
bash tests/e2e/server.sh      # profile servers against fake server jars and the fake APIs
```

The end-to-end test compiles a stand-in for the game (a
`net.minecraft.client.main.Main` that prints what it received), serves a fake
manifest, version JSON, libraries, natives, assets and Java runtime on
`127.0.0.1`, runs `ferrite launch` and checks that the game got the right
classpath, natives directory, asset directory, log configuration and
arguments. It then stops the mirror and checks that relaunching works
offline. The game is launched offline, so `run.sh` first puts a signed-in
owner in by hand (`owner.sh`), in a D-Bus session of its own with a
throwaway GNOME Keyring; it needs `dbus-run-session`,
`gnome-keyring-daemon` and `secret-tool`.

`tests/e2e/offline.sh` uses the same fake game and keyring. It tries every
command that starts the game offline or prints its command line with
nobody signed in, with an owner in `accounts.json` but not in the
keychain, with a sign-in that nothing confirmed, and with one confirmed by
a replaced services address, and checks that each is refused before
anything is downloaded. It then plays offline as a signed-in owner, also
with the mirror stopped and the owner's token expired, and checks that
removing the owner ends it.

It does the same for mod loaders: a fake Fabric meta service and a fake
NeoForge maven repository serve a Fabric profile and a NeoForge installer
whose client processor patches a jar (with a server-only processor that
must not run). The test launches both loaders, checks that the loader's
main class started, the patched jar exists and the game received its
arguments, then relaunches both with the mirror offline.

Finally it creates a Fabric profile with its own game directory, window
size, memory and extra arguments, launches the selected profile, checks
that the game ran in `instances/<id>` with those settings and that the
launch time was recorded, and launches the profile again with the mirror
offline.

For the sandbox, the fake game probes what it can reach: writing in its
game directory and temp directory, reading a file outside, writing outside
and into `libraries`, a secret environment variable and a TCP connection
to the mirror. The test launches it with `off`, `filesystem` and `strict`
and checks each result. The sandbox crates also have unit tests that apply
real Landlock rules and the seccomp filter in a forked child.

`tests/e2e/mods.sh` starts `fake_mod_api.py`, a small server that answers
the Modrinth and CurseForge endpoints the launcher uses with the same
filtering by loader, Minecraft version and API key, and runs the `ferrite
mod` commands against it: search, add with a dependency, list, update,
refusing to remove a required mod, a wrong checksum, a file name that
tries to leave the `mods` folder, CurseForge without a key, with a wrong
key and with a mod whose author forbids third-party downloads, a NeoForge
profile that must not get Fabric files, removing a mod while keeping its
unused dependency, then with `--with-unused` taking it along, and dependencies that only a jar declares: one met
by a jar added by hand, one found on Modrinth, one found only on
CurseForge and one found nowhere. It ends with `ferrite mod check` on a
jar added by hand that misses a mod, needs a newer Minecraft and breaks
an installed mod, in text and as JSON. It needs only python3 and cargo.

`tests/e2e/modpack.sh` uses the same fake server, which also serves a
Modrinth pack and a CurseForge pack. It imports the Modrinth pack by slug
(dry run first, then for real) and checks the downloaded mods, the
optional and server-only files, the resource pack, the overrides with
`client-overrides` on top, the pinned loader, `mod list` and `modpack
status`; imports it again under a second name without optional files;
refuses a local pack that downloads from another host, a Forge pack and a
pack whose overrides try to leave the game directory; refuses a
CurseForge pack without an API key; imports the CurseForge pack with a
file whose author forbids other launchers, checks the list of what to
download by hand and the recommended memory, and fills the file in from a
folder (once with a wrong file of the same name, once renamed by a
browser); and imports the CurseForge zip as a local file with that file
picked up from the Downloads folder right away.

`tests/e2e/modlist.sh` uses the same fake server. It exports a profile
with mods from both sources and three jars added by hand as a Modrinth
list (checking that the zip holds only its index and that the jar
nobody knows is left out) and as a CurseForge list (without a key only
CurseForge's own mods; with one, a hand-added jar is found by
fingerprint), reads the Modrinth list back with `modpack import`, and
imports lists into profiles: mods already installed stay, a list made
for Minecraft 1.20.1 gets the 1.21.1 version with its dependency, a
list's overrides are not copied, a CurseForge list asks for the key, and
a mod whose author forbids other launchers is named for download by
hand.

`tests/e2e/templates.sh` uses the same fake server, which also serves a
small version list and Fabric's loader list, so new profiles pass the
version check. It saves a profile with mods, a resource pack, a shader
pack and a jar added by hand as a template (the dependency and the jar
left out), edits it, refuses a Minecraft version Fabric does not
support, makes a 1.20.1 profile (the older Fast Mod and its dependency;
the rest named as left out), a 1.21.1 profile (everything, packs
switched on) and a 1.21.4 profile (only the resource pack), and deletes
the template.

`tests/e2e/server.sh` builds a fake Minecraft server (it stops at the
EULA like the real one, lists its `mods` folder and answers console
commands), a fake Fabric `KnotServer` and a fake NeoForge installer from
`tests/e2e/fake-server/` with the system JDK, and serves them through
`fake_mod_api.py` (with version JSONs, Fabric's server profile, the
NeoForge repository and a client-only and a server-only mod). It checks
that a server refuses to start before the EULA is agreed to, starts and
takes console commands after, writes `server.properties`, shares the
profile's mods (client-only one left out, a left-out dependency named,
mods put back and taken out of the server folder again), installs mods
for the server alone with their dependencies, runs a NeoForge install,
and deletes servers with their world. The test agrees to the EULA for
its fake servers only.

`tests/e2e/skins.sh` runs against `tests/e2e/fake_services.py`, a fake
of the Minecraft services profile calls with one player, a skin and two
capes. Microsoft accounts keep their tokens in the keychain, so the
script starts a D-Bus session of its own with a throwaway GNOME Keyring
(it needs `dbus-run-session`, `gnome-keyring-daemon` and `secret-tool`)
and puts a Microsoft account in by hand. It shows the look, uploads a
skin, uploads it again with slim arms, checks that a 32 x 32 picture is
refused before anything is sent, resets the skin, switches, refuses and
hides capes, saves previews of the account and of a file, checks the
message for a token the server refuses, and that offline accounts have
nothing to change.

`tests/e2e/kept_skin.sh` combines the same fake services and keyring
with the fake game and mirror of `run.sh`. It checks that nothing is sent
while no look is kept, keeps a skin and cape, launches with them in place
(nothing sent), changes both on the fake server as another launcher
would and checks that the next launch puts both back before the game
starts, then only the cape. It checks that changes saved with Ferrite
become the kept look, that a refused sign-in is a warning and the game
still starts, that offline launches and `skin keep --off` send nothing,
and that removing the account forgets the kept look.

`tests/e2e/skin_library.sh` uses the same fake services and keyring, with
the fake listing earlier uploads as inactive skins
(`FAKE_SERVICES_LIST_EARLIER=1`). It checks that the library starts
empty and the default skin stays out, that two skins uploaded elsewhere
come in when Ferrite reads the account (the one in use and the earlier
one) without fetching known pictures again, adds, renames and re-adds
files (one entry per picture, the name kept), refuses a broken file,
uses a library skin (uploaded with its arms, still one entry, seen on the
account), checks that with a kept look the chosen skin becomes the kept
picture, and removes one.

`tests/e2e/packs.sh` uses the same fake server, which also serves
resource packs, a shader with an Iris version and a newer Canvas-only
one, and Iris. It adds an older resource pack version, checks that it is
on in `options.txt`, updates it (the new file is on, the old one gone),
searches with `--any-version`, copies a local resource pack in and a
shader pack as a resource pack (with the warning), refuses a second copy,
switches packs off and removes a file added by hand by its exact name
only; adds a CurseForge resource pack (refused without a key) and refuses
it as a shader; adds the shader to a Fabric profile and checks that the
Iris version was taken, that Iris was added and that
`config/iris.properties` picks the pack, switches shaders off and on,
and removes it (the pick goes too); adds the shader to a profile
without a loader (warning, no `mods` folder); and imports the Modrinth
modpack and checks that its resource pack is recorded.

`tests/e2e/run.sh` also puts jars into a Fabric profile's `mods` folder
and checks that a launch stops on an error (and the game does not
start), that `--skip-mod-check` and `--mod-check warn` start it anyway,
and that a missing recommended mod only warns. Then a jar that requires a
mod that is not installed stops the launch, `ferrite mod override add`
lets it start, the override file has `version` as its first key, the jar
is unchanged, and removing the override takes the entry out again at the
next launch.

For changing what a profile runs, `tests/e2e/run.sh` serves a second game
version, a second version of the game's library (with a `.sha1` file) and
an extra library (without). It checks that edits with an unknown version,
an unknown loader version or a loader without support are refused and
leave the profile as it was, that a version change installs and launches
the new version, that a NeoForge pin is released by a forced version
change, that `--java` with the system's Java version starts the game on
it and an unknown Java version stops the launch with a clear error, and
that library overrides change the classpath the game sees (a replaced
library, an added one, a removed natives library, a local jar) and go
away with `reset --all`.

For git history, `tests/e2e/run.sh` turns it on for a profile with a
local bare repository as the remote, edits a file, and launches a fake
game that writes a world file and a log. It checks the commit before the
launch, the one after the exit and the push, that the remote has the
three commits with the world, the options, the mod, the settings copy and
the `.gitignore` but no log, that no `.git` was made in the game
directory, that a session that changes nothing makes no commit, and that
a remote that does not exist only gives a warning and the game still
starts. `ferrite-git` and `ferrite-launcher` have unit tests that run the
real `git` with an empty configuration (skipped when git is not
installed).

### The desktop app

```sh
cargo test --manifest-path ui/Cargo.toml     # models and views (gpui tests)
```

To try the window against the fakes instead of the real services, serve
the fake mirror (with its fake game and loaders) and the fake mod APIs,
then start the UI with their variables:

```sh
bash tests/e2e/serve.sh /tmp/ferrite-fake &        # writes /tmp/ferrite-fake/env
python3 -I tests/e2e/fake_mod_api.py 8766 &
source /tmp/ferrite-fake/env
export FERRITE_MODRINTH_URL=http://127.0.0.1:8766/modrinth/v2
export FERRITE_CURSEFORGE_URL=http://127.0.0.1:8766/cf
export FERRITE_CURSEFORGE_API_KEY=test-key
cargo run --manifest-path ui/Cargo.toml
```

For templates, also point `FERRITE_MANIFEST_URL` at
`http://127.0.0.1:8766/mojang/version_manifest_v2.json` and
`FERRITE_FABRIC_META_URL` at `http://127.0.0.1:8766/fabric-meta`, so the
New profile dialog can check versions without the fake mirror.

For the skin and cape page, also run `python3 -I
tests/e2e/fake_services.py 8769 [default-skin.png]` with
`FERRITE_SERVICES_URL=http://127.0.0.1:8769`, a Microsoft account in
`accounts.json` and the access token `test-token` in the keychain, as
`skins.sh` sets them up. Play needs the same account; `owner.sh` has the
functions that put it in.

While `serve.sh` runs, give `run.sh` another port with
`FERRITE_E2E_PORT`. The UI was tried this way in a headless sway session
(`WLR_BACKENDS=headless`, Mesa's lavapipe for Vulkan, screenshots with
`grim`); there is no automated end-to-end test of the window yet.

## Limitations

### Stage 1: core crates and CLI

What was verified and what was not:

- The whole launch path was verified end to end against the local fake
  mirror described above, on Linux x86_64.
- It was also run against Mojang's real servers (December 2026, Linux
  x86_64, offline account): the version list, the version JSON, 69
  libraries, 5404 assets (about 460 MiB) and Mojang's Java 25 runtime for
  26.4.1 downloaded and checked, and the game started. Minecraft 1.21.1
  and 26.1.2 opened their window and reached the title screen under Xvfb
  with Mesa's software renderer.
- **Minecraft 26.4.x did not open a window in that test.** Its new renderer
  tried Vulkan (no surface extension under Xvfb) and OpenGL (no matching
  GLX visual under Xvfb) and then waited until it was killed. This looks
  like a limit of the virtual display, not of the launcher, but 26.4.x on
  a real desktop was not tried.
- Real responses send downloads to `piston-meta.mojang.com`,
  `piston-data.mojang.com`, `libraries.minecraft.net` and
  `resources.download.minecraft.net`. The game itself then contacts
  `api.minecraftservices.com`, `sessionserver.mojang.com` and
  `pc.realms.minecraft.net`; offline it logs errors for them and carries on.
- The Microsoft sign-in chain is covered by tests against recorded-shape
  responses only. It has not been run against the live Microsoft, Xbox Live
  and Minecraft services.
- Windows and macOS code paths (path layout, `javaw.exe`,
  `-XstartOnFirstThread`, classpath separator) are written but untested.

Functional limits:

- **Sign-in needs your own approved client id.** Mojang only lets
  applications it has approved call the Minecraft services API, so no client
  id is bundled. Without one nobody can sign in, and so nobody can start
  the game, offline or not; installing versions, mods and everything else
  works.
- **Offline mode** works for singleplayer and offline-mode servers only,
  and only for owners (see "Usage").
- **The ownership check runs on the player's own computer.** It has no
  option that skips it, but someone who writes both a matching
  `accounts.json` and a keychain entry by hand, as the end-to-end tests
  do, or who changes the source, gets past it. Ownership is asked again
  only when a Microsoft account's token is refreshed, not at offline
  launches, so an owner who only plays offline stays confirmed.
- **Microsoft accounts need a system keychain.** There is no fallback to
  a file: on Linux without a running Secret Service (a server or a
  minimal desktop without GNOME Keyring or KWallet, or no D-Bus session
  bus) `ferrite login` stops with an error before the sign-in starts, so
  the game cannot be started there.
- **Tokens written by earlier versions are not moved.** Before the
  keychain was used, `accounts.json` held the tokens itself. Such a file
  is rewritten without them the first time it is read, and its Microsoft
  accounts need `ferrite login` again.
- **The keychain was tested on Linux only** (GNOME Keyring through
  `dbus-run-session`, with the real `keyring` backend). On macOS and
  Windows the token store compiles and the Windows `ferrite.exe` links, but
  neither was run.
- **Keychain entries are shared between data directories.** They are named
  by the account's UUID only, so two data directories (`--root`) signed in
  to the same account use the same tokens, and removing the account in one
  of them signs the other out too.
- The game still receives the Minecraft access token on its command line
  (`--accessToken`), as with every launcher, so other programs of the same
  user can see it while the game runs. The refresh token never reaches the
  game.
- **Java selection:** an exact major version match is preferred. For
  versions that need Java 16 or newer, a newer Java is accepted; versions
  that need Java 8 only accept Java 8. If nothing fits, the Java runtime
  published by Mojang is downloaded. Mojang does not publish runtimes for
  every platform (for example Linux on ARM), so there you must install Java
  yourself or pass `--java`.
- **Runtime downloads** use the uncompressed files from Mojang's runtime
  index, not the LZMA ones, so they are larger than necessary.
- **Mod loaders:** a version JSON that uses `inheritsFrom` placed in
  `versions/<id>/` is resolved and launched. Installing loaders is covered
  in stage 1b below.
- **OS version is not detected**, so rules that match on `os.version` never
  apply. In the official data this only affects an old Windows 10
  workaround argument.
- **Natives are extracted to `versions/<id>/natives`**, so starting the
  same version twice at the same time is not supported.
- **One game directory per launch** with `ferrite launch` (use `--game-dir`).
  Profiles (stage 1c) give each profile its own directory.
- **Downloads are not resumed.** An interrupted file starts again from
  zero. Progress counts bytes of retried attempts twice.
- **Quick Play:** `--world` and `--server` are supported; the Quick Play
  log file (`quickPlayPath`) is not.
- **Very old versions** (before 1.6, which use `map_to_resources`) are
  handled by the code but untested, and they may try to reach skin and
  sound servers that no longer exist.
- The CLI has no cancel command; stopping it with Ctrl+C stops downloads
  but may leave `*.ferrite-part` files behind (they are replaced on the next
  run).
- **The game's log is printed as it comes.** Vanilla and Fabric write their
  console log as log4j XML events, and the CLI shows that XML instead of
  plain lines. NeoForge writes plain lines.
- **Progress totals count only what is missing**, so a second install shows
  small totals such as `0.0/113.1 MiB` for files already present.

### Stage 1b: mod loaders

What was verified and what was not:

- Fabric and NeoForge installs and launches were verified end to end
  against the local fakes described under Testing, on Linux x86_64.
- They were also run against the real services (December 2026, Linux
  x86_64): Fabric Loader 0.20.1 for 1.21.1 and 26.4.1 from
  `meta.fabricmc.net` and `maven.fabricmc.net`, and the real NeoForge
  installers 21.1.268 (Minecraft 1.21.1, six processor steps) and
  26.1.2.130 (one step) from `maven.neoforged.net`. Fabric 1.21.1 and
  NeoForge 1.21.1 reached the title screen with mods loaded; NeoForge
  26.1.2 got as far as creating its OpenGL context. Fabric on 26.4.1 loaded
  and then stopped where vanilla 26.4.x does (see stage 1).
- Forge, Quilt and the NeoForge server side were not tried.

Functional limits:

- **Only Fabric and NeoForge.** Quilt, Forge and other loaders are not
  wired in. NeoForge for Minecraft 1.20.1 (published as
  `net.neoforged:forge`) is not supported. The installer crate reads the
  generic Forge format, but Forge itself has not been tried.
- **NeoForge version to Minecraft version mapping** is derived from the
  version number: `21.1.x` is Minecraft 1.21.1 and `21.0.x` is 1.21, and
  the year-based numbers keep the Minecraft version in front
  (`26.1.2.130` is 26.1.2). This matched the real releases checked. Newer
  Minecraft versions often have only beta NeoForge builds, which `loader
  list` hides unless `--all` is given.
- **Processors are third-party Java programs** from the installer and the
  NeoForge maven repository. They run with your user's permissions. The
  first step downloads Mojang's mappings itself from
  `launchermeta.mojang.com` and the Mojang hosts it points to, so the
  launcher's mirror settings do not apply to it and the first NeoForge
  install needs those hosts; the other steps work on local files.
- **An installed loader is detected by its files.** When the version JSON
  matches the installer's and every library it lists exists (and matches
  its hash where one is given), the processors are skipped. A processor
  output that is not a library (none in current NeoForge installers) would
  not be checked. A failed or interrupted install removes the version JSON
  first, so it is redone on the next launch.
- **Processor output is hidden** in the CLI. Only the last 20 lines are
  shown when a step fails.
- **Mods are not managed.** Put them in `<game dir>/mods` yourself; use
  `--game-dir` to keep modded and vanilla worlds apart.
- **Offline:** when the version list cannot be fetched, the newest loader
  already installed for that Minecraft version is used (with a warning).
  The downloaded NeoForge installer is kept under `libraries/` and finished
  processor steps are skipped, so relaunching an installed NeoForge works
  offline.
- **Each child version gets its own copy of the base client jar**
  (`versions/<id>/<id>.jar`), as the official launcher does, which costs
  disk space.

### Stage 1c: launch profiles

What was verified and what was not:

- Creating, listing, editing, copying, selecting and deleting profiles is
  covered by unit tests and was tried by hand with the CLI. Launching a
  profile was verified end to end against the local fakes (Fabric, own
  game directory, offline relaunch) on Linux x86_64. Fabric and NeoForge
  profiles were also launched against the real servers (see stages 1b and
  1e).

Functional limits:

- **No locking.** Two launcher processes changing profiles at the same
  time do not corrupt files (each write replaces the file in one rename),
  but the last write wins and the other change is lost. Name uniqueness is
  checked when saving, so two processes creating the same name at the same
  moment can both succeed.
- **Floating versions.** `latest-release` and an unpinned loader version
  are resolved at every launch, so the game that starts can change
  without the profile changing. Pin a version to avoid that.
- **Deleting keeps game files by default.** `--delete-game-dir` removes
  only a profile's own `instances/<id>` directory; shared and custom
  directories are never deleted. A kept directory is not reused: a new
  profile with the same name gets a new id (`<name>-2`).
- **Copying copies settings only**, not saves, mods or options.
- **Ids are ASCII.** The id is made from the ASCII letters and digits of
  the name; a name without any (for example a Japanese name) gets the id
  `profile`, `profile-2`, and so on. Names themselves can use any script.
- **Custom game directories must be absolute paths.** The CLI turns a
  relative path into an absolute one when it is given.
- **No per-profile resource pack or world management**, no icons, no
  import from other launchers and no export. Mods are handled by stage 1e.
- **Last played is stored as Unix seconds** and shown as such by the CLI.
- A profile names its account by id or name; the account itself still
  lives in `accounts.json`, and a profile that names a removed account
  fails at launch until it is edited (`--account default`).
- Broken profile files are reported and skipped by `list`, never rewritten
  or deleted.

### Stage 1d: game sandbox

What was verified and what was not:

- Verified on Linux x86_64 (kernel 6.18, Landlock ABI 7) with the fake
  game: files outside the allowed paths cannot be read or written, the
  shared `libraries` directory is read-only, the environment is cleaned,
  and `strict` blocks TCP while `filesystem` allows it.
- **Verified with the real game in one setup only**: NeoForge 21.1.268
  for Minecraft 1.21.1 with JEI and Sodium reached the title screen in
  both `filesystem` and `strict` on Linux x86_64, under Xvfb with Mesa's
  software renderer (llvmpipe) and no sound device. In `strict` the
  game's own calls to Mojang's services failed as expected. Real GPU
  drivers, Wayland, PulseAudio or PipeWire and other mods were not tried.
  If something fails, a missing path in the policy is the likely cause.
- **macOS is unverified.** The Seatbelt profile was only compile-checked
  (cross-compiled) and unit-tested as text; it was never run on a Mac.
- **Windows is unverified.** The AppContainer backend was cross-compiled
  and linked (`ferrite.exe` for `x86_64-pc-windows-gnu`), and its
  argument quoting, environment block and grant plan are unit-tested on
  Linux, but it was never run on Windows. Whether OpenGL drivers, sound
  and Java work inside an AppContainer was not tried.
- The Landlock rules for UNIX sockets (ABI 9, Linux 7.1) and the rules for
  older kernels (ABI 1 to 6) were not run; only ABI 7 was available.

Linux (Landlock + seccomp):

- **UNIX sockets by path are open on kernels before Linux 7.1** (Landlock
  ABI 9). The game can then talk to the D-Bus session bus (which can start
  programs outside the sandbox through systemd), an SSH or GPG agent, and
  similar services. Through the bus it can also ask the Secret Service for
  the account tokens (and any other secret in an unlocked keyring), which
  it cannot do with `accounts.json`; this was checked on Linux 6.18
  (Landlock ABI 7), where a confined process connected to a socket outside
  its rules. This is the biggest gap on current kernels; the
  launcher warns about it at every launch.
- **Strict mode still resolves names** through a local resolver socket
  (systemd-resolved, nscd), so a mod can leak data in DNS queries on such
  systems. Connections themselves are blocked.
- **X11 is shared.** Under X11 the game can read other windows and send
  them input. Wayland does not allow this.
- **Abstract UNIX sockets are open when `DISPLAY` is set.** X11 clients
  connect to the display through an abstract socket, so Landlock's scope
  for abstract sockets (ABI 6) is not applied under X11, and the game can
  reach any service that listens on one. Without `DISPLAY` (Wayland only)
  they stay blocked. The launcher warns about this at launch.
- **`/proc` and `/sys` are readable**, so the game can see other
  processes' command lines and hardware details. It cannot read their
  environment or memory (Landlock blocks ptrace on ABI 6 and later).
- **Input devices and `/dev/shm`**: `/dev/input` is readable (some
  controller libraries need it), and `/dev/shm` is writable (audio and
  graphics use it), so data can be left there.
- **Older kernels lose protections**: before ABI 6 the game can signal
  other processes and use abstract UNIX sockets; before ABI 5 device
  `ioctl` is not controlled; before ABI 4 there is no TCP rule (strict
  still blocks network through seccomp); before ABI 3 files can be
  truncated; on ABI 1 renames across directories always fail. Without
  Landlock (before Linux 5.13 or when disabled) the sandbox is refused.
- **Strict mode filters socket families**, not addresses: local
  `AF_UNIX` and `AF_NETLINK` sockets stay allowed, everything else is
  refused. `io_uring` is disabled for the game in strict mode.
- Supported for seccomp: x86_64, aarch64 and riscv64. Other
  architectures can use `filesystem` but not `strict`.
- Opening links or folders from the game (`xdg-open`) does not work, and
  shader caches and other per-user caches start empty in the private
  `HOME`.
- A PulseAudio cookie in your real home directory is not visible; this
  works when the sound server accepts the process by its user (the usual
  setup), but was not tested.

macOS (Seatbelt through `sandbox-exec`):

- The profile denies writes outside the game directory and reading files
  in your home directory except the allowed ones, and in `strict` all
  network except local sockets. It starts from "allow everything", so
  system services, Mach ports and other operating system interfaces stay
  reachable; through them a mod may still be able to start programs that
  are not sandboxed (for example with the `open` command). Treat it as
  weaker than Linux.
- The keychain is one of those services. Its entries for the account
  tokens allow only the `ferrite` program to read them without asking, so
  a mod that asks through Java should make macOS show a password prompt
  for `java`. This was not tried on a Mac.

Windows (AppContainer + job object):

- Each game directory gets its own AppContainer, so two sandboxed
  profiles cannot read each other's files. The container reaches only
  the paths of the policy plus what Windows lets every app read.
- **Access entries are written to your files.** An AppContainer can only
  use a file whose access list names it, so the launcher adds an entry
  for the container to the game directory, the shared `versions`,
  `libraries` and `assets` directories and the Java runtime. The entries
  name only that container and stay after the game exits; a container
  profile also stays under `%LOCALAPPDATA%\Packages`. Turning the sandbox
  off does not remove them. The first sandboxed launch of a profile walks
  these folders once, which can take a few seconds.
- The launcher refuses to add entries to a drive root, your user folder
  or a folder above it (for example a custom game directory set to your
  user folder). While walking folders it does not follow links or
  junctions and skips files with more than one hard link, so the game
  cannot use a planted link to get access elsewhere; such files are not
  readable in the sandbox. Cloud placeholder files (OneDrive) are also
  skipped.
- A Java runtime under `Program Files` is used as it is (every app may
  read it); one elsewhere gets an entry too.
- **Readable for every app**: the Windows folder, `Program Files` and
  parts of the registry stay readable, as for any Store app.
- **Network**: `filesystem` gives the container the internet, internet
  server and private network capabilities; `strict` gives none, so
  Windows Firewall drops all its connections. Either way an AppContainer
  cannot connect to servers on the same computer (`localhost`), so a
  local test server or a proxy on this PC does not work. Name lookups go
  through a Windows service and may still work in `strict`.
- The job object stops the game from switching desktops, logging you off
  and changing system-wide settings. It does not stop clipboard access,
  and it does not limit display settings (fullscreen needs them). The
  container runs at low integrity, so Windows already keeps it from
  sending input to your other windows.
- Processes the game starts stay in the same container and job.
- Paths the JVM reads at start-up for itself (for example the user's
  profile folder) are not reachable; `user.home`, `TEMP`, `APPDATA` and
  `LOCALAPPDATA` point into `<game dir>\.ferrite-sandbox\`. The Java
  preferences store in the registry cannot be written, which Java reports
  as a warning.
- Needs Windows 8 or later.
- Whether a game in the AppContainer can read Credential Manager, which
  holds the account tokens, was not checked. The launcher grants the
  container no capability for it.

All systems:

- The sandbox protects what is **outside** the game directory. A profile
  using the `shared` game directory or a custom one shares it with other
  profiles, and mods can change anything in it, including other mods.
- The shared `versions`, `libraries` and `assets` directories are readable
  by every sandboxed game (they hold no secrets); skins are cached in
  `assets/skins`, which is writable.
- The launcher itself, installers and NeoForge's installer processors are
  not sandboxed; only the started game is.

### Stage 1e: mods from Modrinth and CurseForge

What was verified and what was not:

- The API clients, the install pipeline and the CLI are covered by unit
  tests (in-memory HTTP) and by `tests/e2e/mods.sh` against a local fake
  of both APIs.
- Modrinth was also used for real (December 2026): search, adding Sodium
  and Mod Menu to a Fabric 1.21.1 profile (which pulled in Fabric API and
  Text Placeholder API), `list`, `update --check` and `remove` with its
  unused dependencies; adding JEI (with its beta-only dependency
  MezzConfig) and Sodium to a NeoForge profile. The files came from
  `cdn.modrinth.com`, and both games started with the mods loaded.
- Reading dependencies from the jars was tried against real Modrinth
  files (December 2026): with Fabric API put into `mods/` by hand, adding
  Mod Menu did not download Fabric API again and saw that Mod Menu
  bundles Text Placeholder API; on NeoForge, JEI's requirement on
  `mezz_config` was met by MezzConfig's library jar, and Create's bundled
  Flywheel and Ponder were recognised. A requirement that only a jar
  declares and Modrinth does not list was tested against the fake API
  only, because no real mod with that gap was at hand. The game was not
  started for these checks.
- **CurseForge was not tried with a real key.** Without one, the launcher
  stops with a clear error before sending any request. No key was
  available, so the real API's answers and downloads from
  `edge.forgecdn.net` and `mediafilez.forgecdn.net` are untested.
- An optional dependency is mentioned by its project id, not its name.

Functional limits:

- **Only Fabric and NeoForge profiles**, and a profile's mods must declare
  exactly its loader. Quilt mods are not offered to Fabric profiles, and
  Forge mods are not offered to NeoForge profiles, even for Minecraft
  1.20.1 where many Forge mods also run on NeoForge.
- **Exact Minecraft version match.** A mod must list the profile's
  version; a mod that lists only `1.21` is not offered for `1.21.1` even
  if it would work.
- **Dependencies listed by a service stay within that source.** A
  Modrinth mod's listed dependencies come from Modrinth and a CurseForge
  mod's from CurseForge. Only a mod id that a jar requires and nothing
  provides is looked up on the other source too.
- **Looking up a mod id is a guess.** A jar names a mod id
  (`cloth_config`), the services name projects (`cloth-config`). The
  launcher tries the id as a slug, then with `_` as `-`, then the first
  three search results, and accepts a project only if its newest fitting
  file really contains that mod id. A mod whose project is named
  differently from its id and ranks low in search is reported missing
  even though it exists.
- **Reading jars costs downloads.** To see what a new mod requires, its
  file is downloaded while planning, so `add --dry-run` and
  `update --check` download the new files (into `<root>/cache/mods`,
  emptied after a successful install). `--no-deps` reads no jars. A file
  without a published SHA-1 is not reused from the cache.
- **Jar version ranges are reported, not used to choose.** A required
  version range in a jar is checked against the version that is
  installed or planned, and a mismatch is printed as a note; the launcher
  does not look for an older or newer version that fits. Only versions in
  the usual `1.2.3-pre+build` shape can be compared; anything else counts
  as fitting. (`ferrite mod check`, Stage 1f, reports every relation of
  every jar, but also does not pick another version.)
- **Only mods being installed get their missing requirements filled.**
  An unmet requirement of a mod that was already in the folder (installed
  earlier, or by hand) is not fixed unless that mod is part of the
  current `add` or `update`; `ferrite mod check` reports it.
- **Loader-provided ids are a fixed list** (`minecraft`, `java`,
  `fabricloader`, `neoforge`, `mixinextras` and a few more). A requirement
  on another id that the loader itself provides would be looked up as a
  mod.
- **Jar limits.** A metadata file larger than 1 MiB, a nested jar larger
  than 64 MiB, nesting deeper than four levels or more than 512 nested
  jars in one file are skipped. Quilt's `quilt.mod.json` and Forge's
  older `mcmod.info` are not read.
- **Incompatibility is checked one way.** A mod that declares another as
  incompatible is refused if that other mod is installed, but installing
  the other mod later is not refused, because the record does not keep
  incompatibility lists. `ferrite mod check` (and the check before each
  launch) reports both directions, also for jars added by hand.
- **Dependency choice is simple.** The newest fitting version of each
  required project is taken (in the request's channel, falling back to
  beta or alpha with a note); version ranges inside the mod's own metadata
  (`fabric.mod.json`, `neoforge.mods.toml`) are not read, so a mod that
  needs an older library version than the newest one can still fail at
  game start.
- **Versions are ordered by publication date**, not by version number. A
  backported fix published after a newer major version can be picked as
  "newest".
- **Updates replace without asking per mod.** `update` takes every listed
  update; there is no pinning to keep one mod at a version (use
  `update <mod>` to limit it). Updates do not remove dependencies that the
  new version no longer needs (`remove` does).
- **No data packs.** Resource packs and shaders have their own commands
  (stage 1k); modpacks are imported with `ferrite modpack` (stage 1j).
- **No locking.** Two launcher processes changing the mods of the same
  game directory at once can lose one of the record updates. Profiles that
  share a game directory (`shared` or the same custom path) share one
  `mods` folder and one record, checked against whichever profile runs the
  command.
- The record file lives in the game directory, which a sandboxed game may
  write to. A changed record cannot make the launcher touch files outside
  `mods/` (file names are checked when it is read), but it can make `list`
  and `update` show wrong information.
- Search results are one page; `--offset` pages through them. There is no
  sorting option, no category filter and no client- or server-side
  filter.

### Stage 1f: mods check

What was verified:

- Unit tests for the rules, `tests/e2e/mods.sh` for `ferrite mod check`
  and `tests/e2e/run.sh` for the check before a launch (see Testing).
- Real Modrinth files (December 2026). Fabric 1.21.1 with Fabric API, Mod
  Menu, Sodium and Iris: no problems; without Sodium, Iris's requirement
  `sodium 0.8.x` is reported missing; the same jars in a Minecraft 1.21
  profile with Fabric Loader 0.15.0 report Iris's Minecraft range and the
  loader versions that Fabric API, Mod Menu and Sodium need. NeoForge
  1.21.1 with JEI, MezzConfig, Sodium and Iris: the old NeoForge 21.1.77
  is reported for JEI, Sodium and Iris's bundled modules, and 21.1.268
  passes. The games were not started for these checks, so the results
  were compared with what the jars declare, not with the loaders' own
  error screens.

Functional limits:

- **One copy is enough, and the newest bundled copy is the one checked.**
  A requirement counts as met when any copy of the mod (its own jar, a
  copy bundled in another jar, a `provides` alias) fits. Of several
  bundled copies of one mod, only the one the loader is expected to load
  (a jar's own copy, else the newest) has its own requirements checked.
  Fabric and NeoForge resolve this with a solver and can pick an older
  copy when the newest one does not fit; the check then reports an error
  that the loader would avoid, or misses a combination the loader cannot
  solve.
- **Versions that cannot be compared are not guessed.** They are
  reported as warnings ("could not be checked"). Minecraft snapshots
  (`24w14a`) cannot be compared with Fabric ranges at all; `-snapshot-N`
  ids are mapped to `alpha.N`, which may not be what Fabric Loader uses.
  Versions of ids the loader provides besides Minecraft, the loader,
  FancyModLoader and Java (`mixinextras`, `forge` on NeoForge) are
  unknown.
- **Java and FancyModLoader are known only after an install.** Before a
  version was installed, `mod check` reports Java and `javafml`
  requirements as unchecked. The Java version is the one the launcher
  would pick now; a profile's `--java` path is probed.
- **NeoForge's support matrix is copied, not read.** FancyModLoader also
  accepts Minecraft 1.21 and NeoForge 21.0.166 on Minecraft 1.21.1 (and
  1.21.7 / 21.7.26-beta on 1.21.8). These pairs are built in and must be
  extended by hand for later releases.
- **Severities are this launcher's choice.** A jar for another loader is a
  warning (the loader does not load it, but may or may not complain); a jar whose mods file cannot be
  parsed is a warning (the loader may still read it); an optional
  NeoForge dependency that is present at a version outside its range is
  an error (NeoForge refuses it), while Fabric's `suggests` is only a
  note.
- **Not read:** Fabric's `environment` field (server-only mods are
  checked like client mods), dependencies NeoForge marks `side="SERVER"`
  (skipped), Quilt's `quilt.mod.json`, Forge's `mcmod.info`, and
  `provides` ids that two jars both claim (only own mod ids are checked
  for duplicates).
- **Forge mods on NeoForge 1.20.1.** For Minecraft before 1.20.5, a
  NeoForge profile also reads `mods.toml`, so Forge mods are checked as
  if NeoForge loaded them; many of them do not run there.
- **The check before a launch reads the folder once.** Jars that the game
  or another program adds while it starts are not checked.

### Stage 1g: dependency overrides

What was verified:

- Unit tests for the file edits (new files, files with entries and
  comments written by hand, inline tables, broken files, symbolic links,
  loader switches) and for the mods check with overrides;
  `tests/e2e/run.sh` with the fake Fabric loader (see Testing).
- The file formats were taken from the loaders' source: Fabric Loader's
  `DependencyOverrides` (present since 0.12.12) and FancyModLoader's
  `FMLConfig` and `ModSorter` (read from the 1.0.1, 2.0.17, 3.0.45, 4.0.45
  and 13.0.2 jars: only 4 and later have `dependencyOverrides`).
- The real loaders' own readers, run on files the launcher wrote
  (December 2026). Fabric Loader 0.16.14's `DependencyOverrides` with its
  metadata parser: a mod with `depends` on `fabricloader >=99`,
  `missing_lib` and `minecraft 1.21.1` and `breaks` on `missing_lib`, with
  overrides for `fabricloader` and `missing_lib`, keeps only the
  `minecraft` requirement. FancyModLoader 4.0.45's `FMLConfig` (NeoForge
  for 1.21.1) reads both overrides as removals from an `fml.toml` that
  also had settings of the user, rewrites the file as it does on every
  start, and the launcher then edits that rewritten file and removes its
  entries again, which FancyModLoader reads as no overrides.
- Load orders with the same FancyModLoader: `create = ["-flywheel",
  "-jei", "-minecraft", "+flywheel"]` and `jei = ["+create"]` are read as
  three removals and two load-after entries.

Not verified: a game started with overrides by a real Fabric Loader or
NeoForge (the loading step that uses them, `ModSorter` on NeoForge, was
read but not run). The fake loaders in the end-to-end test ignore the
files.

Functional limits:

- **Only dropping is offered.** A wider but still limited range (say
  `>=1.20` instead of `>=1.21`) cannot be set, and new relations cannot be
  added.
- **NeoForge load orders come from the jars at launch.** What is written
  back depends on what the mods in `mods/` declare when the game starts;
  a mod added afterwards gets it at the next launch. Load orders on a mod
  that is not installed are left out.
- **Overrides go by mod id.** They apply to every copy of the mod,
  bundled ones included, and to nothing else; a jar that declares several
  mods needs one override per mod.
- **The files are written at launch, not when an override changes.** A
  removed override stays in the loader's file until the next launch from
  this launcher (a launch stopped by the mods check does not get that
  far). Another launcher started in between still sees it.
- **Hand-written entries identical to the launcher's** cannot be told
  apart from them and are removed together.
- **A broken override file stops the launch.** When the JSON or TOML
  cannot be read, the launcher refuses to overwrite it and names the file.
- **Symbolic links are refused, but there is a window.** The game can
  write in its game directory, so a link at `config` or at the file is
  refused instead of followed. The check and the write are not atomic, so
  a game still running in the same directory could swap a link in between.
- **Older loaders ignore the file.** Fabric Loader before 0.12.12 and
  NeoForge before Minecraft 1.21.1 (FancyModLoader 1 to 3) do not read
  overrides; the launch warns and the game fails as before. When
  FancyModLoader's version is not known, no warning is printed.

### Stage 1h: git history

What was verified:

- Unit tests with git 2.43 on Linux: creating the repository outside the
  game directory, the default `.gitignore`, commits only on changes, the
  fallback identity, remotes, pushes to a local bare repository, failing
  pushes, git missing, and the commits before a launch and after the exit
  with a background push. `tests/e2e/run.sh` with the fake game (see
  Testing). The CLI was tried by hand.

Not verified: pushing to a hosted service (GitHub and others), macOS and
Windows, and a real game's directory (only the fake game's files).

Functional limits:

- **Whole files, every change.** Worlds (region files) and mod jars are
  binary; every change adds a new copy of the changed files to the
  history, so a played world makes the repository grow quickly. Add
  `saves/` to `.gitignore`, or prune the history with git, when that
  matters.
- **Commits happen only around launches from this launcher**, plus
  `enable` and `commit`. Changes made while no launch is running are
  committed at the next launch, together; nothing watches the directory.
- **No restore command.** Going back is done with git through
  `ferrite profile git run -- ...`. The settings copy
  (`ferrite-profile.json`) is only written; restoring it does not change
  the profile, which keeps its own file in `profiles/<id>.json`.
- **Only the current branch is pushed,** to the branch of the same name.
  A push that the remote refuses (for example because it has other
  commits) is reported and not retried or forced.
- **Pushes cannot ask for a password.** A remote that needs one typed in
  fails with a warning; SSH can still ask on the terminal when it has no
  key in an agent.
- **No timeout on pushes.** The push after the exit runs until git ends;
  a slow or hanging remote keeps the launcher from finishing.
- **A failed commit before the launch skips that launch's push**, and the
  game still starts. The commit after the exit and its push are tried
  anyway.
- **Repositories inside the game directory** (for example a resource pack
  you develop with its own `.git`) are recorded only as a pointer to
  their commit, not their files. A `.git` directly in a custom game
  directory is left alone and not used.
- **Two profiles with the same custom game directory** each keep their
  own history of it, and each writes its settings to the same
  `ferrite-profile.json`.
- **The game can still change what is committed.** The game directory
  (with `.gitignore` and the settings copy) is writable by the game, so a
  mod could hide files from the history or change them before the commit
  after the exit; it cannot reach the git directory.
- **No locking.** Two launches of the same profile at the same time can
  collide on git's index lock; the second commit then fails with a
  warning.

### Stage 1i: changing versions, Java and libraries

What was verified:

- Unit tests for the Java runtime lookup by version, the Java choice
  (exact version from installed runtimes, no downloads), the library
  override model and patching (versions for every classifier, one
  classifier, local jars, removal, additions, old-style natives, module
  path arguments), the installer with overrides (checksums from `.sha1`,
  changed local jars) and the version checks against fake services.
- `tests/e2e/run.sh` with the fake game: refused edits (unknown Minecraft
  and loader versions, a loader without support), a version change and
  `ferrite profile install`, a NeoForge pin released by a version change,
  a Java version that is found and one that does not exist, and library
  overrides (a newer library with its checksum, an added one without, a
  removed natives library, a local jar, an unknown version, an override
  that matches nothing, reset).
- Against the real servers on Linux x86_64: the edit checks against
  Mojang's manifest, Fabric meta and the NeoForge maven (unknown
  Minecraft version, Fabric Loader version that does not exist, a pinned
  NeoForge version for another Minecraft version, the NeoForge pin
  released on a change to 1.21.4); NeoForge 21.1.268 for 1.21.1 with
  `org.ow2.asm:asm` set to 9.11.1 from the NeoForge maven reached the
  texture loading of the title screen with the new jar on the module path;
  vanilla 1.21.1 with `--java 25` downloaded Mojang's Java 25 runtime and
  reached the same point (no window under Xvfb, see stage 1). Maven
  Central could not be reached from the test machine, so `--repo` was
  only tried against the fakes.

Not verified: macOS and Windows; replacing LWJGL or other natives in a
real game; Fabric with library overrides in a real game.

Functional limits:

- **Library overrides are not checked for compatibility.** The launcher
  does not know whether a game or mod works with another version of a
  library; a wrong one shows up as a crash at start. Libraries that belong
  together (all of LWJGL, all of ASM) have to be set one by one.
- **Repositories only have what they host.** Mojang's library server has
  only the versions Mojang's own versions use, so a newer version usually
  needs `--repo` (for example Maven Central). The default repository of a
  replaced library is guessed from its download URL; a version JSON that
  lists a library with neither a repository nor a URL falls back to
  Mojang's server.
- **Unchecked downloads are possible.** A jar from a repository that
  publishes no `.sha1` file is downloaded without a check, and a checksum
  is only as trustworthy as the repository that serves it.
- **An override that does nothing is only a warning**, at the next
  install or launch, for example after a version change removed the
  library. Listing needs the version installed.
- **Version checks need the services.** Offline, the Minecraft version is
  checked against the cached manifest when there is one, and loader
  versions are not checked. A NeoForge version whose number does not tell
  its Minecraft version is not checked against it.
- **No compatibility check between a Java version and the game** beyond
  the warning: the mods check knows a mod's Java requirement, but a
  Minecraft version on a Java older than it needs simply fails to start.
  Mojang has no runtime for some Java versions (Java 11, for example);
  those must be installed on the system.
- **Changing versions keeps everything else**: worlds, options and mods in
  the game directory are not converted or backed up. Opening a world in an
  older Minecraft version than it was saved with can damage it; use the
  git history (stage 1h) or a copy of the profile to try a version.

### Stage 1j: modpacks

What was verified:

- Unit tests for both pack formats, safe paths, allowed hosts, the zip
  limits, planning against in-memory Modrinth and CurseForge APIs,
  importing (downloads with a fallback URL, overrides, records, the
  cleanup after a failed download), filling in hand-downloaded files, and
  the launcher's profile creation and rollback.
- `tests/e2e/modpack.sh` against fake Modrinth and CurseForge APIs (see
  Testing).
- Against the real Modrinth (December 2026, Linux x86_64):
  Fabulously Optimized 6.5.0 (Fabric 0.19.3, Minecraft 1.21.1, 50 mods,
  63 override files) was imported by slug with all 50 mods recorded under
  their names, and the game reached the title screen with 44 mods loaded
  and the pack's name on it. Optimized fps
  3.1.24 (NeoForge 21.1.268, 24 mods) was imported and the game started
  to Minecraft's first-start screen. Create+ 6.0.0 alpha f (NeoForge, 155
  files, 765 override files) was imported; Ferrite's mods check found a
  real error in that pack (a mod needs a newer GML than the pack
  contains), so it was not started. Real packs write a client environment
  of `"unknown"`, which the format description does not list; such files
  are installed.
- **CurseForge was not tried for real.** No API key was available, so the
  real API's answers for packs, files and projects (and its class ids)
  are only known from its documentation and tested against the fake.

Functional limits:

- **Only Fabric and NeoForge packs.** Forge, Quilt and NeoForge for
  Minecraft 1.20.1 packs are refused with a message, also when most of
  their mods might run elsewhere.
- **A pack is imported once, into a new profile.** There is no update
  of an imported pack to a newer version of it, and no export of a
  profile as a full pack (Stage 1l exports and imports mod lists, which
  carry mods only). `ferrite mod
  update` updates single mods, which moves the profile away from the
  pack's versions.
- **Optional files are all or nothing.** `--no-optional` leaves out every
  optional file; there is no choice per file.
- **SHA-1 only.** Modrinth packs also publish SHA-512; the launcher checks
  the SHA-1 (as for every other download) and requires that both are
  present.
- **CurseForge files of other kinds than mods, resource packs and
  shaders** (worlds, data packs, customization) are not installed, and a
  CurseForge file that CurseForge no longer has is only warned about.
- **Hand-downloaded files are not recorded** in `ferrite-mods.json`; they
  count as mods added by hand (`mod list` shows them as such, `mod update`
  does not update them).
- **Limits on the zip**: at most 200,000 entries, 2 GiB per override file
  and 8 GiB of overrides in all; the pack index may be at most 64 MiB.
- **The pack decides what runs.** A pack's mods and override files (configs,
  scripts, options) are taken as they are. Use a sandbox level for packs
  you do not trust (stage 1d).

### Stage 1k: resource packs and shaders

What was verified:

- Unit tests for the pack kinds and which versions fit, the record, the
  Modrinth and CurseForge requests (in-memory APIs), the pack manager
  (add, update, a new Minecraft version, files added by hand, failed
  downloads, local zips and their contents), `options.txt` and the Iris /
  Oculus properties files (escapes, continued lines, files that do not
  exist yet), the launcher's shader mod detection, and the modpack import
  recording packs.
- `tests/e2e/packs.sh` against fake Modrinth and CurseForge APIs (see
  Testing).
- Against the real Modrinth (December 2026, Linux x86_64): Faithful 32x
  (resource pack) and Complementary Shaders - Reimagined r5.10.1 were
  found and added to a Fabric 1.21.1 profile, which got Iris 1.8.14 and
  Sodium 0.8.13 added; the game was started under Xvfb and its log shows
  "Using shaderpack: ComplementaryReimagined_r5.10.1.zip", Faithful in
  the resource packs it loaded, and the game taking the pack out of
  `incompatibleResourcePacks` because it fits. A NeoForge 1.21.1 profile
  was planned with Iris and Sodium for NeoForge (dry run). Updating a
  real pack to a new file name was not tried (only against the fake).
- **CurseForge was not tried for real** (no API key). Its class ids for
  resource packs (12) and shaders (6552) come from its documentation;
  whether its shader files list Minecraft versions as reliably as
  Modrinth's is not known.

Functional limits:

- **Shader mods come from Modrinth only**, and only Iris and Oculus are
  known. OptiFine (and OptiFabric) is not detected or installed; a profile
  that has it gets Iris added unless `--no-shader-mod` is given.
- **No shader mod for NeoForge 1.20.2 to 1.20.6.** Iris has NeoForge
  builds from Minecraft 1.21, and Oculus on Modrinth lists NeoForge only
  for 1.20.1, a version NeoForge never had (it is for Forge). `shader add`
  says so; the pack is installed anyway.
- **One shader pack per profile is on**, as in the game. Shader packs
  have per-pack settings (`shaderpacks/<file name>.txt`, written by Iris);
  Ferrite neither reads nor carries them over when an update renames the
  file.
- **Settings while the game runs**: the game rewrites `options.txt` and
  the shader settings when it saves them, so a change made by Ferrite
  while the game is running may be lost.
- **Pack format is not checked.** Whether a resource pack fits is decided
  by the versions its source lists, not by `pack_format` in its
  `pack.mcmeta`; the game shows its own warning for a pack that does not
  fit.
- **Folders** (unzipped packs) in the pack folders are listed and can be
  switched on, but are not added, copied or removed by Ferrite.
- **No data packs** (they belong to a world) and no other kinds of
  content (worlds, Canvas pipelines, vanilla core shaders as shaders).
- Like mods: versions are ordered by publication date, `update` takes
  every update, there is no locking between two launchers, and search
  results are one page.

### Stage 1l: mod lists

What was verified:

- Unit tests for both formats (listing by hash, by recorded CurseForge
  ids and by fingerprint, left-out jars and their reasons, allowed hosts,
  that the zip holds only its index and that both parsers read it back),
  for planning with jars beside the plan and long lists, and for the
  CurseForge fingerprint and its lookup.
- `tests/e2e/modlist.sh` against the fake APIs (see Testing).
- Against the real Modrinth (December 2026, Linux x86_64): a Fabric
  1.21.1 profile with Sodium, Iris, Mod Menu and Fabric API (added by
  `mod add`) and one self-made jar was exported; the list named the four
  mods by their cdn.modrinth.com addresses and left the jar out, `modpack
  import --dry-run` read it as a Modrinth pack, and `mod import` of it
  into a Fabric 1.21.4 profile installed the 1.21.4 versions of all four.

Functional limits:

- **No jar files in a list.** That is the point of a list, so a jar that
  neither source knows (built by hand, changed, from another site) cannot
  be listed; it is named instead. A mod only on CurseForge is left out of
  a Modrinth list and the other way round.
- **Mods only.** Resource packs, shaders and configs are not exported;
  on import, files outside `mods/` and the list's overrides are counted
  and left out (`modpack import` takes a whole pack).
- **CurseForge needs an API key** for importing a CurseForge list and for
  finding mods from elsewhere on CurseForge when exporting. The
  fingerprint and its lookup are written from CurseForge's documentation
  and only tested against the fake; no key was available.
- **The loader version** a list names is the profile's pinned one, or
  the newest stable one for its Minecraft version (looked up online).
- **No environment marks.** Exported files carry no client or server
  marks, so other launchers treat every mod as required on both sides.
- **Two copies.** A listed mod installed in the profile from the other
  source under another project is not recognised as the same; the plan's
  "contains the mod … which … already provides" note warns about the
  second copy.

### Stage 1m: skins and capes

What was verified:

- Unit tests of `ferrite-skin`: reading pictures, the conversion of old
  64 x 32 skins and the opaque base layer, the default skin of a UUID
  (the order and the `floorMod(uuid.hashCode(), 18)` pick were read from
  the bytecode of 1.21.1's `DefaultPlayerSkin`, and the pick for an
  offline name was checked against Java's `UUID`), the renderer (front,
  back, sides, top, the cape only from behind), and the profile calls
  (multipart upload, cape calls, errors) against canned answers.
- `tests/e2e/skins.sh` against the fake services (see Testing), and the
  desktop page against the same fake in a headless sway session.
- The renderer drew all eighteen default skins of the 1.21.1 client jar
  as expected.

Not tried:

- **The real Minecraft services.** No approved Azure client id was
  available, so no real account could sign in; the calls (`GET
  /minecraft/profile`, `POST /minecraft/profile/skins` as
  multipart with `variant` and `file`, `DELETE
  /minecraft/profile/skins/active`, `PUT` and `DELETE
  /minecraft/profile/capes/active`) follow the publicly documented API
  and were only tried against the fake. Which default skin the real
  service gives after a reset was not seen; the preview shows the one
  the game picks for the UUID.

Functional limits:

- **Microsoft accounts only.** An offline player gets the game's default
  skin for its name and no cape; changing that needs a skin mod or a
  server plugin, which Ferrite does not set up.
- **Only owned capes** can be shown; Minecraft services decide which
  those are.
- **No skin library** at this stage; Stage 1o added one.
- **Rate limits.** Minecraft services allow only a few skin changes in a
  short time; a refused change says so and changes nothing.
- **The default skin's picture** comes from an installed client jar of
  1.19.3 or newer; without one, an offline account's page shows no
  picture.

### Stage 1n: a kept skin and cape

What was verified:

- Unit tests of `ferrite_app::flows::kept_look`: keeping, reading and
  forgetting a look (own skin or the default, cape or none), nothing
  sent when the look is in place (the texture address compared by the
  hash it ends in, also over https), a changed skin, a changed arm model
  alone, the default skin and no cape put back, a refused sign-in, and a
  cape that is no longer owned stopping only the cape; and that a change
  saved with `appearance::apply` is followed only while a look is kept.
- `tests/e2e/kept_skin.sh` (see Testing), and the switch on the desktop
  page against the fake services in a headless sway session.

Not tried:

- **The real Minecraft services**, for the same reason as Stage 1m. The
  check relies on the real service giving an uploaded skin an address
  that ends in a hash of the picture and the game's own skins an
  `alias`, as the fake does; if it did not, a kept skin would only be
  uploaded again at each launch.
- **How soon the game sees a skin put back.** It is sent before the game
  starts, but servers and the game read skins through Mojang's session
  servers, which may answer with the old one for a while.

### Stage 1o: the skin library

What was verified:

- Unit tests of `ferrite_app::flows::skin_library`: the id of a skin
  (the same pixels as drawn, invisible pixels of any colour alike), the
  guess of slim arms from a picture, adding, renaming, re-adding (the name
  kept), finding by name or id start (two skins of one name refused) and
  removing; skins seen on accounts (known by address without a picture,
  a second account first in the list), and an upload deciding the entry
  of what is served. Tests of `flows::appearance` that the own skin in
  use and an earlier own skin listed come into the library and default
  skins stay out, that a known earlier picture is not fetched again, and
  that a library skin uploaded stays one entry; of `flows::kept_look`
  that a kept skin put back is known by its new address.
- `tests/e2e/skin_library.sh` (see Testing), and the library on the
  desktop page against the fake services in a headless sway session.

Not tried:

- **The real Minecraft services.** Whether their profile ever lists
  earlier skins as inactive is not known; the documented example lists
  the skin in use only. Either way the library holds what Ferrite saw.
- **Skins used before Ferrite** cannot be listed; there is no call that
  returns them.

### Stage 1p: profile templates

What was verified:

- Unit tests of `ferrite-templates` (the file format with unknown fields
  kept, validation, finding and the store) and of
  `ferrite_app::flows::templates` (a template from a profile with mods,
  dependencies, packs that are on, a jar added by hand, settings).
- `tests/e2e/templates.sh` against the fake API (see Testing), and on the
  desktop: the Templates page, a template's page (search to add, take
  out, packs on and off, settings), Save as template from a profile, and
  New profile with a template for 1.20.1 and 1.21.1 in a headless sway
  session.

Functional limits:

- **Not tried against the real Modrinth or CurseForge.** Templates use
  the same lookups as `mod add` and `mod import`, which were.
- **Projects, not versions.** A template keeps no version of a mod; each
  new profile gets the newest that fits. To keep exact versions, export a
  mod list instead.
- **Only what the sources know.** Jars and packs added by hand, configs
  and other files are not part of a template.
- **Searches in the template's page** are for the Minecraft version the
  template was made from (the newest release for an empty one), so a mod
  without a version for it is not found there; `ferrite template add`
  takes any project.
- **No shader mod is added on its own.** When a template has shader
  packs but no Iris or Oculus, the plan says so.

### Stage 1q: profile servers

What was verified:

- Unit tests of `ferrite-server` (record, start commands of all three
  kinds, EULA, `server.properties`, which profile mods are shared and
  why, copying in and out without touching other files), the side of
  mods and relations in `ferrite-mod-metadata` and `ferrite-mod-check`,
  Modrinth's `server_side`, the console of `ferrite_app::flows::server`
  (commands, stop, end).
- `tests/e2e/server.sh` against fake server jars (see Testing).
- Against the real services, without agreeing to the EULA (`server start
  --dry-run`, then the printed command run by hand): a vanilla 1.21.1
  server, a Fabric 1.21.1 server with Lithium and Fabric API from Modrinth
  (Sodium and Mod Menu left out as client-only; Fabric Loader 0.20.1
  loaded both mods from the bundled server jar), and a NeoForge 21.1.268
  server installed by its installer. Each stopped at "You need to agree to
  the EULA".

Functional limits:

- **No full run of a real server here**, because that needs agreeing to
  the Minecraft EULA, which is the user's to do; after the agreement the
  same command runs, as the fake server shows.
- **NeoForge and CurseForge mods are shared unless left out by hand**:
  neither NeoForge jars nor CurseForge say whether a mod is for the
  client only.
- **The server's mods check does not check NeoForge's FancyModLoader
  range** (its version is not recorded for servers).
- **Mods added for the server alone are planned with the client's view of
  their jars' requirements** (NeoForge dependencies marked for the client
  only can be asked for).
- **One server per profile**, on the port in its `server.properties`;
  servers of two profiles on the same port cannot run at once.

The server's own git history (`ferrite server git`, the History part of
the Server tab) was verified by unit tests of `ferrite-launcher` (its own
repository and remote, apart from the profile's; what its `.gitignore`
leaves out; commits around a start and a push), by `tests/e2e/server.sh`
(commits and a push to a local bare repository around a fake server's
run, the profile's history kept apart, deleting the profile taking it),
and in the desktop app against the fake server.

### Stage 2: gpui UI

The design (crates, state, jobs, screens, steps) is in
[docs/ui-design.md](docs/ui-design.md).

What was verified:

- Unit tests of `ferrite-app` (flows, jobs, progress, problems) and gpui
  tests of the UI's models. Every `tests/e2e` script passes unchanged with
  the command moved onto `ferrite-app`.
- By hand, in a headless sway session on Linux x86_64 (December 2026)
  against the fake mirror and the fake mod APIs (see Testing): creating,
  editing (with the version check), copying and deleting profiles;
  installing and playing the fake game with progress, its console and
  Stop; offline accounts; adding mods with their dependencies, updates,
  removal, the mods check and dependency overrides; the hints for a
  missing CurseForge key and for files that must be downloaded by hand;
  resource packs (add, order, switch on and off, update, remove) and
  shaders (adding the shader mod, choosing a pack, turning shaders off);
  importing modpacks from a file, from Modrinth and from CurseForge,
  including filling in blocked files from the Downloads folder; the
  Advanced tab (a sandboxed launch, arguments, library overrides); and git
  history with commits and a push to a local bare repository.
- `packaging/linux/install.sh` into a temporary prefix and with `DESTDIR`.

Not tried:

- **No real game was started from the window**, only the fake one, and
  the window never talked to the real Mojang, Modrinth or CurseForge
  servers. It uses the same `ferrite-app` flows as the command, which was
  tried against them (see the earlier stages).
- **Microsoft sign-in from the window.** The test session had no keychain,
  so sign-in stopped at the keychain check (as designed) before showing a
  code.
- **GNOME and KDE.** Only sway was tried. Sway draws window borders
  itself, so the window's own title bar shows no close, minimize and
  maximize buttons there; on GNOME the window draws them.
- **Windows and macOS.** The UI was neither built nor run on them. The
  icon embedding (`ui/build.rs`), `packaging/windows/package.ps1`,
  `packaging/windows/ferrite.iss` and `packaging/macos/bundle.sh` were
  written but not run there (`bundle.sh` was only run on Linux with
  stand-in programs and without `codesign`).
- **Choosing files and dropping them.** The "Choose…" buttons use the
  desktop's file chooser through the XDG desktop portal; without one (as
  in the test session) they show an error, and a path can be typed
  instead. Dropping `.zip` and `.mrpack` files onto the window is
  implemented but was not tried.

Functional limits:

- **Linux needs Wayland.** There is no X11 backend, so an X11-only session
  cannot run the window (the command still works).
- **English only**, though every text is in `ui/src/strings.rs`.
- **No live link with the command.** Lists are read again after the
  window's own changes, when a job ends and when a tab is opened; a change
  made with `ferrite` while the window is open may not show until then (the
  profile list until the window is restarted). The two do not lock
  against each other, as with two launchers.
- **One window**: no tray icon, no notifications outside the window, no
  automatic updates of Ferrite itself.
- **Settings while the game runs**: as with the command, switching
  resource packs or shaders while the game runs may be undone when the
  game saves its options.

### Because of library

Limits that come from a dependency rather than from this code:

- **`keyring` 3.6** stores the account tokens. Version 4 needs Rust 1.88,
  above this workspace's 1.85. On Linux it uses its blocking D-Bus
  Secret Service client with a vendored libdbus (built from C sources, so
  no `libdbus-1-dev` is needed and no async runtime is pulled in). The
  Linux kernel keyring backend is not used, because it forgets the tokens
  at reboot.
- **GNOME Keyring gives secrets to any program on the session bus** once
  the keyring is unlocked (the usual state after logging in). It does
  not tell programs apart, so on Linux the tokens are as reachable to
  your other programs as an owner-only file was; only the sandbox case
  above got worse.
- **Windows credentials hold at most 2560 bytes.** Each token has its own
  entry, stored as UTF-8, so a token longer than that fails to save with an
  error. Real tokens are shorter.
- **macOS asks again after the program changes.** A keychain entry trusts
  the program that created it; an unsigned `ferrite` that was rebuilt or
  updated counts as a different program, so macOS is likely to ask for
  the login password once before it hands over the tokens (not tried).
- **On a system `keyring` has no backend for** (anything but macOS,
  Windows, Linux and the BSDs) it silently keeps secrets in memory only.
  The check before `login` writes and reads a test entry, so the sign-in
  stops there instead of losing the tokens.

- **libxcb connects to X11 through an abstract socket** and falls back to
  the path socket (`/tmp/.X11-unix/X<n>`) only when the abstract one does
  not exist, not when it is refused. So Landlock's abstract-socket scope
  cannot be used together with an X11 display (see stage 1d).
- **NeoForge's `installertools` fetch Mojang's mappings from
  `launchermeta.mojang.com`**, an address the launcher itself never uses
  (its version manifest comes from `piston-meta.mojang.com`). A network
  that allows only the launcher's hosts lets the launcher work but fails
  the NeoForge install at its first step.
- **`ureq` is blocking and HTTP/1.1 only.** Downloads run on a pool of OS
  threads (16 by default) instead of async tasks, and each asset is a
  separate request without HTTP/2 multiplexing. The UI therefore runs
  installs and other long work on threads of its own (`ferrite-app`'s
  jobs), never on gpui's executor.
- **`ureq` proxy support reads environment variables only**
  (`ALL_PROXY`, `HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`). System proxy
  settings, PAC files and the Windows registry proxy are not used (the
  optional `win-system-proxy` feature is not enabled).
- **`zip` is built with the `deflate` method only.** Native archives and
  loader installer jars that use other compression methods (bzip2, zstd,
  LZMA) cannot be read. Mojang's archives and the NeoForge installer use
  deflate.
- **`quick-xml`** is used as a plain reader for `maven-metadata.xml`. DTDs
  and custom entities are not expanded, so a metadata file that relies on
  them is read without those values.
- **NeoForge's installer processors** (`installertools`, `jarsplitter`,
  `binarypatcher` and others) decide what they download and where. The
  launcher can only run them and check the output hashes the profile lists;
  it cannot route their network traffic through a mirror or report their
  progress.
- **`serde` untagged enums** are used for the argument and argument-value
  shapes in version JSON. An argument in an unexpected shape fails the whole
  file with a generic "did not match any variant" message instead of
  pointing at the bad entry.
- **`regex`** has no look-around or back-references. An `os.version`
  pattern that uses them fails to compile and its rule is treated as not
  matching.
- **`serde` cannot combine `flatten` with `deny_unknown_fields`.**
  Profiles keep fields they do not know (so a newer launcher's settings
  survive an older one), which means a misspelled field in a hand-edited
  profile file is silently kept as an unknown field instead of being
  reported.
- **`std::path::absolute`** (used for `--game-dir` and `--java` paths) does
  not resolve symlinks or `..` on Unix, so the stored path is the one
  typed, made absolute, not a canonical path.
- **`landlock` crate (0.4.8)**: its `restrict_self` allocates and builds a
  status report, which is not safe between `fork` and `exec` in a
  multithreaded launcher. The launcher builds the ruleset with the crate
  in the parent and the child calls the raw `landlock_restrict_self`
  system call. The crate knows Landlock up to ABI 10; the launcher asks
  for ABI 9 rights and takes what the kernel supports (best effort), so
  newer kernel features are not used until the crate is updated.
- **No Rust seccomp library is used.** The filter is a small hand-written
  BPF program in `ferrite-seccomp`, so it covers only the system calls
  listed there and the three architectures it knows.
- **`sandbox-exec` is deprecated by Apple** and its profile language is
  not documented. There is no public replacement for confining another
  program on macOS, so this part may stop working in a future macOS.
- **`std::process::Command` cannot start a process in an AppContainer.**
  The attribute list it needs (`spawn_with_attributes`) is unstable in
  Rust, so `ferrite-sandbox-windows` calls `CreateProcessW` itself, with
  its own command-line quoting and environment block, and streams output
  through its own pipes. Handles that other threads of the launcher make
  inheritable at the same moment could leak into unrelated child
  processes, as with any `CreateProcessW` caller.
- **`windows-sys`** exposes the raw Windows API only; access lists,
  security descriptors and the AppContainer profile calls are written by
  hand with `unsafe` code in `ferrite-sandbox-windows`.
- **The JVM ignores some of the private directory settings.** Libraries
  that pick their own cache location without reading `user.home` or
  `java.io.tmpdir` (for example some native-library loaders) fall back to
  paths that the sandbox does not allow and fail there.
- **CurseForge API key.** The CurseForge Core API answers only requests
  with a key that CurseForge issued to the application, and its terms do
  not let an open source project publish one. So CurseForge works only
  for users who bring their own key, and the key is taken from
  `--curseforge-api-key` or `FERRITE_CURSEFORGE_API_KEY` each time
  (nothing stores it).
- **CurseForge third-party downloads.** Mod authors on CurseForge can
  forbid downloads through other applications. The API then returns the
  file without a download URL, and the launcher stops with the mod's page
  so the user can download it on the website. It does not build CDN
  addresses itself, because that would bypass the author's choice.
- **CurseForge publishes SHA-1 and MD5 only**, and `ferrite-download`
  checks SHA-1. Modrinth also publishes SHA-512, which is not checked yet,
  so downloads are protected against corruption and simple tampering but
  rely on SHA-1 rather than a modern hash.
- **CurseForge search** has no relevance ordering for free text; results
  are sorted by popularity. A page holds at most 50 results and
  `index + pageSize` may not pass 10,000, so results past that cannot be
  reached. Only 500 files per mod are read when looking for a fitting one,
  which can miss old files of mods with very many uploads.
- **CurseForge dependencies name a mod, not a file**, so the newest
  fitting file of a dependency is taken. Modrinth dependencies can name an
  exact version, which is used when it fits the profile.
- **Modrinth search facets** match the loader by category and the version
  by the project's version list. A project can match a search but have
  no file for exactly that loader and version (for example when the
  categories are wrong); adding it then fails with "no version".
- **Modrinth rate limit** (300 requests per minute per IP address).
  Installing a mod with many dependencies or updating a large mod list
  makes one or more requests per mod, so a very large `update` can hit
  the limit and fail with HTTP 429. Looking up a mod id that a jar
  requires adds a few requests (slug, then search) per missing id.
- **Neither Modrinth nor CurseForge exposes what a jar declares.** Their
  APIs list a project's dependencies as the author entered them, which
  can miss what the jar's `fabric.mod.json` or `neoforge.mods.toml`
  requires, and they offer no way to read the jar's metadata without
  downloading the whole file. So the launcher downloads each new file
  before it can plan, and maps mod ids to projects by guessing (see
  Stage 1e).
- **The `toml` crate** reads `neoforge.mods.toml` strictly. A mods file
  that NeoForge's own (more lenient) parser accepts but `toml` refuses
  makes that jar's requirements unknown; the launcher prints a note
  naming the file and installs it without checking what it needs.
- **Modrinth asks for contact information in the User-Agent.** The
  launcher sends only `ferrite/<version>`, because the project has no
  public address yet and the user's details are never sent.
- **FancyModLoader can only drop a dependency or add a "load after".**
  There is no way to keep a NeoForge requirement and only widen its
  range, so an override always drops the requirement; the launcher writes
  the declared load order back. A `BEFORE` order can only be written as
  the other mod loading after this one, which FancyModLoader reports as an
  unknown target when the other mod is not installed, so load orders on
  missing mods are left out.
- **NeoForge warns about overrides for mods that are not installed.**
  FancyModLoader reports an override whose mod, or whose dependency, is
  unknown as a loading warning, which can show on the start-up screen.
  Dropping a requirement on a mod that is not installed (the usual reason
  for an override) therefore starts the game with that warning. The mods
  check says so for each such override.
- **FancyModLoader rewrites `fml.toml` on every start** (through
  NightConfig, replacing the file). Comments and layout that the launcher
  keeps with `toml_edit` may be changed by the game afterwards; the values
  stay.
- **Fabric Loader needs `version` as the first key** of
  `fabric_loader_dependencies.json` and rejects other root keys, so the
  launcher rewrites the file in that order (pretty-printed, keys sorted)
  instead of keeping its original layout.
- **Git history needs the `git` command.** It is run as a program, not
  linked as a library (no `git2` or `gix`), so the user's own git setup
  (identity, SSH keys, credential helpers, signing, hooks) applies, and a
  system without git gets a warning instead of a history. Commits made
  without a configured `user.name` / `user.email` are made as `Ferrite
  <ferrite@localhost>`. A configured setting that needs input (for example
  commit signing that asks for a passphrase) can hold up the launch while
  it waits, or make the commit fail with a warning.
- **NeoForge puts its boot libraries on the JVM module path by file
  path** (`-p ${library_directory}/...` in its version JSON) besides the
  classpath. A library override therefore also rewrites those paths, and
  leaving such a library out (`library remove`) stops the game before
  NeoForge starts; the launcher warns about that.
- **`rustls-platform-verifier`** (through `ureq`) trusts the operating
  system's certificate store. HTTPS through an intercepting proxy works only
  if its certificate is installed system-wide.
- **gpui 0.3 follows the newest stable Rust** and needs newer versions of
  shared dependencies (its `icu` 2.4 alone needs Rust 1.88). The UI is
  therefore a workspace of its own in `ui/`, with its own `Cargo.lock`
  and Rust 1.100, so the core crates and the command keep Rust 1.85.
- **gpui is before 1.0** and changes its API between releases.
  `gpui-component` 1.0.0 pins gpui 0.3.0 exactly, and both are pinned in
  `ui/Cargo.toml`, so an upgrade is a deliberate change.
- **gpui renders through wgpu**, which needs a Vulkan driver on Linux
  (Metal on macOS, DirectX on Windows). Without a GPU, Mesa's lavapipe
  works, slowly.
- **gpui's Linux build here has Wayland only.** Its X11 backend (and the
  xcb libraries it needs) is left out, and gpui stops with a panic when no
  compositor answers, so the program checks for Wayland first and exits
  with a message instead.
- **gpui's file chooser on Linux is the XDG desktop portal** (over
  D-Bus). A session without a portal (some window managers, containers)
  cannot open it.
- **gpui-component's title bar** hides its window buttons when the
  compositor draws server-side decorations (sway does), so on such
  compositors the window is closed and resized the compositor's way.

## License

MIT. See [LICENSE](LICENSE).
