# Crate layout

Each crate has one job. Lower crates know nothing about higher ones, and only
the CLI and the UI are binaries. A crate with several parts keeps each in a
module of its own.

```text
front ends   ferrite-cli  ferrite-ui (ui/, its own workspace)
app          ferrite-app
facade       ferrite-launcher
pipelines    ferrite-install  ferrite-jre  ferrite-accounts  ferrite-loaders
             ferrite-loader-installer  ferrite-profiles  ferrite-confine
             ferrite-mods  ferrite-loader-overrides  ferrite-modpack-import
             ferrite-mod-list  ferrite-server
features     ferrite-versions  ferrite-libraries  ferrite-assets
             ferrite-java  ferrite-auth  ferrite-launch-args  ferrite-process
             ferrite-fabric  ferrite-neoforge  ferrite-processors
             ferrite-jar  ferrite-sandbox-linux  ferrite-sandbox-macos
             ferrite-sandbox-windows  ferrite-seccomp  ferrite-modrinth
             ferrite-curseforge  ferrite-mod-scan  ferrite-mod-check
             ferrite-library-patch  ferrite-mrpack  ferrite-cfpack
             ferrite-skin  ferrite-server-list  ferrite-worlds
             ferrite-server-status
transport    ferrite-net
data         ferrite-meta  ferrite-maven  ferrite-rules  ferrite-paths
             ferrite-maven-metadata  ferrite-install-profile  ferrite-profile
             ferrite-templates  ferrite-sandbox  ferrite-mod
             ferrite-mod-version  ferrite-mod-metadata  ferrite-dep-override
             ferrite-library-override  ferrite-modpack
             ferrite-server-address  ferrite-nbt  ferrite-log4j
system       ferrite-command
```

A crate only depends on crates in its own layer or below. The data crates do
no I/O, and every networked crate talks through the `ferrite-net` `Transport` trait, so
all of them are tested without network access. The exception is
`ferrite-server-status`: a Minecraft server does not speak HTTP, so it opens
its own connections, and its tests ask servers on the same computer.

| Crate or module | Responsibility | Does I/O |
| --- | --- | --- |
| `ferrite-paths` | Directory layout (`versions/`, `libraries/`, `assets/`, `runtimes/`) | No |
| `ferrite-rules` | OS / architecture / feature rule evaluation | No |
| `ferrite-maven` | Maven coordinates and repository paths | No |
| `ferrite-meta` | Serde models for the version manifest, version JSON and asset index; `inheritsFrom` merging | No |
| `ferrite-net` | Blocking HTTP `Transport` trait, a `ureq` implementation and an in-memory one for tests | Network |
| `ferrite_net::download` | Parallel downloads with SHA-1 / size checks, retries, progress, cancellation | Network, disk |
| `ferrite_net::url` | Percent-encoding, path segments and query strings, so user input cannot change the shape of an API URL | No |
| `ferrite-versions` | Fetch and cache the manifest and version JSON files; resolve inheritance chains | Network, disk |
| `ferrite-libraries` | Classpath, native archives and library download plan; native extraction | Disk |
| `ferrite-assets` | Asset index, object downloads, legacy `virtual` / `resources` copies | Network, disk |
| `ferrite-command` | Start other programs without a console window appearing on Windows; every program Ferrite starts goes through it (`clippy.toml` refuses `Command::new`) | Process |
| `ferrite-java` | Find installed Java runtimes, read their version (and remember it until the Java changes), pick one | Disk, runs `java` |
| `ferrite-jre` | Download the Java runtime that Mojang publishes for a version, or for a Java version | Network, disk |
| `ferrite-auth` | Offline sessions and the Microsoft / Xbox Live / Minecraft services sign-in chain | Network |
| `ferrite-accounts` | Store accounts in a JSON file and their tokens in the OS keychain | Disk, keychain |
| `ferrite-launch-args` | Build JVM and game arguments from a version JSON | No |
| `ferrite-log4j` | Turn the XML events of the game's log4j console into plain log lines | No |
| `ferrite-process` | Spawn the game (or let a sandbox backend spawn it) and stream its output as plain lines | Process |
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
| `ferrite-nbt` | NBT, the game's data format: a file read into a tree and written back byte for byte | No |
| `ferrite-server-address` | Addresses of multiplayer servers as the game reads them; refuses what could be taken for a command-line option | No |
| `ferrite-server-list` | The game's list of servers to join, `servers.dat`: read, add, edit, move and remove entries, keeping icons, Direct Connect entries and unknown values; refuses damaged files, symbolic links and files changed meanwhile | Disk |
| `ferrite-server-status` | Ask a multiplayer server what the game's list shows: message, icon, players, version, ping. Follows the DNS entry (SRV), falls back to the request of versions before 1.7, limits the size and time of an answer and cleans its text | Network |
| `ferrite-worlds` | The singleplayer worlds of a game directory, read from `saves`: folder, name in the game, version, last played, icon; finds one by folder or name | Disk |
| `ferrite-git` | Git history of a game directory through the `git` command, with the git directory kept outside it: create, commit when something changed, remotes, push | Disk, process, network |
| `ferrite-launcher` | Ties everything together for front ends and reports `LaunchEvent`s | All |
| `ferrite-app` | What both front ends share: settings of the app, background jobs with cancellation and per-profile locks, progress folding, errors turned into a title, causes and a hint, and flows (sign-in, play, profile saving, mods, packs, modpack import, git history, skin and cape) | All |
| `ferrite-cli` | The `ferrite` command line tool | All |
| `ferrite-ui` | The desktop window, built with gpui and gpui-component; views and view state only | All |
