# Limitations

What has and has not been tested, and what Ferrite does not do, stage by
stage.

Ferrite was built in stages. **Stage 1** contains no UI: it covers everything
from reading Mojang's metadata to starting the game, and you drive it from
the `ferrite` command line tool. **Stage 2** adds the desktop window
(`ferrite-ui`, see [Desktop app](desktop-app.md)) on top of the same crates;
both front ends share one data directory and behave the same.

| Stage | Scope | State |
| --- | --- | --- |
| 1 | Core crates and a CLI: install a version, pick Java, sign in, launch | Done |
| 1b | Mod loaders: Fabric and NeoForge | Done |
| 1c | Launch profiles: named, saved launch settings | Done |
| 1d | Game sandbox: confine the started game to its files, optionally offline | Done; graphics and sound unverified on Windows and macOS |
| 1e | Mods: search Modrinth and CurseForge, add, update and remove mods of a profile | Done, unverified against the real services |
| 1f | Mods check: every jar's required mods, versions and incompatibilities, on demand and before each launch | Done |
| 1g | Dependency overrides: make the loader ignore what a mod declares about another mod, without changing its jar | Done; real loaders read the files, games not started with them |
| 1h | Git history: keep a profile's whole game directory in git, committed before each launch and after the game exits, optionally pushed | Done (Linux, with the git command) |
| 1i | Changing what a profile runs: Minecraft and loader versions (checked before saving), the Java version, and the version's libraries (another version, a local jar, left out, added) | Done |
| 1j | Modpacks: import a Modrinth `.mrpack` or a CurseForge modpack (from a file or by name) as a new profile | Done; Modrinth packs tried for real (Fabric and NeoForge games started), CurseForge only against a fake API |
| 1k | Resource packs and shaders: search Modrinth and CurseForge, add (or copy a local `.zip`), switch on, update and remove per profile; Iris added for shaders | Done; Modrinth tried for real (pack and shader loaded in a started game), CurseForge only against a fake API |
| 1p | Profile templates: a mod loader, mods, packs and settings saved apart from any Minecraft version; a new profile from a template gets the versions that fit its Minecraft version | Done; against a fake Modrinth only |
| 1q | Profile servers: a dedicated server per profile (vanilla, Fabric, NeoForge) that shares the profile's mods that work on a server, with mods left out or added for the server alone; console, EULA, server.properties | Done; real servers installed and started up to their EULA stop, a full run only against a fake server |
| 1r | Servers to join: the game's own server list edited from outside the game, and starting the game straight into a server | Done; the arguments and the file format checked against Mojang's data and client files, no real server joined |
| 1s | Worlds to open: the worlds of a game directory listed, and starting the game straight into one of them (from 1.20) | Done; the argument and what the game makes of it checked against Mojang's data and client files, no world opened in the real game |
| 1t | Problem mods: starting the game with parts of the mods, in a copy of the game directory, until the ones behind a problem are found | Done; what a crash and a finished start look like checked against the real game, no whole search done with it |
| 1u | Crashes explained: the mod behind a crash and what to try, from the crash report, the log and the installed jars | Done; checked with the real game and 19 crashes made on purpose, not with crashes in a world |
| 1x | Going back in a git history: a list of the commits with what each changed, and mods, packs, settings or single worlds put back as they were in one | Done (Linux, with the git command) |
| 1y | Long logs: every line of a game's or a server's log can be read, selected, copied and searched in the desktop app, and what does not fit in memory is on the disk while Ferrite runs; the logs of earlier games opened in the same place | Done (Linux) |
| 1ab | Modpacks as one item of a profile, its server or a template: searched, added, switched off as a whole and removed; every mod can be switched off | Done; tried with one real Modrinth pack, CurseForge only against the fake API |
| 1ac | A default for the memory of all profiles, and an amount that fits the computer | Done (Linux) |
| 1ad | Mods from a project: a profile builds a mod from its source, by itself before a start when git shows a change | Done (Linux); tried with a real Fabric project and Gradle |
| 2 | gpui desktop UI on top of `ferrite-launcher`: profiles, play and console, accounts, mods, resource packs and shaders, modpack import, sandbox, libraries and git history | Done on Linux (Wayland, tried under sway); on Windows and macOS the window opened |

## Stage 1: core crates and CLI

What was verified and what was not:

- The whole launch path was verified end to end against the local fake
  mirror described in [Testing](testing.md), on Linux x86_64.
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
- Every release from 1.12.2 to 1.18.2 and 1.19.2, 1.20.1 and 1.21.1
  reached the title screen under Xvfb (December 2026, Linux x86_64, demo
  mode), and so did Fabric for 1.14.4, 1.16.5, 1.18.2 and 1.21.1 and
  NeoForge for 1.20.4 and 1.21.1. The Windows files of 1.13, 1.16.5 and
  1.18.2 did under Wine; Windows itself was not tried. For macOS only the
  file lists were checked.
- **Minecraft 1.18.2 and older does not start on Macs with Apple silicon.**
  Its LWJGL exists for Intel only, and Mojang publishes none of the Java
  runtimes these versions ask for (`jre-legacy`, `java-runtime-alpha` and
  `-beta`) for these Macs. This was read in the files; an Intel Java under
  Rosetta, given with `--java`, was not tried.
- Real responses send downloads to `piston-meta.mojang.com`,
  `piston-data.mojang.com`, `libraries.minecraft.net` and
  `resources.download.minecraft.net`. The game itself then contacts
  `api.minecraftservices.com`, `sessionserver.mojang.com` and
  `pc.realms.minecraft.net`; offline it logs errors for them and carries on.
- The Microsoft sign-in chain is covered by tests against recorded-shape
  responses, and one real account has signed in through the live Microsoft,
  Xbox Live and Minecraft services (December 2026, with the client id that
  is now built in). Renewing a real account's token later, and the errors
  the live services give (an account without the game, a child account),
  were not seen.
- Windows and macOS code paths (path layout, `javaw.exe`,
  `-XstartOnFirstThread`, classpath separator) are written, but no game was
  started on either. The unit tests pass on both.

Functional limits:

