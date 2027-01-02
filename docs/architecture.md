# Crate layout

Each crate has one job. Lower crates know nothing about higher ones, and only
the CLI and the UI are binaries. A crate with several parts keeps each in a
module of its own.

```text
front ends   ferrite-cli  ferrite-ui (ui/, its own workspace)
app          ferrite-app
facade       ferrite-launcher
pipelines    ferrite-install  ferrite-loaders  ferrite-accounts
             ferrite-mods  ferrite-packs  ferrite-sources  ferrite-modpack
             ferrite-templates  ferrite-server  ferrite-confine
             ferrite-migrate  ferrite-mod-project
features     ferrite-profile  ferrite-java  ferrite-process
             ferrite-launch-args  ferrite-multiplayer  ferrite-worlds
             ferrite-skin  ferrite-git  ferrite-jar  ferrite-tree  ferrite-notes
             ferrite-token-relay  ferrite-discord
transport    ferrite-net
data         ferrite-meta  ferrite-paths  ferrite-sandbox  ferrite-nbt
```

A crate only depends on crates in its own layer or below. The data crates do
no I/O, and everything networked talks through the `ferrite-net` `Transport`
trait, so all of it is tested without network access. An exception is
`ferrite_multiplayer::status`: a Minecraft server does not speak HTTP, so it
opens its own connections, and its tests ask servers on the same computer.

New code goes into a module of the crate whose subject it belongs to. It gets
a crate of its own only when it is a subject of its own, or when crates that
have nothing else in common need it:

- `ferrite-jar` is read by both the mods and the loaders, `ferrite-nbt` by
  both the worlds and the server list.
- `ferrite-notes` reads and writes `.ferrite/` for every crate that keeps
  something in a game or server directory.
- `ferrite-sandbox` holds the settings of a profile and the policy that follows from them;
  `ferrite-confine`, which enforces them with each system's own calls, is
  needed only to start the game.
- `ferrite-sources` needs both the mods and the packs, and neither needs it.
- `ferrite-discord` talks to a program of its own kind, the Discord app, and
  only the desktop window uses it (through `ferrite_app::presence`).
- `ferrite-templates` names mods, whose model needs `ferrite-profile`, so it
  cannot be a part of that one.