- **Sign-in depends on Mojang's approval.** Mojang only lets applications
  it has approved call the Minecraft services API. Ferrite's client id is
  approved and built in; if Mojang withdrew that, nobody could sign in with
  it, and new players could not start the game, offline or not. An approved
  id of your own can be used instead (see
  [Accounts and sign-in](accounts.md#signing-in)).
- **Offline mode** works for singleplayer and offline-mode servers only,
  and only for owners (see
  [Accounts and sign-in](accounts.md#offline-play)).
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
  Windows the token store compiles, but storing a token was not tried.
- **Keychain entries are shared between data directories.** They are named
  by the account's UUID only, so two data directories (`--root`) signed in
  to the same account use the same tokens, and removing the account in one
  of them signs the other out too.
- Without a sandbox, the game receives the Minecraft access token on its
  command line (`--accessToken`), as with every launcher, so other programs
  of the same user can see it while the game runs. The refresh token never
  reaches the game. What a sandboxed game gets is under stage 1d.
- **Java selection:** an exact major version match is preferred. For
  versions that need Java 16 or newer, a newer Java is accepted; versions
  that need Java 8 only accept Java 8. If nothing fits, the Java runtime
  published by Mojang is downloaded. Mojang does not publish runtimes for
  every platform (for example Linux on ARM), so there you must install Java
  yourself or pass `--java`.
- **Remembered Java versions** (`<root>/cache/java.json`) leave out Javas
  that did not start, and programs that start a Java kept elsewhere (such
  as Oracle's `javapath\java.exe`); those are run at every launch that
  looks for a system Java. A Java counts as changed when its `release` file
  or the size or time of its executable or largest files did.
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
- **Quick Play:** `--world` (from 1.20, see stage 1s) and `--server` (from
  1.6, see stage 1r) are supported; the Quick Play log file (`quickPlayPath`) is not.
- **Very old versions** (before 1.6, which use `map_to_resources`) are
  handled by the code but untested, and they may try to reach skin and
  sound servers that no longer exist.
- The CLI has no cancel command; stopping it with Ctrl+C stops downloads
  but may leave `*.ferrite-part` files behind (they are replaced on the next
  run).
- **The game's log is shown as in `logs/latest.log`.** Vanilla and Fabric
  write their console log as log4j XML events, because of the logging
  configuration that Mojang publishes for each version. Ferrite keeps that
  configuration (its filters also guard older versions against the
  Log4Shell hole) and turns each event into plain lines, in the desktop app
  and the CLI. Other lines, such as those of NeoForge, are shown as they
  come. Recent versions replace control characters in the XML, such as
  those of terminal colors, with `�`.
- **Progress totals count only what is missing**, so a second install shows
  small totals such as `0.0/113.1 MiB` for files already present.

## Stage 1b: mod loaders

What was verified and what was not:

- Fabric and NeoForge installs and launches were verified end to end
  against the local fakes described under [Testing](testing.md), on Linux x86_64.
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

## Stage 1c: launch profiles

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
  only a profile's own directory in `instances`; shared and custom
  directories are never deleted. A kept directory is not reused: a new
  profile with the same name gets a new id (`<name>-2`).
- **Renamed game folders** are found again in the same parent folder only.
  A folder moved elsewhere, and one that was renamed before this version
  of Ferrite had read the profile once and written its id into it, are
  asked about instead. So are copies when the folder itself cannot be told
  from them, for example on a file system that gives folders no lasting
  number (FAT, some network drives). The shared game directory, the server folders in `servers` and
  the files in `profiles` must keep their names. A folder renamed while
  the game runs from it (Linux and macOS allow that) may get a second one
  beside it from the game; Ferrite then asks which one to use.
- **Renaming was tried on Linux** (ext4) in the window and the command.
  The code for Windows was compiled, but not run, and macOS was not
  tried; neither was a launch of the game after a rename.
- **Copying copies settings only**, not saves, mods or options.
- **Ids are ASCII.** The id is made from the ASCII letters and digits of
  the name; a name without any (for example a Japanese name) gets the id
  `profile`, `profile-2`, and so on. Names themselves can use any script.
- **Custom game directories must be absolute paths.** The CLI turns a
  relative path into an absolute one when it is given.
- **Worlds are only added and opened** (stage 1s), and there are no icons and no
  export. Mods are handled by stage 1e, other launchers by stage 1z.
- **Last played is stored as Unix seconds** and shown as such by the CLI.
- A profile names its account by id or name; the account itself still
  lives in `accounts.json`, and a profile that names a removed account
  fails at launch until it is edited (`--account default`).
- Broken profile files are reported and skipped by `list`, never rewritten
  or deleted.
- **Groups are one level deep**, and a profile is in one at
  most. An empty group cannot be kept, and `modpack import` has no option
  for a group: put the profile into one afterwards.
- **An order is given with the mouse** in the window; without one, with
  `ferrite profile order` and `ferrite profile group move`.
- **Nothing can be dragged out of the window**, like a mod into a file
  manager: that could move the file away without a question. A modpack
  cannot be copied to another profile by dragging, as it is not one file.
- **A group name that cannot be used** (edited by hand, or written by a
  newer launcher) counts as no group and is lost at the next change of the
  profile.

## Stage 1d: game sandbox

A profile says on its own of each of three things whether the game gets it:
the user's files and other programs, the network (allowed, following rules, or
blocked), and the account's token. New profiles keep the files and the token
from the game on Linux only, where the computer can enforce it. On Windows and
macOS everything is open until 3D graphics and sound in the sandbox have been
tried on real machines. Until December 31, 2026 there were three levels
instead; profiles that had one keep the same protection
([usage](usage.md)). What was tried with the level `filesystem` is below called
"with the files kept", and with `strict` "with a blocked network" too.

**What each choice for the network means on each system:**

| | Allowed | Follows rules | Blocked |
| --- | --- | --- | --- |
| Linux | connects directly; while the files are kept, the helper starts each connection for the game (below) | the helper answers each connection; needs Landlock and seccomp | no IP sockets at all (seccomp) |
| Windows | nothing of Ferrite's is in between: no filter, no WinDivert, no gate | needs the setting "Network rules on Windows" | with the files kept, a container without network; with open files, filters that need that setting |
| macOS | nothing is in between | not possible; the game does not start | Seatbelt |

- **What an allowed network costs** (Linux, December 2026, a build without
  optimizations, against a server on the same computer): with open files
  nothing. While the files are kept, the helper starts each connection, which
  took 0.4 ms instead of 0.02, and looks up names, which took 1.8 ms instead of
  0.6. What is sent over a connection after that does not pass the helper: a
  round trip took the same 0.03 ms in every setting.
- **Open files make the rest weaker.** The game then runs as the user, like any
  program: a mod made for it can write other settings into the profile's file,
  have the browser or another program connect, or read the saved token. The
  Sandbox tab says so where it applies. The network limits hold for the game
  and for everything that it starts itself.
- **Open files with a limited network on Windows** (December 2026): the game
  starts with a *restricted token* that carries a mark of its own, and the
  filters are about every process with that mark, which its child processes
  inherit. Windows' own TLS (Schannel, which `curl.exe` uses) does not work in
  such a process; Java brings its own and is not affected. A link that such a
  game opens starts a browser with the mark too, unless it runs already, so its
  network is limited in the same way. Connections within this computer stay
  open when the network is blocked. After an update from an older Ferrite,
  turn "Network rules on Windows" off and on once: the older service does not
  know such games, and they do not start.
- **Changing the network while a game runs.** What applies when depends on what
  is around the game since its start, and the Sandbox tab says it:

  | From, to | Linux | Windows | macOS |
  | --- | --- | --- | --- |
  | Rules to allowed | at once | at once, but the connections still pass through Ferrite until the next start | |
  | Rules to blocked | new connections | at once | |
  | Allowed to anything | new connections while the files are kept (not UDP), else from the next start | next start | next start |
  | Blocked to anything | next start | next start | next start |

  The files and the token count from the next start.
- **A game with rules on Windows slows the network of others a little**: while
  it runs, WinDivert hands the start of every program's connections to the
  service. This is so even for a game whose own network is allowed.

What was verified and what was not:

- Verified on Linux x86_64 (kernel 6.18, Landlock ABI 7) with the fake
  game: files outside the allowed paths cannot be read or written, the
  shared `libraries` directory is read-only, the environment is cleaned,
  and a blocked network blocks TCP while an allowed one allows it.
- **Verified with the real game in one setup only**: NeoForge 21.1.268
  for Minecraft 1.21.1 with JEI and Sodium reached the title screen in
  both `filesystem` and `strict` on Linux x86_64, under Xvfb with Mesa's
  software renderer (llvmpipe) and no sound device. Without a network the
  game's own calls to Mojang's services failed as expected. A small
  LWJGL program (December 2026) opened an OpenGL window on X11 and on
  Wayland and played to a PulseAudio server with and without a network, in software
  too. Real GPU drivers, PipeWire and other mods were not tried.
  If something fails, a missing path in the policy is the likely cause.
- Verified on macOS 26 and 15 (GitHub's Macs, Apple silicon, December 2026):
  Java 21 starts and opens an LWJGL window without 3D with the files kept, and
  connections and name lookups work. What the list for macOS
  below says is refused was tried and refused, most of it by a test that
  runs in the CI. **3D graphics, sound and controllers are unverified**: these
  Macs have none that would work, sandbox or not.
- Verified on Windows Server 2025 (GitHub's runner, December 2026): Java 21
  and an LWJGL window start in the AppContainer, with and without a network; connections
  and name lookups work with one. A program in it could not read or
  write the user's other files, read Credential Manager (where the account
  tokens are), end other programs, make links or junctions, or change the
  registry's list of programs that start with Windows. A test does most of
  that on every run of the CI. **3D graphics, sound and controllers in the
  AppContainer are unverified**: the runner has no graphics card and no
  sound device.
- What the game may connect to is checked by a test that tries to get out:
  by path, by links, by relative paths, by abstract names, while another
  thread changes the address, and from a process whose parent has ended.
  `tests/e2e/run.sh` has the fake game ask a real GNOME Keyring for the
  account's token over the session bus; it gets it with open files
  and not when they are kept. Before December 28, 2026 it got it
  there too.
- The test for Linux runs twice where `bwrap` works, with it and without,
  and also looks for files and programs that should not be visible. The
  LWJGL program, a crash of Java, Ctrl+C and "Force quit" were tried both
  ways too, with bubblewrap 0.9. **Real GPUs (NVIDIA's driver above all),
  controllers, PipeWire and the real game were not tried with bubblewrap.**
- The Landlock rules for UNIX sockets (ABI 9, Linux 7.1) and the rules for
  older kernels (ABI 1 to 6) were not run; only ABI 7 was available.

- **Folders of yours for the game** (December 2026) were tried on Linux with
  the fake game, with bubblewrap and without: read with and without a network, written
  only when chosen so. On macOS and Windows they go through the same rules
  as the game directory, but were not tried. **On Windows a folder keeps the
  permission entry for the profile's container after it is taken off the
  list**, like every folder the sandbox opens there, so the game can still
  use it; remove the entry in the folder's Security settings if that
  matters.

- **Rules for the network** on Linux are followed by the sandbox's
  helper, which looks up the names for the game and sees every connection
  before it is made:
  - A rule about a name is checked with the name that the game asked for and,
    in web connections, with the one that the connection gives. A mod that
    brings its own way to look up names (DNS over HTTPS) connects to a bare
    address, for which only rules about addresses and the choice "without a
    rule" count.
  - Where a rule is about a protocol or a path, the helper reads the start of
    the connection first. A protocol in which the server speaks first is let
    through three seconds late then, and a server that is not there looks
    like one that hangs up.
  - **A path of an `https` site can only be seen by opening the encryption.**
    The helper does that on this computer, only for the hosts of such rules,
    with a certificate that is made for one start of the game and that only
    this game's Java trusts; it checks the certificate of the real site
    itself. A mod that brings its own list of whom to trust cannot reach
    such a site at all.
  - With `--sandbox-https-paths off` there is no such certificate and nothing
    is opened; sites with rules about paths are then blocked as a whole
    unless all of them allow it. A game that was started before has the
    certificate in its list of whom to trust until it ends, but the helper no
    longer uses it. The part of Ferrite that keeps the account's token is
    something else: what the game asks Mojang with the token goes to Ferrite
    on this computer without encryption, with or without this setting, and
    Ferrite asks Mojang over `https`. It needs no certificate for that.
  - Such connections, and all `http` ones that a rule about a path concerns,
    carry one request each. WebSockets do not work there.
  - UDP is refused when everything without a rule is blocked. Otherwise it is
    allowed and does not show in the log unless the program connects its
    socket first.
  - It needs the helper; where `ferrite sandbox` says that it cannot be used,
    a profile whose network follows rules does not start.
- **Rules for the network on Windows** (December 2026) need the setting
  "Network rules on Windows", which installs a Windows service (`Ferrite
  sandbox network`, under `Program Files\Ferrite\Sandbox network`) and, with
  it, WinDivert 2.2.2 (a signed driver, LGPLv3 or GPLv2, which Ferrite ships
  next to its programs; the service copies it after checking that the files
  are those). Windows asks for an administrator's permission when the setting
  is turned on or off, and at no other time. Some antivirus programs warn of
  WinDivert. The service takes requests only from the user who turned it on,
  and only for Ferrite's own containers:
  - Filters of the Windows Filtering Platform are in place for the game before
    it starts, and go when it has ended. They decide UDP, by address. They
    change at once when the rules or the addresses of a name do, so that the
    connections that are open stay open.
  - The game's TCP connections go into a TCP stack of the service's own
    (smoltcp), as in mitmproxy: the stack answers in the server's place and
    hands each connection to the gate in Ferrite, the same as on Linux, which
    reads the name and the path in it and makes the real connection. No port
    is opened to the network and the firewall is not changed. In the test, a
    connection through the stack carried 22 MB a second (a build without
    optimizations). Small packets are passed on at once.
  - Windows looks up names for the game in a service of its own, which
    Ferrite cannot watch, so the names come from the connection (TLS and
    HTTP) or from Ferrite's own look-ups of the names in the rules, every
    minute. The addresses that a name had since the game started all count for
    it, the last 100 of them. A connection of another protocol to an address
    that no rule names is decided by the address alone, after the names were
    looked up again. The look-ups themselves are not blocked,
    so a mod could still tell somebody something in the names it asks for.
  - Whose a connection is, the service asks Windows while it holds back the
    first packet. While a game with rules runs, it does so for the
    connections of every program, and puts the others' back. One for which
    Windows gives no program is not let through.
  - A path of an `https` site is seen as on Linux, with a certificate that
    only this game's Java trusts, and `--sandbox-https-paths off` counts here
    too. What asks Windows itself for an `https` site, and not Java, does not
    trust that certificate and cannot reach such a site.
  - When the stack stops while a game runs, the game's connections are
    blocked. When the service stops, Windows takes the filters away, and
    Ferrite ends the game; without Ferrite the game would go on without
    rules. Only an administrator can stop the service.
  - The service is a copy of the Ferrite that installed it. After an update
    of Ferrite it stays the older one until the setting is turned off and on.
  - Without WinDivert's files, the filters alone follow the rules, by
    address: when everything without a rule is blocked, the game's Java gets
    a hosts file with only the allowed names; rules about all names below one
    and about paths cannot be followed then (such a profile does not start),
    and nothing is told.
  - The log has the game's TCP connections as the gate tells them, and its
    UDP ones by address. The events of the Windows Filtering Platform itself
    did not come, even with auditing on.
  - The Windows test (on GitHub's runner, as an administrator) installs the
    service, starts the stand-in with rules and checks addresses, a change
    while it runs, a rule about all names below one and one about a path over
    HTTP, and what is told. Another one does it with the packaged command, Java
    21 and 25 and the fake game: rules about a path of an `https` site, with
    such sites kept closed too. Minecraft 26.3 with Fabric and Mod Menu was
    started once with rules on that runner, up to its title screen: the names
    and paths of its connections were seen, and those without a rule blocked.
    **Not tried: playing on a server, IPv6, other editions of Windows than
    Server 2025, and next to an antivirus program or a VPN.**
- **The log of what the game tried** is made by the helper on Linux. It has
  the connections with name and port (the protocol is a guess from the port,
  unless a rule made the helper read it), and files and folders outside the
  game's own and the system's that are there. Files that do not exist are left
  out, and so is what a mod opens with `io_uring`, which the sandbox refuses.
  A blocked network cannot even be opened, so that is not in the log. On
  Windows and macOS nobody tells which files were refused: the log has those
  that the game's own Java messages name. Java also says "access denied" for
  other reasons, such as a file that is read-only. So what it says of files
  that the game may use anyway is left out, unless the sandbox did refuse
  them: a link that leads out of the game's folder shows as the file it leads
  to, a write to a folder that may only be read as a write, and on Windows a
  file in the game's folder that Windows keeps closed (a hard link, or one
  that came while the game ran) as "Needs a copy". The connections are there on
  Windows for a game whose network follows rules, as above, and not on macOS.
  **An allowed network leaves none to tell of**, except on Linux while the files
  are kept from the game; and with open files nothing is told about files. A
  profile keeps the last 300 things.
- **Mods changed during a sandboxed game** are found only directly in
  `mods`, not in folders below it or in `config`. Each file is kept once
  more under `mod-guard/copies`, so the mods of sandboxed profiles take
  twice their room on the disk. On Windows every file is read again before
  and after each game, which takes a moment for large packs; on Linux and
  macOS only those whose change time moved. Tried on Linux with the fake
  game only.

Linux (Landlock + seccomp + a helper):

- **A game that is kept from something runs under a helper**, a second small process of
  Ferrite's (`ferrite-sandbox`). The kernel holds every `connect` of the
  game until the helper has answered it. It connects the display, the sound
  server, sockets in the game directory and, unless the network is blocked, IP addresses
  and the services that look up names. Everything else is refused: the
  D-Bus buses (which could start programs outside the sandbox and read the
  account tokens from the keychain), SSH and GPG agents, Docker.
- **bubblewrap (`bwrap`) is used on top where it is installed and works.**
  The game then runs in a file system that has only what it may use, and
  among its own processes only. Without it, the game cannot open other files
  or touch other programs either, but it can find out whether a file exists,
  and see which programs run and with which arguments. `ferrite sandbox`
  and the sandbox setting in the window say whether it is used, and why not:
  some systems forbid ordinary users what it needs (user namespaces), such
  as Ubuntu 24.04 unless its administrator allows it. The launcher tries it
  before each launch; if it fails, the game starts without it.
- **What works only without bubblewrap:** sound straight to a JACK server,
  and anything else that shares memory with a program outside by a name in
  `/dev/shm`. A Wayland compositor or PipeWire that restarts while the game
  runs cannot be reached again. If a graphics driver has trouble with it,
  start Ferrite with `FERRITE_BWRAP=off`.
- **Things that use such a service stop working in the sandbox.** Known
  ones are mods that show the game in Discord, Feral GameMode when a mod
  asks for it, and desktop notifications.
- **Where the helper cannot be used, those services stay open** on kernels
  before Linux 7.1: when `kernel.yama.ptrace_scope` is 2 or 3 or SELinux's
  `deny_ptrace` is on, and on other processors than x86_64, aarch64 and
  riscv64. The launcher warns about it at every launch, and
  `ferrite sandbox` says so.
- **The game cannot make symbolic links.** The launcher follows links in
  the game directory, because users put them there, and it is not in the
  sandbox; a planted one could lead it to other files of yours. Links that
  you made keep working for the launcher (the game itself reaches only
  targets that the sandbox allows). A mod with a whole browser in it may
  need links and fail.
- **Force quit.** A display server that ends the program behind a window
  ends the helper; the game ends with it.
- **X11 is shared.** Under X11 the game can read other windows and send
  them input. Wayland does not allow this. Only the display that `DISPLAY`
  names can be reached; without `DISPLAY`, none.
- UNIX datagram sockets cannot be created: they name their target in each
  message, where the helper does not see it.
- **`/etc`, `/sys` and the system's programs are readable**, so the game can
  see hardware details, the names of the accounts on the computer and what
  is installed. Without bubblewrap it also sees other processes' command
  lines in `/proc`. It cannot read their environment or memory (Landlock
  blocks ptrace).
- **Keyboards**: most systems let you open only controllers in
  `/dev/input`, and the game gets that directory. If you can open keyboards
  or mice there (a member of the group `input`), the game gets only the
  controllers that are connected when it starts, and the launch says so.
- **`/dev/shm`** is writable (audio and graphics use it), so without
  bubblewrap data can be left there; with it the game has one of its own.
  System V shared memory, which X11 programs use for pictures, is shared
  with other programs in both cases.
- **Older kernels lose protections**: before ABI 6 the game can signal
  other processes; before ABI 5 device
  `ioctl` is not controlled; before ABI 4 there is no TCP rule (a
  blocked network is still blocked through seccomp); before ABI 3 files can be
  truncated; on ABI 1 renames across directories always fail. Without
  Landlock (before Linux 5.13 or when disabled) the sandbox is refused.
- **A blocked network is a filter of socket families**, not of addresses:
  local `AF_UNIX` and `AF_NETLINK` sockets stay allowed, everything else is
  refused. An allowed one has IPv4 and IPv6 as well. The game can reach
  every address then, also servers on this computer and in your home
  network.
- `io_uring` is off in the sandbox, because it could connect without
  asking. Netty and Java use their usual way then. 32-bit programs, a
  32-bit Java among them, do not run in it.
- The kernel's key store, `bpf`, `perf_event_open` and new user namespaces
  are refused. Profilers inside the game (spark) count time another way;
  an embedded browser has to run without its own sandbox.
- Supported for seccomp: x86_64, aarch64 and riscv64. Other
  architectures can keep the files from a game but not block its network.
- Opening links or folders from the game (`xdg-open`) does not work, and
  shader caches and other per-user caches start empty in the private
  `HOME`.
- A PulseAudio cookie in your real home directory is not visible. This
  works when the sound server accepts the process by its user (the usual
  setup).

macOS (Seatbelt through `sandbox-exec`):

- The game can write only to its own directories and the per-user temporary
  folder, and cannot read what is in your home directory, those of other
  users, `/Volumes` and `/tmp`, except the files it needs. With open files
  only its network is taken away.
- It cannot read passwords from the keychain, control other applications
  with Apple events, open applications, have the system start programs,
  connect to sockets of other programs, end them, change their settings, or
  search your files with Spotlight. It also cannot make links, which the
  launcher would follow. `open` and links from the game to the browser do
  not work.
- **It starts from "allow everything"**: other system services stay
  reachable, because a game needs many that are documented nowhere. One of
  them may be a way out. Treat it as weaker than Linux.
- Which rules a macOS takes is documented nowhere. The launcher asks the
  system about the ones for the services above before it uses them, and the
  start names those that it refuses.
- **Still open**: the command lines and the settings of other programs, the
  clipboard, the per-user temporary folder and files outside home
  directories can be read, and `launchctl` can switch background services
  of your account off. A picture of the screen, the camera and the
  microphone need a permission that macOS asks you for, in the name of
  Ferrite; one that Ferrite has, the game has too.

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
- **Java 24 to 25.0.4 cannot start in the sandbox.** When they start, they
  look into every folder above their own to read their security settings
  (a Java bug, JDK-8352728), and an AppContainer may not look into
  `C:\` or `C:\Users`. They stop at once with "Could not initialize class
  sun.security.jca.Providers". Only an administrator could change those
  folders, so the launcher does not use such a Java for a sandboxed game:
  it brings its own Java up to date (Mojang's runtime has 25.0.5 since
  November 2026), passes over such a Java found on the computer, and says
  why when the profile names one. Java 8 to 23, 25.0.5 and 26 work.
- **A small Java agent runs in the game's Java** (`-javaagent`, the file
  `.ferrite\sandbox\sandboxed-files.jar` of the game directory). Some of
  Java's methods look at every folder above a file or at its drive, which is
  refused as said above, so they failed for the game's own files too. Before
  December 30, 2026, Fabric, NeoForge and Minecraft 26.4 did not start in
  the sandbox because of that. The agent changes four methods, and the game
  can open and see nothing more than without it:
  - `Path.toRealPath` gives the path as it was written, without `.` and
    `..`. Links on the way are not followed in that answer, and capital
    letters are not corrected.
  - `File.createTempFile` takes the drive to allow names of 255 letters.
  - `Files.isWritable` does not ask whether the whole drive is read-only.
  - `Files.getFileStore` asks about the folder where it may not look at the
    root of the drive. The game learns the size of the drive, how much is
    free, its letter, and whether it is a removable one or a CD. Windows
    tells that to every program in the container that asks about a folder it
    may use, so also to a mod with native code before. The name, the serial
    number and the file system of the drive stay unknown. Before December 31,
    2026 this failed, and the access log called the game's own folders
    refused because of it.

  `File.getFreeSpace` and its like still answer 0, as they ask the root
  themselves and Java does not say that this was refused. A Java without the
  module `java.instrument` cannot load the agent; a warning says so at the
  launch.
- **Readable for every app**: the Windows folder, `Program Files` and
  parts of the registry stay readable, as for any Store app.
- **Network**: a container gets the internet, internet
  server and private network capabilities; with a blocked network it gets none, so
  Windows refuses all its connections and name lookups. Either way an
  AppContainer cannot connect to servers on the same computer
  (`localhost`), so a local test server or a proxy on this PC does not
  work.
- The job object stops the game from switching desktops, logging you off
  and changing system-wide settings. It does not stop clipboard access.
  The container runs at low integrity, so Windows already keeps it from
  sending input to your other windows.
- **The game may move the cursor.** Windows keeps that from an AppContainer,
  so before December 31, 2026 the cursor did not go to the middle when a
  mod or the game put it there, and it could leave the window while you
  turned the view. The launcher now adds an entry for the container to the
  access list of the desktop session (its *window station*), which is gone
  when you log off. Windows has one right for this and some other things, so
  a bad mod could also swap the mouse buttons, change the time of a double
  click, how fast the text cursor blinks and how cursors look until you log
  off, and keep the cursor in an area while another program is in front.
  Hot keys that it registers got nothing in a trial while a program outside
  the sandbox was in front, and neither did keyboard hooks, raw input and
  asking for the state of keys (Windows Server 2022 and 2025).
- Processes the game starts stay in the same container and job.
- Paths the JVM reads at start-up for itself (for example the user's
  profile folder) are not reachable; `user.home`, `TEMP`, `APPDATA` and
  `LOCALAPPDATA` point into `<game dir>\.ferrite\sandbox\`. Windows itself
  moves `TEMP` to a folder deeper below `LOCALAPPDATA`, which was missing
  before December 31, 2026, so native code that keeps a file there failed;
  Java's own temporary folder was not affected. The Java
  preferences store in the registry cannot be written, which Java reports
  as a warning.
- **What else a game cannot do in the AppContainer**, tried on Windows
  Server 2022 and 2025 in December 2026 with the same calls outside:
  - Change the resolution of the screen. Fullscreen works in the resolution
    that Windows has; a "Fullscreen Resolution" chosen in the game does not
    come.
  - Open links and folders ("Open Pack Folder", links in the chat). Nothing
    opens; the folders are in Ferrite's window too.
  - Read files that you drop onto its window, such as resource packs,
    unless they are in a folder that it may read.
  - Reach Discord, and put an icon next to the clock.

  Putting the cursor somewhere, keeping it in the window, raw mouse input,
  own cursors, fullscreen, the clipboard, scaled screens, the calls for
  input methods (Japanese among them) and loading libraries from its
  temporary folder work. **Not tried**, since the runner has none:
  controllers, sound, a microphone (Windows asks an AppContainer for a
  capability that Ferrite does not give, so voice chat mods probably hear
  nothing), and writing with an input method.
- **The game can take pictures of the whole screen**, and read the clipboard
  while it is in front. Windows asks nobody about it.
- Windows keeps the `NUL` device from an AppContainer, so a mod that starts
  another program and throws its output away that way gets an error.
- The game directory is looked through at every launch, because files that
  were moved into it keep the access list they had. That can take a second
  in a big one.
- Needs Windows 8 or later.

All systems:

- The sandbox protects what is **outside** the game directory. A profile
  using the `shared` game directory or a custom one shares it with other
  profiles, and mods can change anything in it, including other mods.
- The shared `versions`, `libraries` and `assets` directories are readable
  by every sandboxed game (they hold no secrets); skins are cached in
  `assets/skins`, which is writable.
- **The server of a profile** (stage 1q) is started in a sandbox too when the
  profile has one, because it runs the same mods. It gets no display, sound
  or controllers. It always has the network, whatever the setting for the game, since
  nobody could join it otherwise. On Windows it is not sandboxed: the game
  on the same computer could not reach a server in an AppContainer. The
  start says both.
- **The account's token** ([how it is kept](accounts.md#the-token-and-the-game)):
  - A mod can join servers as the player while the game runs. Ferrite cannot
    tell which server a request is for: the game sends a number made from it.
    The log has a line for each.
  - On Windows an AppContainer cannot reach other programs on its computer
    unless an administrator allows it, which Ferrite does not ask for. It can
    reach a program in its own container, though, and open a named pipe that
    names the container. So Ferrite starts itself there as a small *doorway*
    for each game, which listens on a port of `127.0.0.1` and brings what the
    game sends there through a pipe to Ferrite. A mod could use the pipe too,
    as it could use the relay; the pipe takes this user and the profile's
    container only. Realms works when no other program has port 8080, as
    elsewhere. **Tried on Windows Server 2025 with a stand-in for the game
    and a fake relay only (December 2026): not with the real game.**
  - Minecraft 1.15 and older get the token: their addresses are fixed. It
    would take a program inside Java (an agent) to change them.
  - Realms works in the games of one Ferrite only, and not when another
    program uses port 8080, the only one that the game would ask; the launch
    says so. Its screen says "LOCAL!". Uploading a world does not work where
    the game sends the token to a server of its own for that (seen up to
    26.1.2; 26.4 has another way too, which was not tried).
  - In Minecraft 26.4 the news of friends coming and going does not arrive by
    itself: the game takes no other address for it.
  - A version of the game that takes its addresses in a new way could fail to
    join servers. `--real-token` helps then.
  - Verified with the real 1.16.5, 1.21.1 and 26.1.2 on Linux, against fake
    services and a fake server that asks for the proof of the account; 26.4.1
    asked Ferrite, but opened no window there. **Not verified: Mojang's real
    servers, a real online server, playing on Realms, signed chat, macOS.**
- The launcher itself, installers and NeoForge's installer processors are
  not sandboxed; only the started game and server are.

## Stage 1e: mods from Modrinth and CurseForge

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
- Updating one mod was tried with real Modrinth files by the command
  (December 2026): Mod Menu alone, and Iris 1.8.0, whose newest version for
  1.21.1 needs a newer Sodium than the one installed, which went along. In
  the window it was tried with the fake services, in a modpack, with a mod
  that is off and one to download by hand, and in the smallest window. The
  game was not started, and macOS and Windows were not tried.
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
  "newest". An update is offered only when it was published after the
  installed version.
- **No pinning.** `update` takes every listed update; nothing keeps one mod at
  a version, so a mod that was put back to an older version is on offer again
  (use `update <mod>`, or click the green version of one mod in the window, to limit
  it, and `undo` to go back, stage 1v). Updates do not remove dependencies
  that the new version no longer needs (`remove` does).
- **What has to be updated along with one mod** is known from what the jars
  declare. A mod that uses another one without saying which versions of it
  work can still fail at game start. An update that goes along can be left out
  in the window, but not with the command. `update` without names, and "Update
  all", do not look for it: `mod check` and the launch do.
- **Mods that were added by hand have no choice of versions.** Nothing says
  which project they are from.
- **The mods that a server has alone** are updated in the Server tab. There is
  no command for it.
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

## Stage 1f: mods check

What was verified:

- Unit tests for the rules, `tests/e2e/mods.sh` for `ferrite mod check`
  and `tests/e2e/run.sh` for the check before a launch (see [Testing](testing.md)).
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
- **The name of a language loader is looked for in its code.** Loaders
  for mods in Scala or Kotlin are classes without a mods file, and only
  their code says which name they answer to. A loader that puts its name
  together at run time is not recognized, and the mods that need it are
  reported.
- **NeoForge versions are ordered as Maven orders them**, as NeoForge
  itself does. The rules are those of Maven 3.9.9; NeoForge for older
  Minecraft versions brings an older Maven, which orders a few unusual
  versions (`1.0.x1`) differently.
- **Versions that cannot be compared are not guessed.** They are
  reported as warnings ("could not be checked"). Minecraft snapshots
  (`24w14a`) cannot be compared with Fabric ranges at all; `-snapshot-N`
  ids are mapped to `alpha.N`, which may not be what Fabric Loader uses.
  The version of `forge` on NeoForge is unknown.
- **MixinExtras is the newest copy**, of the one the loader brings along and
  those nested in mods, as the loaders choose it. Its version is read from
  the loader's installed jar and is unknown before the first install. On
  NeoForge it is a library without a mod id: a mod that requires
  `mixinextras` stops the start, and other relations to it have no effect.
- **`javafml` is compared as NeoForge does it.** From NeoForge 21.10 on it
  answers with the `Implementation-Version` of FancyModLoader's jar, `11.0`
  for 11.0.15, so a mod that asks for `[11.0.1,)` is refused.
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
- **A fix looks at the newest 24 versions.** The desktop app reads the jars
  of a mod's versions, newest first, to find one that settles a finding, as
  Modrinth and CurseForge do not tell which versions of other mods a file
  wants. An older one has to be chosen by hand. A mod that cannot be
  downloaded without its page is not read.
- **A fix needs to know the mod.** A jar that was added by hand is changed
  only when Modrinth or CurseForge knows the file, and a missing mod is
  found when its id is that of a project or a file there says so. Another
  Minecraft version is never offered, as all mods would have to follow.

## Stage 1g: dependency overrides

What was verified:

- Unit tests for the file edits (new files, files with entries and
  comments written by hand, inline tables, broken files, symbolic links,
  loader switches) and for the mods check with overrides;
  `tests/e2e/run.sh` with the fake Fabric loader (see [Testing](testing.md)).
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

## Stage 1h: git history

What was verified:

- Unit tests with git 2.43 on Linux: creating the repository outside the
  game directory, the default `.gitignore`, commits only on changes, the
  fallback identity, remotes, pushes to a local bare repository, failing
  pushes, git missing, and the commits before a launch and after the exit
  with a background push. `tests/e2e/run.sh` with the fake game (see
  [Testing](testing.md)). The CLI was tried by hand.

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
- **Of the settings copy only the version goes back.** Going back
  (stage 1x) takes the Minecraft version and the loader from
  `.ferrite/profile.json`, and nothing else; the profile keeps its own file
  in `profiles/<id>.json`.
- **Only the current branch is pushed,** to the branch of the same name.
  A push that the remote refuses (for example because it has other
  commits) is reported and not retried or forced.
- **Pushes cannot ask for a password.** A remote that needs one typed in
  fails with a warning; SSH can still ask on the terminal when it has no
  key in an agent. In the desktop app on Windows there is no terminal to
  ask on: SSH asks through the program in `SSH_ASKPASS`, or the push fails
  when there is none, also for a host it does not know yet.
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
  `.ferrite/profile.json`.
- **The game can still change what is committed.** The game directory
  (with `.gitignore` and the settings copy) is writable by the game, so a
  mod could hide files from the history or change them before the commit
  after the exit; it cannot reach the git directory.
- **No locking.** Two launches of the same profile at the same time can
  collide on git's index lock; the second commit then fails with a
  warning.

## Stage 1i: changing versions, Java and libraries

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

## Stage 1j: modpacks

What was verified:

- Unit tests for both pack formats, safe paths, allowed hosts, the zip
  limits, planning against in-memory Modrinth and CurseForge APIs,
  importing (downloads with a fallback URL, overrides, records, the
  cleanup after a failed download), filling in hand-downloaded files, and
  the launcher's profile creation and rollback.
- `tests/e2e/modpack.sh` against fake Modrinth and CurseForge APIs (see
  [Testing](testing.md)).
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

- Watching the Downloads folder: unit tests with files that arrive in
  pieces, under temporary names, with their final size from the start, with
  old dates and with wrong contents, and the window by hand on Linux
  (headless sway) with files copied in as Firefox and Chrome write them.
  No real browser, no real CurseForge file, and neither Windows nor macOS
  was tried; the look-up of the Windows folder was only compiled.

Functional limits:

- **Only Fabric and NeoForge packs.** Forge, Quilt and NeoForge for
  Minecraft 1.20.1 packs are refused with a message, also when most of
  their mods might run elsewhere.
- **Only while Ferrite is open** does it watch the Downloads folder. What
  arrives in the meantime is taken at the next start. macOS may ask once
  whether Ferrite may read the folder; without that, the list says that it
  cannot be read.
- **Files put in place this way are listed as added by hand** in the Mods
  tab, so `mod update` does not update them.
- **No export of a profile as a full pack.** Stage 1l exports and imports mod
  lists, which carry mods only.
- **An update of a pack leaves every changed file as it is.** Many mods write
  their settings again when the game runs, so a file can count as changed by
  you though you did not touch it. The dialog and `--check` list the files
  that the pack has another version of, and offer the pack's. Settings are
  taken or left as whole files; nothing is merged.
- **When the old version of a pack can no longer be downloaded**, only the mods
  and what the record names are known to be the pack's. Every other file that
  differs counts as yours then, and the dialog says so.
- **A pack goes to another Minecraft version only as a new profile.** Worlds
  and mods of your own have to be taken there by hand.
- **One update of a pack is kept to undo**, the last one, and the old files
  take space until the next.
- **Optional files are all or nothing.** `--no-optional` leaves out every
  optional file; there is no choice per file.
- **SHA-1 only.** Modrinth packs also publish SHA-512; the launcher checks
  the SHA-1 (as for every other download) and requires that both are
  present.
- **CurseForge files of other kinds than mods, resource packs and
  shaders** (worlds, data packs, customization) are not installed, and a
  CurseForge file that CurseForge no longer has is only warned about.
- **Hand-downloaded files are not recorded** in `.ferrite/mods.json`; they
  count as mods added by hand (`mod list` shows them as such, `mod update`
  does not update them).
- **Limits on the zip**: at most 200,000 entries, 2 GiB per override file
  and 8 GiB of overrides in all; the pack index may be at most 64 MiB.
- **The pack decides what runs.** A pack's mods and override files (configs,
  scripts, options) are taken as they are. Keep your files from the game for packs
  you do not trust (stage 1d).

## Stage 1k: resource packs and shaders

What was verified:

- Unit tests for the pack kinds and which versions fit, the record, the
  Modrinth and CurseForge requests (in-memory APIs), the pack manager
  (add, update, a new Minecraft version, files added by hand, failed
  downloads, local zips and their contents), `options.txt` and the Iris /
  Oculus properties files (escapes, continued lines, files that do not
  exist yet), the launcher's shader mod detection, and the modpack import
  recording packs.
- `tests/e2e/packs.sh` against fake Modrinth and CurseForge APIs (see
  [Testing](testing.md)).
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
  switched on, but are not copied or removed by Ferrite. One that is dropped
  onto the desktop app is added as a zip.
- **No data packs** (they belong to a world; one dropped onto the desktop
  app is named and left out) and no other kinds of content (Canvas
  pipelines, vanilla core shaders as shaders).
- Like mods: versions are ordered by publication date, `update` takes
  every update, there is no locking between two launchers, and search
  results are one page.

## Stage 1l: mod lists

What was verified:

- Unit tests for both formats (listing by hash, by recorded CurseForge
  ids and by fingerprint, left-out jars and their reasons, allowed hosts,
  that the zip holds only its index and that both parsers read it back),
  for planning with jars beside the plan and long lists, and for the
  CurseForge fingerprint and its lookup.
- `tests/e2e/modlist.sh` against the fake APIs (see [Testing](testing.md)).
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

## Stage 1m: skins and capes

What was verified:

- Unit tests of `ferrite-skin`: reading pictures, the conversion of old
  64 x 32 skins and the opaque base layer, the default skin of a UUID
  (the order and the `floorMod(uuid.hashCode(), 18)` pick were read from
  the bytecode of 1.21.1's `DefaultPlayerSkin`, and the pick for an
  offline name was checked against Java's `UUID`), the renderer (front,
  back, sides, top, the cape only from behind), and the profile calls
  (multipart upload, cape calls, errors) against canned answers.
- `tests/e2e/skins.sh` against the fake services (see [Testing](testing.md)), and the
  desktop page against the same fake in a headless sway session.
- The renderer drew all eighteen default skins of the 1.21.1 client jar
  as expected.

Not tried:

- **The real Minecraft services.** This was built before a real account
  could sign in, and has not been tried with one since; the calls (`GET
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

## Stage 1n: a kept skin and cape

What was verified:

- Unit tests of `ferrite_app::flows::kept_look`: keeping, reading and
  forgetting a look (own skin or the default, cape or none), nothing
  sent when the look is in place (the texture address compared by the
  hash it ends in, also over https), a changed skin, a changed arm model
  alone, the default skin and no cape put back, a refused sign-in, and a
  cape that is no longer owned stopping only the cape; and that a change
  saved with `appearance::apply` is followed only while a look is kept.
- `tests/e2e/kept_skin.sh` (see [Testing](testing.md)), and the switch on the desktop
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

## Stage 1o: the skin library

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
- `tests/e2e/skin_library.sh` (see [Testing](testing.md)), and the library on the
  desktop page against the fake services in a headless sway session.

Not tried:

- **The real Minecraft services.** Whether their profile ever lists
  earlier skins as inactive is not known; the documented example lists
  the skin in use only. Either way the library holds what Ferrite saw.
- **Skins used before Ferrite** cannot be listed; there is no call that
  returns them.

## Stage 1p: profile templates

What was verified:

- Unit tests of `ferrite-templates` (the file format with unknown fields
  kept, validation, finding and the store) and of
  `ferrite_app::flows::templates` (a template from a profile with mods,
  dependencies, packs that are on, a jar added by hand, settings).
- `tests/e2e/templates.sh` against the fake API (see [Testing](testing.md)), and on the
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

## Stage 1q: profile servers

What was verified:

- Unit tests of `ferrite-server` (record, start commands of all three
  kinds, EULA, `server.properties`, which profile mods are shared and
  why, copying in and out without touching other files), the side of
  mods and relations in `ferrite_mods::metadata` and `ferrite_mods::check`,
  Modrinth's `server_side`, the console of `ferrite_app::flows::server`
  (commands, stop, end).
- `tests/e2e/server.sh` against fake server jars (see [Testing](testing.md)).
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

## Stage 1r: servers to join

What was verified:

- Which versions take which option, in the version data of every release
  and of the snapshots around the change (December 2026): the Quick Play
  options are there from 23w14a (1.20) on. The client files of 1.6.1,
  1.6.4, 1.7.10, 1.12.2, 1.16.5, 1.19.4 and 23w13a read `--server` and
  `--port`; those of 23w14a, 1.20.1, 1.21.1 and 26.4.1 no longer do.
- The file format, in the client files of 1.2.5 to 26.4.1: how the list is
  stored, which values an entry has, and that Quick Play takes the entry
  whose address is written the same way.
- Unit tests of `ferrite_multiplayer::address`, `ferrite_multiplayer::list` and
  `ferrite-launch-args`, and `tests/e2e/multiplayer.sh` with the fake game
  (see [Testing](testing.md)). The Multiplayer tab was tried by hand
  against the same fake game.

What a server says about itself (`ferrite_multiplayer::status`) was verified
with unit tests against servers in the tests themselves, with
`tests/e2e/multiplayer.sh`, and by hand against servers made with another
implementation of the protocol (the npm package `minecraft-protocol`): the
status of 1.12.2, 1.20.4 and 1.21.1, the request of versions before 1.7,
slow and silent servers and one that is no Minecraft server. **No server on
the internet was asked**, because the computer Ferrite was tested on
reaches only web pages. The look-up of DNS entries (SRV) was tried with a
DNS server of the tests on Linux, and with no real entry on any system.

**No real server was joined and the real game did not read a list written
by Ferrite.** This was built before a real account could sign in, and has
not been tried with one since.

Functional limits:

- **1.6 to 1.16.5 skip the server's DNS entry (SRV) when joining at
  start.** Their client uses the host and port it is given. A server
  whose address only works through such an entry can still be joined from
  the game's Multiplayer screen, or with its real host and port.
- **Versions before 1.6 cannot join at start.** Ferrite says so instead
  of starting the game. Editing their list works.
- **The game writes the list too.** The desktop app does not change it
  while a game it started runs. A game started by the command or another
  launcher is not noticed: with its Multiplayer screen open, it can write
  its own version over a change.
- **Servers are asked for their status, but no game version is
  compared.** The list shows the version a server names and does not say
  whether the profile's version fits. Scrambled text (`§k`) is shown as it
  is, and a translated message by its fallback or its key.
- **An icon a server sent is not written into the game's list.** The game
  stores it there when it asks the server itself; Ferrite keeps its own copy
  in its cache.
- **A list that is a symbolic link is not changed.** The game would
  replace the link as well.
- **Copies and templates bring no servers.** Copying a profile copies its
  settings only, and a template has no server list. With git history on,
  the list is committed like the other files of the game directory.

## Stage 1s: worlds to open

What was verified:

- Which versions can do it, in the version data of 23w13a, 23w14a, 1.20,
  1.21.1 and 26.4.1 (December 2026): the option is there from 23w14a (1.20)
  on.
- What the game does with it, in the client files: it takes the name of
  the folder in `saves` (1.20, 1.21.1, 26.4.1). It takes the name as it is
  in 23w14a to 1.20.1 and with Java escapes from 1.20.2 on (1.20.2, 1.20.4,
  1.20.6, 1.21.1, 1.21.4, 1.21.11 and 26.4.1 were looked at).
- Where the name, the version and the time are in `level.dat`, in the
  client files of 26.4.1.
- Unit tests of `ferrite-worlds` and `ferrite-launch-args`, and
  `tests/e2e/worlds.sh` with the fake game (see [Testing](testing.md)). The
  Worlds tab was tried by hand against the same fake game.

**No world was opened in the real game and no `level.dat` of a real world
was read.** This was built before a real account could sign in, and has not
been tried with one since.

Functional limits:

- **Versions before 1.20 cannot open a world at the start.** Their client
  has no option for it. Ferrite says so instead of starting the game; the
  worlds are listed all the same.
- **The game may still ask something.** For a world last played in another
  version, or a damaged one, it shows its own question before it opens the
  world.
- **Worlds are only listed, added and opened.** Ferrite does not back up,
  rename or delete them, and makes no empty ones.
- **Adding a world was tried on Linux** with worlds made for the tests, not
  with one from the real game, and dropping files onto the window under
  Wayland (sway), not on Windows, macOS or X11.
- **Whether a world fits is told by its version only.** One last played in a
  newer Minecraft version than the profile's is asked about; mods it needs
  are not known.
- **Worlds of the Bedrock Edition** (`.mcworld`) are named as such and left
  out; Ferrite does not convert them.
- **A folder name with a backslash or characters beyond ASCII** can fail
  in 1.20.2-pre1, which reads escapes and cannot be told from the
  snapshots before it. Ferrite gives it the name as it is.
- **A folder whose name is not Unicode is not listed**, because it cannot
  be passed on to the game.

## Stage 1t: problem mods

What was verified:

- The order of the starts, in unit tests with made-up `mods` folders: one
  mod, several that cause the problem together or each alone, mods that
  require each other, requirements that are not declared, starts that tell
  nothing, and 60 random folders of up to 31 mods.
- What a crash leaves behind, with the real 1.21.1 under Xvfb (December
  2026): a mod that throws while it loads and a missing requirement, on
  Fabric 0.20.1 and NeoForge 21.1.268, and the log of a start on Fabric
  that got to the title screen. The logs and reports of these starts are
  the samples of the unit tests.
- Whole searches in `tests/e2e/culprit.sh` and by hand in the window, with
  the fake game (see [Testing](testing.md)). After each one in the script,
  every file of the profile's game directory was as before.

**No whole search was done with the real game.** This was built before a
real account could sign in, and has not been tried with one since. The real
starts above were made by hand, not by Ferrite.

Functional limits:

- **A problem that comes and goes misleads it.** An answer is taken as
  certain. "Start again" makes the same start once more, and the last start
  shows whether leaving out what was found helps.
- **The game's title screen is told from its log** (the sound engine and
  the texture atlases have loaded, and then it is quiet for 10 seconds, or
  a minute has passed). A crash that comes only later is one to look for as
  "something else". A start that logs nothing for two minutes is asked
  about.
- **Sinytra Connector:** what a Fabric mod requires is not known when it
  runs on NeoForge. Such a start can fail for that reason; the search works
  around it, or asks, and `--needs` helps.
- **Settings that hold a full path** to the profile's folder still point
  there from the copy, so a mod with such a setting reads and writes the
  real files.
- **Servers are real.** Joining one during a search is not in a copy.
- **The copy takes space**, once, for the time of the search. Backups,
  logs, screenshots, other worlds and the like are left out of it.
- **Closing Ferrite while the game runs** leaves the game open, as when
  playing. The search goes on with that start.
- Datapacks, resource packs and shaders are not searched, only mods.

## Stage 1u: crashes explained

What was verified:

- With the real 1.21.1 under Xvfb (December 2026), started by hand, on
  Fabric 0.20.1 and NeoForge 21.1.268: small mods that use a method or a
  class that is not there, need a newer Java, use up the memory, make a
  change to the game that cannot be made, throw in the game's loop at the
  title screen, crash Java itself, or miss another mod; a system without a
  display and one without OpenGL. `ferrite crash` told each cause. Most of
  these reports and logs are the samples of the unit tests and of
  `tests/e2e/crash.sh`.
- With real mods that an override kept together against what they say:
  Iris 1.7.3 with Sodium 0.6.13, and Sophisticated Backpacks and Core with
  either of them too old. The right mod was named in each, also where the
  crash report names another one (Sodium, for what Iris did).
- The panel in the Log tab, by hand with the fake game, in the light and
  the dark theme, with the ways to the other tabs and to the search.

Not tried:

- **Crashes in a world.** What the report says about an entity or a block
  that was being handled is read as Minecraft is known to write it; no
  such report was made. Nor was a crash in a graphics driver.
- **Windows and macOS.** The texts are the same, but no game was started
  there.
- **Minecraft versions other than 1.21.1.** The messages of older Javas
  are covered by unit tests only.

Functional limits:

- **It cannot tell a mod's bug from its victim.** A mod that breaks
  something which another mod trips over later is not in the crash. That
  is why the mods whose code was running are only guesses.
- **Mods that change the same place of the game** show up as one of them
  failing; which other one is in its way is not told.
- **A hang, a freeze or a black screen** leaves no crash, and nothing is
  said about it.
- **A crash without a report is read from the end of the log.** An
  exception counts when at most 8 log lines follow it. The game can also
  end for a reason that it does not write down.
- **A game stopped by the system** (Linux: killed, as when the memory runs
  out) is only told as a guess, and not at all on Windows.
- `ferrite crash` for an older crash uses the mods that are installed now.
- The texts are in English, except what Fabric says itself.

## Stage 1v: updates undone

What was verified:

- Unit tests with an in-memory Modrinth: going back and forward again,
  several updates in a row, mods added, removed and replaced by hand
  since, a library that another mod needs now, updates and ways back that
  fail half way, and jars with the same or swapped names.
- `tests/e2e/undo.sh` with the fake game (see [Testing](testing.md)).
- By hand in the window on Linux (headless sway, light theme), with the
  same fake services and game: update, crash, undo from the Log tab, redo
  from the Mods tab, and an update that the mods check stops.

Not tried:

- **A real update that breaks the real game.**
- **Windows and macOS.** There, too, a jar cannot be replaced while the
  game holds it open; the window does not offer it while a game runs, and
  the command stops and leaves the mods as they were.

Functional limits:

- **One update is kept**, not a list of them. Going back further needs the
  git history.
- **All of the update or nothing.** To keep one old version among the new
  ones, undo the update and update the other mods one by one. Mods that
  were updated one after the other are undone together too, unless the game
  ran well in between. After going back, "Check for updates" offers the same
  update again.
- **Only mods.** Settings that a newer mod rewrote stay as they are, and
  an older version may not read them. Resource packs, shaders, the mods a
  server has alone and the profile's Minecraft or loader version are not
  taken back. When the old versions are for another Minecraft version than
  the profile has now, that is said, and a crash does not offer it.
- **Whether the game "ran well"** is told from its end: closed without a
  crash, or stopped in Ferrite after its title screen had come. A problem
  that is no crash does not make the log offer it; the Mods tab always
  does.
- **Updates made before this was there** cannot be undone.
- **The old jars take space** until the next update.

## Stage 1w: play time

What was verified:

- Unit tests: games that add up, run at once, are cut off by a killed
  launcher, or have a break as when the computer sleeps; damaged files;
  copies, deleted profiles and settings changed during a game.
- `tests/e2e/play_time.sh` with the fake game (see [Testing](testing.md)).
- By hand in the window on Linux (headless sway), with the fake game:
  playing to the end, stopping, and closing the window during the game.

Not tried:

- **The real game, Windows and macOS, and a computer that really sleeps.**

Functional limits:

- **Only while Ferrite runs.** If it is killed, or stopped with Ctrl+C,
  the up to 30 seconds since the last write are missing, and so is what is
  played after that.
- **The time the game is open** is counted, not the time in a world: a game
  left open in its menu counts.
- **Two games at once count twice**, also of the same profile.
- **What was played before** is not known, and cannot be entered, unless the
  profile is copied from another launcher that keeps it (stage 1z).
- **The window shows a game's time once it has ended.**

## Stage 1x: going back in a history

What was verified:

- Unit tests with git 2.43 on Linux: the list and what each commit
  changed; parts going back by themselves; the way back taken back;
  worlds made or deleted since; a history from before
  `.ferrite/profile_id`; files that `.gitignore` leaves out, links,
  repositories inside the folder, names that are not Unicode, a file in
  the place of a folder; a file changed meanwhile, and git failing half
  way; another Minecraft version and loader; a server.
- `tests/e2e/history.sh` (see [Testing](testing.md)), with a Java program
  that holds a world's lock as the game does.
- The desktop app by hand on Linux: list, older commits, choice, going
  back and forward again, a world that is open, the server's history.
- A folder of 630 MB with 8,000 settings files: the preview took 1.5 s,
  going back with 300 MB and 4,000 files changed 16 s, most of it for the
  commit before it.

Not verified: a real game's worlds after going back, macOS and Windows.

Functional limits:

- **The first half minute of a game started by another Ferrite is not
  noticed** when no world is open (for example the command while the
  window plays), and neither is a game before Minecraft 1.16 with a world
  open, unless Ferrite measures its play time. Git still refuses when a
  file changes between its check and the change.
- **`latest-release` and a loader that is not pinned** go back as such, not
  to the version they meant then.
- **What the profile's settings were** (memory, arguments, overrides) can be
  seen in `.ferrite/profile.json` of the commit, but does not go back.
- **Data of mods outside the usual folders** counts as other files, and
  stays unless it is chosen; mods can then find newer data than they know.
- **Worlds are kept as whole files.** A world goes back completely or not at
  all, not single chunks or players.
- **Only the current branch is listed,** and of a merge only the side it was
  made on.
- **Nothing is pushed by going back.** The next launch pushes the new
  commits when the profile pushes after each commit.
- **When the disk is full,** going back stops, and Ferrite puts back what it
  changed as far as there is room. Everything is in the commit made before.

## Stage 1y: long logs

What was verified:

- Unit tests on Linux: lines read back from the file; the file gone with the
  log; a disk that cannot be written, or is almost full, and then can;
  searching up and down across the whole log, and in lines that come
  later.
- gpui tests: the view stays where it is read while lines come, and going
  from match to match, also to one that is far to the right.
- The desktop app by hand on Linux with the fake game and 1,500,000 lines
  (150 MB): Ferrite took 25 MB more memory than with 300 lines.
- Counting a word in those 1,500,000 lines took up to a quarter of a
  second in a release build.

- Selecting with the mouse: gpui tests (across lines while new ones come,
  words, lines, Shift, beyond the edge), and by hand on Linux.
- Logs of earlier games: unit tests with plain, compressed, damaged and
  growing files, a gpui test, and by hand on Linux with made-up files, one of
  them with 1,500,000 lines (open in about a second).

Not verified: the window on Windows and macOS, a real game that logs that
much, logs in the code page of Windows.

Functional limits:

- **What Ferrite adds to the log is there while Ferrite runs.** Afterwards,
  and for games before, there is what the game itself wrote to its `logs`
  folder, and nothing of a game that failed before it wrote anything.
- **A list of logs has only what the game keeps.** Ferrite does not delete
  old logs, and does not upload any.
- **The time of an earlier game comes from the name and the first lines of
  its file,** or else from when the file was written.
- **Logs that are not UTF-8,** which games on Windows write with a Java older
  than 18, are read in the code page of that Windows. On other systems, letters
  that are not ASCII show as a question mark.
- **The file with the older lines** (in `<root>/cache/logs`) has no name, so
  the folder looks empty. It takes about as much room as the lines have
  text. Only when a computer that runs Windows loses its power can it be
  left behind, and the next long log removes it.
- **When less than 256 MiB of the disk are free,** or the lines cannot be
  written for another reason, 64 MiB of them wait in memory and the tab says
  why. The oldest ones after that are lost; the tab counts them and shows
  which they were. The game runs on.
- **A line of more than 8 KiB goes on in the next row.** It is copied and
  searched as one line, up to 1 MiB.
- **The search looks for the words as they are typed,** with no patterns.

## Stage 1z: from other launchers

What was verified:

- Unit tests on Linux with made-up folders of each launcher: finding them,
  reading versions, loaders, memory, Java arguments, groups and where mods
  are from, play time; what is left out; links; copying, cancelling, a file that
  changes while it is copied, a full disk, and what an ended Ferrite left.
- `tests/e2e/migrate.sh` (see [Testing](testing.md)), which also compares
  all files of the other launchers with before.
- A gpui test from a folder to two profiles, and the dialog by hand on
  Linux: several profiles in one go, a world of 1.5 GB, and a cancel. With
  the command, also a Ferrite that was killed while it copied.

**No real installation of another launcher was read.** The formats are from
these sources, in December 2026:

| Launcher | Taken from |
|---|---|
| Prism Launcher (and PolyMC) | its source, 12.0.0 development version, commit `40dc36e` |
| MultiMC | its source, commit `b56ab2e` |
| ATLauncher | its source, 3.4.44.0 Beta, commit `085a025` |
| Modrinth App | its source, commit `40db6f5`; a database made with its own migrations was read |
| GDLauncher | its source, commit `68a3c6c` |
| Pandora Launcher | its source, commit `736f05c` |
| Official launcher | closed source: the Minecraft Wiki, and the importers of the launchers above |
| CurseForge | closed source: the importers of the launchers above, and the CurseForge API's description of a file |

Not verified: Windows and macOS (the code for Windows compiles, tests
included), and starting the real game with a copied profile.

Functional limits:

- **It copies.** The other launcher keeps its files, so both have the worlds
  from then on, each its own, and the space is taken twice. Ferrite only
  reads there. It does not have files in common with the other launcher
  (hard links), as a mod or the game that changes one would change both.
- **Accounts are never read.** Sign in to Ferrite once. Files in which
  launchers and some mods keep sign-ins are left out wherever they are.
- **Fabric and NeoForge from Minecraft 1.20.2 on** are taken over with their
  mods. Instances with Forge, NeoForge for 1.20.1, Legacy Fabric, LiteLoader
  or OptiFine can be copied without mods, and lose the blocks and items of
  mods in their worlds then. Quilt can go on with Fabric; mods that only run
  on Quilt do not work then.
- **Not taken over:** the Java that was chosen, commands to run before or
  after the game, environment variables, changes to the game's own files
  (Prism's and MultiMC's patches and jar mods), and Java arguments other than
  the memory and plain `-XX:` tuning. They can run any program. The dialog
  and `--dry-run` name each of them.
- **The official launcher has one folder for all its installations,** unless
  one was given another. Each installation becomes a profile with a copy of
  that folder, and `migrate copy --all` takes only the one played last. One without
  a loader leaves `mods` and `config` behind. `versions`, `libraries` and
  `assets` are not copied; Ferrite downloads its own.
- **Links that lead out of the other launcher's folders** are left out and
  named, unless they are asked for.
- **A world that is open in a game is not copied.** This is noticed from
  Minecraft 1.16 on. An older game that saves during the copy is noticed by
  the changing files.
- **Which mods are known:** Prism Launcher, CurseForge,
  ATLauncher and the Modrinth App note where a mod is from, and Ferrite takes
  that over without the network. About the others it asks Modrinth by their
  checksums, and CurseForge when there is an API key. Without the network,
  `ferrite migrate look-up` does it later. Updates from CurseForge need the
  key as ever.
- **Mods that are switched off** stay as files ending in `.jar.disabled`,
  which the loaders skip. The Mods tab shows them as off, as files added by
  hand.
- **Play time** is taken over as one sum, as the other launcher counted it.
  ATLauncher keeps only how often an instance was played, and tells the time
  to its server. For the official launcher, neither the Minecraft Wiki nor
  the importers of others know of a time it keeps. The unit in CurseForge's
  file is written down nowhere. It was worked out from published files of
  one instance, by how the time and the date it was last played went on.
- **Pandora Launcher** downloads the files of a modpack when the game is
  started. What it has not downloaded cannot be copied; the dialog and the
  command say so before. A pack that was updated there and not started since
  keeps the settings of the version before. Pandora notes which project a mod
  is from but not which version, so Ferrite asks Modrinth and CurseForge as
  for the others. The pack itself is noted by its name alone. Folders that its
  instances share (worlds, for example) are copied into each profile. That an
  instance runs in a sandbox is said and not taken over. The portable version
  is found by choosing its folder.
- **Icons and notes** are not taken over.
- **Other launchers** (HMCL, XMCL, Technic, FTB, Lunar, the GDLauncher from
  before 2023 and more) are not looked for. Their game folders can be chosen
  by hand; Ferrite then knows the Minecraft version only from the worlds, and
  asks when it does not.
- **MultiMC and portable launchers** can be anywhere. The usual places are
  looked at; for others the folder is chosen by hand.
- **Changing the instances' folder of CurseForge** is found when the app's
  settings name the folder in one of their values, whose name is a guess.

## Stage 1aa: one folder for Ferrite's files

What was verified:

- Unit tests on Linux: the records in `.ferrite/`, links in the place of the
  folder, its files and the sandbox's directories, records that go back
  with their mods and packs while `profile_id` stays, the sandbox left out
  of histories whose `.gitignore` does not name it.
- All end-to-end tests; some look for files of Ferrite's outside
  `.ferrite/`.
- By hand on Linux: a profile and a server made by the version before, with
  mods, an update, an override, the sandbox and histories, opened by this
  one. Worlds, mods and settings of the game stayed as they were.

Not verified: a real game, macOS and Windows.

Functional limits:

- **Files that earlier versions kept beside the game's are not read and not
  deleted** (`ferrite-*.json`, `.ferrite-sandbox/`). Mods and packs they
  recorded count as added by hand, a server counts as not installed, and
  which mods it leaves out is not matched to them. The contents did not
  change: moved into `.ferrite/` without the `ferrite-` of their names (and
  `.ferrite-sandbox` as `sandbox`), they are read again.
- **A commit from before has its records in the old places.** Going back to
  it brings the mods and packs back as files added by hand, and not the
  Minecraft version and the loader.

## Stage 1ab: modpacks as one item, and mods that are off

What was verified:

- Unit tests on Linux: switching mods and packs, what needs what, adding a
  pack beside mods that are there, two packs with the same mod, removing.
- `tests/e2e/mods.sh`, `modpack.sh` and `templates.sh` against the fake
  Modrinth and CurseForge.
- Against the real Modrinth on Linux (December 2026): searching for packs,
  then Fabulously Optimized 6.5.0 added to a profile, switched off and on,
  and removed; no file of it was left.
- By hand in the window with the fake services: a pack of 300 mods opened,
  scrolled, filtered, switched off with one mod off already and on again;
  packs added to a profile, a server and a template; a pack with a file to
  download by hand; the smallest window.

Not verified: CurseForge's real service (it needs an API key), a real game
with a pack that is partly off, macOS and Windows.

Functional limits:

- **Two packs, or a pack and your own mods, can disagree.** What is there
  first stays, so a pack may get another version of a mod than its author
  tried. The mods check says when versions do not fit together.
- **The settings of a pack that was switched off stay in place**, as do its
  resource packs and shader packs, which have switches of their own.
- **CurseForge finds packs by the loader their author named.** A pack
  without one does not show in Add mods; the address of its page finds it.
- **CurseForge does not say which mods of a pack only run in the game.** On a
  server they are left out when their jar says so (Fabric only).
- **Profiles from an earlier Ferrite** show the pack they were made from as
  one item too, with the mods whose files still have their names.

## Stage 1ac: a default for the memory

What was verified:

- Unit tests on Linux: which amount counts, the default file, what a pack
  gets.
- `tests/e2e/run.sh` (what Java is started with) and `modpack.sh`.
- By hand in the window: the slider and the number in a profile, a server, a
  template and Settings, an amount that is too large, following the default,
  a default set with the command meanwhile, what an import says about the
  memory of a pack, the smallest window.

Not verified: macOS and Windows, a computer with another amount of memory
than 16 GB, a real game that runs out of memory.

Functional limits:

- **What Java takes by itself is an estimate**, a quarter of the computer's
  memory. An unusual Java, or `JAVA_TOOL_OPTIONS`, can take another amount.
- **The game uses more than the amount set here**: that is Java's heap, and
  Java itself, the mods' libraries and the graphics driver come on top.
- **The computer's memory is rounded up to whole GB**, because systems count
  what is left after they took a little. Limits of a container are not seen.
- **Only `-Xmx` and the like in the profile's own Java arguments are seen**,
  not those in a file named with `@`.

## Stage 1ad: mods from a project

What was verified:

- Unit tests on Linux: which jar counts, what is usual for Gradle and Maven,
  when the files of a repository count as changed and that the repository is
  not touched, a build that fails, is cancelled or leaves no jar, the new jar
  in the place of the old one, no project where the game could write to it.
- `tests/e2e/mod_project.sh` and `server.sh` (see [Testing](testing.md)).
- A real project (January 2027): a small Fabric mod for 1.21.1 with Fabric
  Loom and Gradle 8.14. It was added, built again before a start after a change that
  was not committed and not when nothing changed; a compile error kept the
  jar; the real Fabric loader loaded the jar and ran the mod, up to the EULA
  stop of the server.
- By hand in the window: adding that project, a build with its output, one
  that fails and "Start anyway" with the fake game, the badges and the menu
  of the row.

Not verified: a real project for NeoForge, one with Maven, a build on Windows and
macOS by hand (the unit tests run there in the CI), the mod in a real game
with a window.

Functional limits:

- **Changes are looked for before a start**, not while you edit, and a
  running game does not get the new jar.
- **Only git tells whether something changed**, and only inside the
  project's own folder. A file that `.gitignore` names, another
  project that this one is built from, and a new snapshot of a dependency are
  not seen; the hammer builds all the same.
- **Changes in a submodule** are seen only once another commit of it is
  checked out.
- **The build gets the environment of Ferrite.** A desktop app that was not
  started from a terminal may have another `PATH` and no `JAVA_HOME`, above
  all on macOS, so that `gradle` or the right Java is not found.
  `./gradlew`, and `JAVA_HOME=/path ./gradlew build` as the command, help.
- **Ferrite does not limit the build**: it may do all that you may, and take
  as long as it likes. Cancel ends it with what it started. A Gradle daemon goes
  on by itself, as after a build in a terminal.
- **Each profile has projects of its own.** The same folder in two profiles
  is built for each, one after the other.

## Stage 2: gpui UI

The design (crates, state, jobs, screens, steps) is in
[ui-design.md](ui-design.md).

What was verified:

- Unit tests of `ferrite-app` (flows, jobs, progress, problems) and gpui
  tests of the UI's models. Every `tests/e2e` script passes unchanged with
  the command moved onto `ferrite-app`.
- By hand, in a headless sway session on Linux x86_64 (December 2026)
  against the fake mirror and the fake mod APIs (see [Testing](testing.md)): creating,
  editing (with the version check), renaming (also by right-click), copying
  and deleting profiles;
  putting profiles into groups by menu, by dragging and in the New profile
  dialog, folding, renaming and dissolving groups;
  All profiles with none, with 11 and with 200 profiles, its filter,
  starting, cancelling and stopping the fake game from a card;
  installing and playing the fake game with progress, its console and
  Stop; offline accounts; adding mods with their dependencies, updates,
  removal, the mods check and dependency overrides; finding problem mods,
  with and without answers, with a world, paused, taken back and with mods
  changed meanwhile; the hints for a
  missing CurseForge key and for files that must be downloaded by hand;
  resource packs (add, order, switch on and off, update, remove) and
  shaders (adding the shader mod, choosing a pack, turning shaders off);
  importing modpacks from a file, from Modrinth and from CurseForge,
  including filling in blocked files from the Downloads folder; the
  Advanced tab (a sandboxed launch, arguments, library overrides); and git
  history with commits and a push to a local bare repository.
- `packaging/linux/install.sh` into a temporary prefix and with `DESTDIR`.

- The details beside the results of a search, against the real Modrinth, in
  the light and the dark theme, at 1100x720 and at the smallest window size:
  mods, modpacks, resource packs and shaders, the longest description among
  Modrinth's 400 most downloaded projects, and a pack Ferrite cannot run.
  Against the fake APIs: CurseForge, projects without a description, a
  failed look-up, links and pictures of other sites.

Not tried:

- **The details of a project of the real CurseForge.** They need an API key;
  only the fake API was tried.
- **No real game was started from the window**, only the fake one, and
  the window installed nothing from the real Mojang, Modrinth or CurseForge
  servers. It uses the same `ferrite-app` flows as the command, which was
  tried against them (see the earlier stages).
- **Finishing a Microsoft sign-in in the test session.** The window showed a
  real code from Microsoft, with the built-in client id and with one set in
  the settings, and nobody entered it there.
- **GNOME and KDE.** Only sway was tried. Sway draws window borders
  itself, so the window's own title bar shows no close, minimize and
  maximize buttons there; on GNOME the window draws them.
- **Windows beyond opening the window.** On GitHub's Windows Server 2025
  runner the UI's tests pass, `packaging/windows/package.ps1` makes the zip
  and the installer, and the window opens (see
  [Continuous integration](ci.md)). Nothing was clicked, and the installer
  was not run. That programs started by the app open no console window is
  tested with small stand-ins on Windows, not with a real Java, git or
  game.
- **macOS beyond opening the window.** On GitHub's macOS 26 runner (Apple
  silicon) the UI's tests pass, `packaging/macos/bundle.sh` makes the app
  with an ad hoc signature, and the window opens. Nothing was clicked, and
  signing with a Developer ID was not tried.
- **Choosing files and dropping them.** The "Choose…" buttons use the
  desktop's file chooser through the XDG desktop portal; without one (as
  in the test session) they show an error, and a path can be typed
  instead. Dropping `.zip` and `.mrpack` files onto the window is
  implemented but was not tried.

Functional limits:

- **Linux needs Wayland.** There is no X11 backend, so an X11-only session
  cannot run the window (the command still works).
- **English only**, though every text is in `ui/src/strings.rs`.
- **A description is not shown as on its page.** Videos and other embedded
  pages, colors, centered text and animation are left out, and pictures are
  scaled down to the panel. One that is nested very deeply is not shown at all;
  the panel then points to the project's page. CurseForge's API names no
  license, so none shows for its projects.
- **No live link with the command.** Lists are read again after the
  window's own changes, when a job ends and when a tab is opened; a change
  made with `ferrite` while the window is open may not show until then (the
  profile list until the window is restarted). The two do not lock
  against each other, as with two launchers.
- **No notifications outside the window**, and no automatic updates of
  Ferrite itself.
- **The system tray** was tried on Linux only (sway with Waybar). On Windows
  CI closes the window to the tray and opens it again with a second start;
  nobody looked at the icon and its menu there, or at the one in the menu bar
  of macOS. A tray that goes away while Ferrite is in it (the panel is
  restarted, an extension is switched off) takes the icon with it until it is
  back; starting Ferrite again opens the window all the same.
- **The window is made anew when it comes back from the tray.** It shows the
  page it showed, and what runs, but not what was typed and not saved, an
  open dialog, or how far a list was scrolled.
- **On Wayland the desktop decides** whether the window may come to the
  front. Ferrite passes on the token that the desktop gives to a second start
  or to a click in the tray. Without one, some desktops only mark the window.
- **Settings while the game runs**: as with the command, switching
  resource packs or shaders while the game runs may be undone when the
  game saves its options.

## Because of library

Limits that come from a dependency rather than from this code:

- **A picture whose alternative text has a line break ends a debug build of
  the window** (gpui 0.3 asserts that such a text is one line). Release
  builds, which are what is installed, show it.
- **gpui-component 1.0 drops the targets of Markdown reference links**
  (`[text][1]`). Ferrite reads them from the description itself and finds
  the target by the link's title or label.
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
  BPF program in `ferrite_confine::seccomp`, so it covers only the system calls
  listed there and the three architectures it knows.
- **`sandbox-exec` is deprecated by Apple** and its profile language is
  not documented. There is no public replacement for confining another
  program on macOS, so this part may stop working in a future macOS.
- **`std::process::Command` cannot start a process in an AppContainer.**
  The attribute list it needs (`spawn_with_attributes`) is unstable in
  Rust, so `ferrite_confine::windows` calls `CreateProcessW` itself, with
  its own command-line quoting and environment block, and streams output
  through its own pipes. Handles that other threads of the launcher make
  inheritable at the same moment could leak into unrelated child
  processes, as with any `CreateProcessW` caller.
- **`windows-sys`** exposes the raw Windows API only; access lists,
  security descriptors and the AppContainer profile calls are written by
  hand with `unsafe` code in `ferrite_confine::windows`.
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
- **CurseForge publishes SHA-1 and MD5 only**, and `ferrite_net::download`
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
- **The `toml` crate** reads `neoforge.mods.toml`. It and NeoForge's own
  parser refuse nearly the same mistakes; one that only `toml` refuses is
  known (a table such as `[dependencies]` written twice). Such a file
  makes that jar's requirements unknown; the launcher prints a note
  naming the file and installs it without checking what it needs.
- **A jar that cannot be read is matched by its text or its name.** The
  mod ids in the damaged file, or else its file name (`jei-19.jar`), tell
  which mod it seems to be; a requirement on that mod is then "could not
  be checked" and nothing is installed for it. When neither tells, the
  mod counts as missing, with the files that could not be read named.
- **Dependencies are read as NeoForge reads them:** only the list
  `[[dependencies.<mod id>]]` of each mod in the file. Entries under
  `[[dependencies]]` with no mod id, which Refined Storage 3 has, are
  checked by nobody, neither the loader nor the launcher.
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