| Crate or module | Responsibility | Does I/O |
| --- | --- | --- |
| `ferrite-paths` | Directory layout (`versions/`, `libraries/`, `assets/`, `runtimes/`) | No |
| `ferrite-meta` | Serde models for the version manifest, version JSON and asset index; `inheritsFrom` merging | No |
| `ferrite_meta::rules` | OS / architecture / feature rule evaluation | No |
| `ferrite_meta::maven` | Maven coordinates and repository paths | No |
| `ferrite-net` | Blocking HTTP `Transport` trait, a `ureq` implementation and an in-memory one for tests | Network |
| `ferrite_net::download` | Parallel downloads with SHA-1 / size checks, retries, progress, cancellation | Network, disk |
| `ferrite_net::url` | Percent-encoding, path segments and query strings, so user input cannot change the shape of an API URL | No |
| `ferrite-java` | Find installed Java runtimes, read their version (and remember it until the Java changes), pick one | Disk, runs `java` |
| `ferrite_java::jre` | Download the Java runtime that Mojang publishes for a version, or for a Java version | Network, disk |
| `ferrite-accounts` | Store accounts in a JSON file and their tokens in the OS keychain | Disk, keychain |
| `ferrite_accounts::auth` | Offline sessions and the Microsoft / Xbox Live / Minecraft services sign-in chain | Network |
| `ferrite-launch-args` | Build JVM and game arguments from a version JSON | No |
| `ferrite-process` | Spawn the game (or let a sandbox backend spawn it) and stream its output as plain lines | Process |
| `ferrite_process::command` | Start other programs without a console window appearing on Windows; every program Ferrite starts goes through it (`clippy.toml` refuses `Command::new`) | Process |
| `ferrite_process::shell` | Run a command line that the user typed, in the shell of the system, line by line and with all that it starts ended when it is cancelled | Process |
| `ferrite_process::crash` | Read a crash report or the end of the log, tell whether two crashes have a cause in common, notice that a starting game has got to its title screen | No |
| `ferrite_process::log4j` | Turn the XML events of the game's log4j console into plain log lines | No |
| `ferrite-install` | Install pipeline: manifest, version, client and libraries, assets, natives | Network, disk |
| `ferrite_install::versions` | Fetch and cache the manifest and version JSON files; resolve inheritance chains | Network, disk |
| `ferrite_install::libraries` | Classpath, native archives and library download plan; native extraction | Disk |
| `ferrite_install::assets` | Asset index, object downloads, legacy `virtual` / `resources` copies | Network, disk |
| `ferrite_install::library_patch` | Apply library overrides to a version's libraries and to the JVM arguments that name library files (NeoForge's module path) | No |
| `ferrite-jar` | Read jar files from disk or memory: entries, size-limited reads, extraction, `Main-Class` from the manifest | Disk |
| `ferrite-loaders` | Loader pipeline: pick a version, get the installer or profile, install the base game first, fall back to what is installed when offline | Network, disk |
| `ferrite_loaders::fabric` | Fabric meta API: game and loader versions, profile JSON install | Network, disk |
| `ferrite_loaders::neoforge` | NeoForge version list, Minecraft version mapping, installer download | Network |
| `ferrite_loaders::maven_metadata` | Parse `maven-metadata.xml` (version lists) | No |
| `ferrite_loaders::install_profile` | Models for a Forge-format `install_profile.json`; token and data-value resolution | No |
| `ferrite_loaders::processors` | Run installer processors (`java -cp ... Main`) and check their outputs | Runs `java` |
| `ferrite_loaders::installer` | Install from a Forge-format installer jar: bundled libraries, downloads, processors, version JSON | Network, disk |
| `ferrite-profile` | Launch profile model: settings, validation, ids, partial edits | No |
| `ferrite_profile::folders` | Find a profile's game directory again after its folder was renamed, by the id in it, and tell it from its copies; say so when it is not certain which one it is | Disk |
| `ferrite_profile::groups` | Groups of the profile list: sort profiles into them, move, rename, dissolve | Disk |
| `ferrite_profile::order` | The user's own order of the profile list: put a profile beside another one, and where new ones and copies go | Disk |
| `ferrite_profile::play_time` | How long each profile was played: measure a game while it runs, record it, add the games up, with the time from another launcher | Disk |
| `ferrite_profile::store` | Store profiles as JSON files; selection, unique names, safe deletes | Disk |
| `ferrite_profile::icon` | Icons of profiles: the symbols and colors, and the folder of pictures (`profile-icons`) that profiles have as their icon | Disk (its folder) |
| `ferrite_profile::dep_override` | Dependency override model ("mod `a` ignores what it declares about `b`"), parsing and validation | No |
| `ferrite_profile::library_override` | Library override model ("use version `x` of `group:artifact`", a local jar, leave it out, add one), parsing and validation | No |
| `ferrite-templates` | Profile templates: a loader, mods and packs named by project (not file), settings for new profiles; validation and a JSON file store | Disk |
| `ferrite-sandbox` | What a profile keeps from its games (`settings`) and the policy for a launch: which paths, devices and sockets the game may use, its environment and extra JVM arguments | No |
| `ferrite_sandbox::network` | The rules for what the game may connect to, by protocol, name, port and path | No |
| `ferrite_sandbox::access` | What a game tried to reach, as the helper tells it and as it is kept | No |
| `ferrite-confine` | Pick the mechanism for the current OS, create the game's private directories, apply the sandbox to a launch | Disk |
| `ferrite_confine::seccomp` | Build and install a seccomp BPF filter that refuses sockets the policy does not allow and holds `connect` calls for the helper | Process (Linux) |
| `ferrite_confine::linux` | Turn a policy into a Landlock ruleset (plus the seccomp filter) that the child applies to itself | Process (Linux) |
| `ferrite_confine::linux::runner` | The helper that a sandboxed game runs under: the launcher's own program started again (`run_if_asked` in `main`), which starts the game, answers its `connect` calls and ends with it | Process (Linux) |
| `ferrite_confine::linux::{names, network}` | In the helper: look up names for the game and decide about each connection | Network (Linux) |
| `ferrite_confine::gate` | Read the start of a connection whose protocol, name or path matters, and pass it on or end it | Network (Linux, Windows) |
| `ferrite_confine::linux::{files, report}` | In the helper: tell the launcher what the game tried to open and to reach | Process (Linux) |
| `ferrite_confine::linux::bubblewrap` | Turn a policy into the options of `bwrap`, which gives the game a file system and process ids of its own, and try whether it works | Disk, process (Linux) |
| `ferrite_confine::linux::inside` | Confine a child and make it the game; with bubblewrap, the launcher's program started once more, as the first process inside | Process (Linux) |
| `ferrite_confine::macos` | Turn a policy into a Seatbelt profile and wrap the command in `sandbox-exec` | No |
| `ferrite_confine::windows` | Give an AppContainer access to the policy's paths and start the game in it with a job object | Disk, process (Windows) |
| `ferrite_confine::windows::java` | Load the agent in `crates/ferrite-confine/java` into the game's Java, so that it can use the game's files without looking at the folders above them and at the drive | Disk (Windows) |
| `ferrite_confine::windows::{doorway, rules}` | In the launcher: bring a sandboxed game to the launcher through a pipe, and keep a game's rules for the network in place while it runs, with the gate | Network, process (Windows) |
| `ferrite_confine::windows::{helper, wfp, divert, owners, stack}` | The network helper, a Windows service that an administrator installs: block addresses for a game's container, and hand its TCP connections to the launcher's gate through a TCP stack of its own | Network, disk (Windows) |
| `ferrite-token-relay` | Keep the account's access token out of the game: a stand-in for it, and a small HTTP server on this computer that puts the token into the game's own requests to Mojang | Network |
| `ferrite-discord` | Ferrite's own Rich Presence: the local connection of the Discord app (`discord-ipc-N`, a named pipe or a UNIX socket), and a thread that shows what is played, looks for Discord again when it is not running and takes the presence down when nothing is played | Process (local connection) |
| `ferrite-mods` | Mods of one game directory: plan with dependencies (from the services and from the jars), checksum-verified download, record, update, remove | Network, disk |
| `ferrite_mods::model` | Source-independent mod model: projects, versions, files, dependencies, the `ModProvider` trait, version choice, safe jar names and the installed-mods record | No |
| `ferrite_mods::version` | Compare mod version strings; Fabric version predicates | No |
| `ferrite_mods::maven` | Compare versions and match ranges the way Maven, and so NeoForge, does | No |
| `ferrite_mods::metadata` | Parse `fabric.mod.json`, `neoforge.mods.toml` / `mods.toml` and jar-in-jar lists: mod ids, versions, provided ids, every relation (required, recommended, optional, incompatible, discouraged) and the language loader | No |
| `ferrite_mods::jars` | Mods from jar files that the user has: what each is, which project published it, and a plan that copies them | Network, disk |
| `ferrite_mods::scan` | Read the mods inside a jar (following nested jars, with size and depth limits) and index a `mods` folder by the ids it provides | Disk |
| `ferrite_mods::check` | Check an indexed `mods` folder against the game (Minecraft, loader, FancyModLoader and Java versions): missing or out-of-range requirements, incompatible mods, wrong-loader and duplicate jars; dependency overrides are applied as the loader applies them | No |
| `ferrite_mods::culprit` | Decide with which mods to start the game next to find the ones behind a problem: starts that hold what their mods require, mods that cause it together, starts that tell nothing | No |
| `ferrite_mods::undo` | Keep the jars that the last update replaced, outside the game directory; plan going back (what was added, removed or changed by hand since), do it, and forward again | Disk |
| `ferrite-mod-project` | Mods that are built from a project of the user's: the projects of a profile and what each was built from (`<root>/mod-projects/`), whether git says that one changed, running its build, finding the jar that came out, and what is usual for Gradle and Maven | Process, disk |
| `ferrite_launcher::mod_projects` | Build a mod project and put its jar in the place of the one before, or in through a plan the first time; which projects are built before a start; no project where the game could write to it | Process, network, disk |
| `ferrite_launcher::mod_update` | Updating some mods and not the others: which others have to be updated along unless the user keeps them as they are, and what the mods check would find then | Network, disk |
| `ferrite_modpack::installed` | The packs of a directory: add one, switch it off and on, take it out, put another version of it in place (compare what the old version brought, what the new one brings and what is there), and undo that | Network, disk |
| `ferrite_launcher::mod_fix` | What may settle a finding of the mods check (`fixes`), and the plan for it: the newest version of a mod whose jar takes the finding away and breaks nothing else, a missing mod, a file downloaded again | Network, disk |
| `ferrite_launcher::mod_undo` | What to know before going back: the worlds opened since, and what the mods check would find then | Disk |
| `ferrite_process::crash` | Read what a crash left, a crash report, a log or the file Java writes: the mods it names, the kind of error, whose code was running, whether two crashes have a cause in common | No |
| `ferrite_launcher::crash_cause` | Explain a crash: look up its names and classes in the installed jars, add what the mods check finds, tell what the record says from guesses, and what to try | Disk |
| `ferrite_mods::overrides` | Write dependency overrides into Fabric's `config/fabric_loader_dependencies.json` and NeoForge's `config/fml.toml`, keep entries written by hand, remove what no longer applies, refuse symbolic links | Disk |
| `ferrite_mods::switch` | Switch mods off and on by the name of their file, and what needs what | Disk |
| `ferrite-packs` | Resource packs and shaders of one game directory: search, plan, checksum-verified download, record, update, remove; copy a local `.zip` in with a look at its contents; list files added by hand | Network, disk |
| `ferrite_packs::model` | Resource pack and shader pack model: the two kinds and their folders, which versions fit (Minecraft version, shader format), the `PackProvider` trait, safe `.zip` names and the installed-packs record | No |
| `ferrite_packs::options` | Switch resource packs on and off in `options.txt` and pick the shader pack in Iris's or Oculus's settings file, keeping every other line | Disk |
| `ferrite-modpack` | Format-independent modpack model: pack details and loader, the files a pack installs, safe paths inside the game directory, the hosts a pack may download from, the record of an imported pack | No |
| `ferrite_modpack::mrpack` | Parse `modrinth.index.json` of a Modrinth `.mrpack` | No |
| `ferrite_modpack::cfpack` | Parse `manifest.json` of a CurseForge modpack zip | No |
| `ferrite_modpack::import` | Import a pack into an empty game directory: open the zip, look up its files, download them with checksums, copy the overrides (with size limits), write the installed-mods, installed-packs and pack records, put hand-downloaded files in place, once or while they arrive (`Downloads`) | Network, disk |
| `ferrite_modpack::installed` | The packs of a directory as items: which mods each has, whether it is on, switching it off and on, adding one beside what is there, removing it | Network, disk |
| `ferrite_modpack::mod_list` | Mod lists: write a game directory's mods as a Modrinth `.mrpack` or CurseForge zip that names where each mod comes from (no jar files), and plan adding such a list to a profile with version and dependency checks | Network, disk |
| `ferrite-skin` | Skins and capes: read skin and cape pictures as the game does (old 64 x 32 skins, opaque base layer), the default skin the game picks for a UUID, a software renderer of the player model for previews, and the Minecraft services calls that read and change a Microsoft account's skin and cape | Network |
| `ferrite-server` | The dedicated server of a profile: server files for vanilla (Mojang's server jar), Fabric (its server libraries) and NeoForge (its installer with `--installServer`), the record of the install, which profile mods the server shares (what Modrinth or a Fabric jar says about servers, then what the user left out or kept) and copying them into the server's `mods` folder, `eula.txt`, `server.properties`, the start command | Disk, process |
| `ferrite-nbt` | NBT, the game's data format: a file read into a tree and written back byte for byte | No |
| `ferrite-worlds` | The singleplayer worlds of a game directory, read from `saves`: folder, name in the game, version, last played, icon; finds one by folder or name; whether one is open | Disk |
| `ferrite_worlds::new` | Find the worlds in a zip file or a folder and copy them into `saves` as new ones, never over one that is there | Disk |
| `ferrite-tree` | The files in a zip or a folder, looked at the same way: listed, read, copied out or zipped, with names that lead elsewhere and links refused and no file longer than the zip says | Disk |
| `ferrite_launcher::files` | What files are that a user has (mod, resource pack, shader pack, world, data pack, modpack), told by their contents; what is up with each in a profile and where it can go; put them there | Disk |
| `ferrite-migrate` | Moving from other launchers | Disk |
| `ferrite_migrate::launchers` | Find the official launcher, Prism Launcher, MultiMC, CurseForge, the Modrinth App, ATLauncher, GDLauncher and Pandora Launcher, and read what their instances are made of, without accounts | Disk |
| `ferrite_migrate::survey` | What is in an instance's game directory by part, and what is not taken over, each with the reason; links | Disk |
| `ferrite_migrate::copy` | Copy it into a folder beside the profiles' with checksums; files that change meanwhile, the space on the disk, what an ended Ferrite left | Disk |
| `ferrite_migrate::sqlite` | Read tables of an SQLite database and its write-ahead log without writing anything, which SQLite itself does | Disk |
| `ferrite_launcher::migrate` | Make a profile of an instance: loader, version, settings, the records of its mods; ask Modrinth and CurseForge about the rest | Network, disk |
| `ferrite_launcher::migrate::pandora` | Take the modpacks of Pandora Launcher apart, which are one file there, and record which mods belong to them | Disk |
| `ferrite-sources` | The services that offer mods, resource packs, shaders and modpacks, behind the `ModProvider` and `PackProvider` traits | Network |
| `ferrite_sources::modrinth` | Modrinth API v2: search, project, versions filtered by loader and Minecraft version (mods, resource packs, shaders); modpacks and their versions, versions by file hash, projects by id | Network |
| `ferrite_sources::curseforge` | CurseForge Core API (with an API key): search, mod, files filtered by loader and Minecraft version (mods, resource packs, shaders); modpacks and their files, files and projects (with their class) by id | Network |
| `ferrite_sources::details` | What a project's page tells about it (`ProjectDetails`): description, links, license, versions, pictures; which addresses in a description may be opened, which pictures load without asking, and which descriptions are nested too deeply to lay out | None; `modrinth` and `curseforge` look them up |
| `ferrite-multiplayer` | The multiplayer servers a player can join: address, list, status | Network, disk |
| `ferrite_multiplayer::address` | Addresses of multiplayer servers as the game reads them; refuses what could be taken for a command-line option | No |
| `ferrite_multiplayer::list` | The game's list of servers to join, `servers.dat`: read, add, edit, move and remove entries, keeping icons, Direct Connect entries and unknown values; refuses damaged files, symbolic links and files changed meanwhile | Disk |
| `ferrite_multiplayer::status` | Ask a multiplayer server what the game's list shows: message, icon, players, version, ping. Follows the DNS entry (SRV), falls back to the request of versions before 1.7, limits the size and time of an answer and cleans its text | Network |
| `ferrite-notes` | The folder `.ferrite/` of a game or server directory, where everything is that Ferrite keeps there for itself: read a file, replace it in one step, never through a link | Disk |
| `ferrite-git` | Git history of a game directory through the `git` command, with the git directory kept outside it: create, commit when something changed, remotes, push, list commits, put files back as they were in one | Disk, process, network |
| `ferrite_git::contents` | The files of a repository of the user's as git would commit them now, as one id, without touching its index, its objects or its branches | Disk, process |
| `ferrite-launcher` | Ties everything together for front ends and reports `LaunchEvent`s | All |
| `ferrite-app` | What both front ends share: settings of the app, background jobs with cancellation and per-profile locks, progress folding, errors turned into a title, causes and a hint, and flows (sign-in, play, profile saving, mods, packs, modpack import, moving from other launchers, git history, skin and cape, the search for the mods behind a problem, undoing an update of mods) | All |
| `ferrite-cli` | The `ferrite` command line tool | All |
| `ferrite-ui` | The desktop window, built with gpui and gpui-component; views and view state only | All |
