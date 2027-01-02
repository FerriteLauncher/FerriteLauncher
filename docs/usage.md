# Using the ferrite command

`target/release/ferrite` is where `cargo build --release` puts the command.
`ferrite help <command>` lists every option.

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
target/release/ferrite login
target/release/ferrite accounts                 # list, add-offline, select, remove
target/release/ferrite launch 1.21.1            # uses the selected account
target/release/ferrite launch 1.21.1 --offline Steve   # without a network, under any name
```

Offline play (`--offline`, stored offline accounts, and the command line
that `--dry-run` prints) is for owners of the game: it needs a Microsoft
account that is signed in here and confirmed to own Minecraft. See
[Accounts and sign-in](accounts.md#offline-play).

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
code and sign in there; the launcher never sees your password. The tokens
go to the system keychain, and `accounts remove` deletes them. `--client-id`
(`FERRITE_CLIENT_ID`) signs in with an application ID of your own instead
of Ferrite's. See [Accounts and sign-in](accounts.md#signing-in).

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
target/release/ferrite profile defaults --memory 6144    # for all profiles without an amount of their own
target/release/ferrite profile edit pvp --open-tab multiplayer      # in the desktop app; `last` for the tab left last
target/release/ferrite profile edit pvp --no-log-on-play            # stay on that tab when the game starts there
target/release/ferrite profile edit pvp --no-verify-files           # start without comparing checksums of the game files
target/release/ferrite profile edit pvp --icon swords:red       # `none` takes it away; pictures in the desktop app
target/release/ferrite profile group add "Friends server" "Modded 1.21" pvp   # sort the list into groups
target/release/ferrite profile edit pvp --no-group              # or --group NAME; `create` takes it too
target/release/ferrite profile group rename "Friends server" Friends
target/release/ferrite profile group dissolve Friends           # its profiles are kept
target/release/ferrite profile group move Friends --before Modded # or --after; in the list
target/release/ferrite profile list --group Friends
target/release/ferrite profile order move pvp --before "Modded 1.21"   # or --after; into the group of that one
target/release/ferrite profile order reset                      # by name again
target/release/ferrite profile folder "Modded 1.21"             # which folder its game directory is
target/release/ferrite profile select pvp
target/release/ferrite profile launch --offline Steve          # the selected profile
target/release/ferrite profile launch "Modded 1.21" --dry-run
target/release/ferrite profile delete "PvP test" --delete-game-dir
```

**Memory.** How much memory the game may use (Java's `-Xmx`) is, in this
order:

1. what the profile's own Java arguments say, such as `-Xmx8G`;
2. the profile's own amount (`--memory`);
3. the default for all profiles (`ferrite profile defaults --memory`, or
   Settings in the desktop app), kept in `profiles/_defaults.json`;
4. what Java decides: about a quarter of the computer's memory.

`profile defaults` alone shows the default, how much memory the computer has
and which profiles have an amount of their own; `--memory default` takes the
default away again. Profiles whose Java arguments say anything about the heap
do not get the default. Servers and `ferrite launch` (which uses no profile)
do not either: a server runs beside the game and takes its memory on top.

**Game files.** Before each launch Ferrite compares the SHA-1 of the game's
files (the client, libraries, assets and log settings) with the published
one, and downloads those that differ again. `--no-verify-files` ("Game files"
under Advanced in the desktop app) leaves that out for a profile. Missing
files and those of another size are still downloaded, and every download is
verified, but a damaged file of the right size is not noticed: the game may
then crash, or miss a sound or a texture. `ferrite profile install` ("Install
now") compares the checksums whatever the setting, and so repairs it.

**Play time.** Ferrite adds up how long each profile is played, from the
start of the game to its end; `profile list` and `profile show` tell it.

- It counts the time the game is open, also in its menus and when it
  crashes later. A time the computer sleeps is not counted.
- Starts made to find a problem mod, servers, and `ferrite launch` (which
  uses no profile) are not counted.
- It starts at nothing for games played before Ferrite had this, and for a
  copy of a profile. Deleting a profile deletes it.
- A profile copied from another launcher starts with the time it was played
  there, when that launcher keeps it (see "From other launchers" below).
  `profile show` tells the two apart. The number of games is only that of
  games started by Ferrite.
- It is kept in `<root>/play-time/<profile>`, one line for each game and the
  time from another launcher in a file of its own, and is no part of the
  profile's settings or git history. While a game runs it is written every
  30 seconds, so if Ferrite is killed (or stopped with Ctrl+C) that much can
  be missing, and what is played after it.

A profile stores the Minecraft version (or `latest-release` /
`latest-snapshot`), the mod loader and an optional pinned loader version,
the game directory (`instance`: its own, `instances/<id>` at first, `shared`: the
launcher-wide `game`, or a path), the Java (`auto`, a Java version such as
`21`, or a path) and whether a runtime may be downloaded, changes to the
version's libraries, maximum and initial memory, window size, extra
JVM and game arguments, the account to play as, the tab its page in
the desktop app opens on, and whether that page goes to the game's log
when the game is started (it does by default). On `edit`, only the
flags given change; `default` resets a value (`--memory default`,
`--account default`), `--loader none` removes the loader and
`--loader-version latest` unpins it. Profiles are found by id or by name
(ignoring case).

Groups only sort the profile list, in the window's sidebar and in
`ferrite profile list`: a profile runs the same in any group. A profile is
in one group or in none. A group needs no setting up: it begins with the
first profile put into it and is gone when the last one leaves. Names that
differ only in case are the same group. The group is kept in the profile's
own file, and a copy of a profile starts in the same group. Renaming a
group to the name of another one is refused.

A profile can have an icon, which the window shows wherever it names the
profile: a symbol on a coloured tile (`--icon swords:red`) or a picture.
A picture is chosen in the window, from the profile's own modpacks, mods,
packs and worlds or from a file, and is copied into `profile-icons` under
the data directory, so that it stays when the mod is removed. Without an
icon the first letter of the name shows. A copy of a profile starts with the
same icon.

The list is sorted by itself (`ferrite profile list` by name, the window's
sidebar by when a profile was last played) until a profile is put
somewhere, with `ferrite profile order move` or by dragging it in the
window. From then on the profiles stay in that order everywhere, also when
one is played: a new one comes last, a copy after its original, and one
that is put into a group last there. The groups are sorted by name until one
of them is put somewhere, with `ferrite profile group move` or by dragging
it; from then on new groups come last. The order is kept in `profiles/_order.json`, and `ferrite
profile order reset` gives it up.

Each profile is a file `profiles/<id>.json` under the data directory. The
selected profile is kept in `profiles/_state.json`, and the default memory in
`profiles/_defaults.json`. The id comes from
the name when the profile is created and never changes, so renaming a
profile keeps its files. Front ends use the same data through
`ferrite-launcher`: `Launcher::profiles()` returns the store,
`LauncherConfig::apply_profile` takes over a profile's settings and
`Launcher::prepare_profile` installs its version and loader.

The game folder of a profile can be renamed in the file manager, also
while Ferrite is open: Ferrite finds it again by itself, and its worlds,
mods, settings and git history go on as before. That holds for a
profile's own folder in `instances`, and for a custom one that stays in
the same parent folder. A folder put back there from a backup is found
too. The profile keeps its name and id.

Ferrite finds the folder by a small file in it, `.ferrite/profile_id`,
with the profile's id and nothing else (one id on each line when several
profiles chose the same custom folder). It is written when Ferrite reads
the profile, and again when it is missing, also into custom folders. It
is part of the git history, so a clone put into `instances` is found by it
too. A copy or a clone of a folder has the same id, so Ferrite also
remembers in `profiles/_folders.json` where the folder was and the number
the file system gives it, to tell it from its copies. When the folder
itself is gone and one copy is left in `instances`, that one is used.

When it is not certain which folder it is, Ferrite asks instead of
guessing: when the folder is gone (deleted, or moved elsewhere), when
several copies of it are left, or when another folder was put in the place of
a renamed one. Until that is settled the profile does not start, and no
folder is made, changed or deleted. The page of the profile shows the
folders it could be, with their worlds and mods; on the command line:

```sh
target/release/ferrite profile folder "Modded 1.21"                      # the folder, or what it could be
target/release/ferrite profile folder "Modded 1.21" --use "Backup copy"  # this one from now on
target/release/ferrite profile folder "Modded 1.21" --use /games/modded  # moved out of `instances`: a custom folder now
target/release/ferrite profile folder "Modded 1.21" --new                # a new, empty one; the others stay
```

Everything that Ferrite keeps in a profile's folder for itself is in
`.ferrite/` there; all else in the folder belongs to the game, its mods and
you. Which of these exist depends on what the profile uses:

| In `.ferrite/` | What it is |
|---|---|
| `profile_id` | The id of the profile, to find a renamed folder |
| `mods.json`, `packs.json` | The mods, resource packs and shaders Ferrite installed. Without them, those files count as added by hand |
| `modpack.json` | The modpack the profile came from, and its files that are still missing |
| `added_modpacks.json` | The modpacks that were added to it later |
| `dependency-overrides.json` | What Ferrite wrote into the loader's own file for overrides |
| `profile.json` | A copy of the profile's settings, for the git history |
| `sandbox/` | The home, temp and library folders of a sandboxed game |

A server's folder has a `.ferrite/` too, with `server.json` (what is
installed), `server-setting.json` (a copy of its settings, for its git
history) and the `mods.json` of the server's own mods. A file that is being
written is called `*.ferrite-part` for that moment and lies beside the file
it becomes, which can be on another disk. The `.gitignore` of a git history
is at the top of the folder, because git reads it there.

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

To learn the version of a Java, Ferrite runs it once and keeps the answer
in `<root>/cache/java.json`; later launches run it again only when its
files changed. The desktop app also does this in the background once its
window is open, so that the first launch does not have to wait for it.
Deleting that file makes Ferrite ask every Java again. `ferrite java`
always asks.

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
target/release/ferrite launch 1.21.1 --sandbox-files on --no-real-token --offline Steve
target/release/ferrite profile create "Untrusted pack" 1.21.1 --loader fabric --sandbox-files on --no-real-token
target/release/ferrite profile edit "Untrusted pack" --sandbox-network blocked
target/release/ferrite profile launch "Untrusted pack" --sandbox-network allowed   # override once
```

There are three settings, and none depends on another:

| Setting | Choices |
| --- | --- |
| `--sandbox-files` | `on`: your files and other programs are kept from the game. `off`: it can open and do what you can |
| `--sandbox-network` | `allowed`: the game connects directly, and nothing is in between. `rules`: it follows [rules](#rules-for-the-network), which takes a little time. `blocked`: it has no network |
| `--no-real-token`, `--real-token` | whether the account's access token is kept from the game, from Minecraft 1.16 on ([The token and the game](accounts.md#the-token-and-the-game)) |

With all three open, the game runs like with any other launcher, and nothing
of the sandbox is used.

- With `--sandbox-files on` the game can read and write only its game
  directory, read (but not change) the shared `versions`, `libraries` and
  `assets` directories and its Java runtime, and use the system files,
  devices and display, audio and GPU connections a game needs. Your home
  directory, other profiles, `accounts.json` and other programs' data are out
  of reach, and so are the other programs themselves. It gets a clean
  environment (no tokens or keys from your shell) and private `HOME`, temp
  and native-library directories under `<game dir>/.ferrite/sandbox/`.
- With `--sandbox-network blocked` the game cannot open network connections
  (IPv4, IPv6 and other non-local sockets). Singleplayer works; online
  servers, LAN worlds, skins and Realms do not.
- **With `--sandbox-files off`, the other two are weaker.** A mod that is made
  for it can then change the profile's settings in Ferrite's own files, have
  another program connect for it, and read the saved account. They still stop
  mods that do nothing of the kind.

New profiles start with the files and the token kept from the game and an allowed
network on Linux, when the computer can enforce it (`ferrite sandbox` says
so), and with everything open on Windows, macOS and Linux without Landlock: 3D
graphics and sound in the sandbox of Windows and macOS have not been tried on
real machines yet. This counts for every way a profile is made (`profile
create`, a template without a setting of its own, a modpack, a profile copied
from another launcher). Things that need a service of the desktop stop working
when the files are kept from the game, such as mods that show the game in
Discord ([limits](limitations.md#stage-1d-game-sandbox)).

Until December 31, 2026 there was one level in place of the three settings.
Profiles, templates and `--sandbox <level>` with one still work:

| Level | Files | Network | Token |
| --- | --- | --- | --- |
| `off` (or none) | open | allowed | given |
| `filesystem` | kept | follows rules if the profile has some, else allowed | kept, unless the profile hands it over |
| `strict` | kept | blocked | the same |

An older Ferrite that opens a profile with the new settings takes the level
that protects at least as much: `strict` where the network is blocked,
`filesystem` where anything else is kept from the game.

A game that your files are kept from can still use folders that you choose, such as one
with schematics or a folder for screenshots, read-only or to write to:

```sh
target/release/ferrite profile edit "Untrusted pack" --sandbox-folder ~/Schematics \
    --sandbox-folder-rw ~/Pictures/Minecraft
target/release/ferrite profile edit "Untrusted pack" --clear-sandbox-folders
```

The flags replace the list; the Sandbox tab of the window has the same.
The home folder, a folder above it, the root of a drive and anything that
holds Ferrite's data (with the accounts and the other profiles) or is in it
are refused. A folder of the list that is not there stops the launch. The
server of a profile does not get them.

#### Rules for the network

On Linux, and on Windows once a setting is on
([below](#rules-for-the-network-on-windows)), rules can say what the game may
connect to. A new rule makes an allowed network one that follows rules; with
`--sandbox-network allowed` or `blocked` the rules stay in the profile and count
again after `--sandbox-network rules`:

```sh
# Everything but some addresses
target/release/ferrite profile edit "Untrusted pack" --sandbox-block stats.example.com
# Only some addresses
target/release/ferrite profile edit "Untrusted pack" --sandbox-others block \
    --sandbox-allow mc.example.com --sandbox-allow "*.modrinth.com" \
    --sandbox-allow https://api.example.com/v2
target/release/ferrite profile edit "Untrusted pack" --clear-sandbox-rules
```

A rule is about `[https://|http://|tcp://]HOST[:PORT][/PATH]`:

| Rule | What it is about |
| --- | --- |
| `example.com` | everything at that name, with every protocol and port |
| `*.example.com` | every name below it, but not itself |
| `mc.example.com:25566` | one port |
| `https://example.com` | encrypted web connections (port 443 unless there is another in the rule) |
| `https://example.com/api` | only `/api` and what is below it |
| `example.com/api` | the same, encrypted or not |
| `203.0.113.7`, `localhost` | an address, this computer |

`tcp://` stands for everything that is not a web connection, such as the
game's own servers. Of the rules about an address the narrowest counts, and
of two as narrow the one that blocks. `--sandbox-allow` and `--sandbox-block`
replace the list, and `--sandbox-others` says what happens without a rule.
The game's own services stay reachable unless a rule blocks them
(`sessionserver.mojang.com`, `api.minecraftservices.com`, `api.mojang.com`,
`textures.minecraft.net`), so joining servers and skins work. So does the
part of Ferrite that keeps the account's token.

Rules that change count within a second for a game that runs, for its new
connections. Another choice for the network itself counts at once only where
something is around the game that can follow it, and otherwise from its next
start; the Sandbox tab says which while the game runs
([limits](limitations.md#stage-1d-game-sandbox)). The one exception is the first rule about a path of an `https`
site: until the next start that site is blocked.

To follow a rule about a path of an `https` site, Ferrite opens the
encryption of that site, with a certificate that only this game trusts. With
`--sandbox-https-paths off`, or **Never open encrypted connections** in the
Sandbox tab, it never does:

```sh
target/release/ferrite profile edit "Untrusted pack" --sandbox-https-paths off
```

The game then gets no certificate, and Ferrite sees only the names of the
sites. Rules about a path of an `https` site stay in the list but are off, and
no new ones can be added; a rule such as `example.com/api` counts for `http`
only. A site with such a rule is blocked as a whole over `https`, unless all
the rules about it allow it: allowing one path does not open the rest, and a
path that was blocked does not become reachable. This counts within a second
for a game that runs. After `--sandbox-https-paths on` such rules count again,
but a game that was started without the certificate has to be started again to
reach these sites.

With `--sandbox-others block` only TCP goes through on Linux, so mods with
voice chat over UDP stop working, and so does all else that no rule allows,
such as update checks. How the rules are followed, and what they cannot see,
is in the [limits](limitations.md#stage-1d-game-sandbox). On macOS, a profile
whose network follows rules does not start yet.

#### Rules for the network on Windows

Windows lets only an administrator put such rules in place. Turn on
**Settings > Network rules on Windows** in the window. Windows then asks for
an administrator's permission, and Ferrite installs a small service. Windows
asks once more when you turn the setting off, which removes the service.
Without it, a profile whose network follows rules does not start, and neither
does one with a blocked network and open files. Everything else works as
before.

All rules above work then, also about all names below one and about a path of
an `https` site, and the log has the game's connections. Two things differ:

- UDP goes by address only: a rule about a name counts for the addresses that
  Ferrite finds for it, and rules with `*.` or a path do not count for UDP.
- The game can look up any name, also of a site that is blocked. The
  connection to it is what gets blocked.

The service uses [WinDivert](https://reqrypt.org/windivert.html), a signed
driver that comes with Ferrite. Some antivirus programs warn of it, because
other programs use it for harm. It is loaded while the setting is on.

What a sandboxed game of a profile tried to reach outside its own folder is
kept, the latest first, with how often and whether it was let through:

```sh
target/release/ferrite profile sandbox-log "Untrusted pack"            # folders, then network
target/release/ferrite profile sandbox-log "Untrusted pack" --refused
target/release/ferrite profile sandbox-log "Untrusted pack" --clear
```

The first time that something is refused also shows in the output and on the
Log tab, in a line that starts with `Sandbox: refused`. On Windows and macOS
the log has only the files that the game itself says it could not open, from
the messages of Java, and on Windows also the connections of a game whose
network follows rules. A game that has an allowed network connects directly, so its
connections are not in the log, except on Linux while the files are kept from
it: there the sandbox starts each connection for the game, and then has no part
in it.
Files that the game may use anyway are left out on Windows and macOS when
something else than the sandbox kept them closed.

The Sandbox tab of the window has all of this: the three settings, the folders
and the rules under Settings, and under Access log what the game tried, with the
setting for each thing beside it.

A sandboxed game may write to its game directory, and so to its `mods`
folder: a mod could change the other mods there, or add one of its own to
stay after it was removed. Before a sandboxed game of a profile starts,
Ferrite notes what is in `mods` and keeps a copy of each file under
`<data dir>/mod-guard/` (once for each content, for all profiles). After the
game exits it looks again, and says what was changed, added or removed, in
the output and on the Log tab. Then:

```sh
target/release/ferrite mod restore --profile "Untrusted pack" --check   # what would change
target/release/ferrite mod restore --profile "Untrusted pack"           # put it back
```

Changed and removed files come back from the copies; added files are moved
to `<data dir>/mod-guard/taken-out/<profile>/`. The Log tab has a button for
the same. Files you change in `mods` yourself while the game runs are listed
too; the next launch takes what is there as the new start.

The files are kept from the server of a profile too, except on Windows. The
setting for the network is about the game only.

The sandbox is applied by the launcher when it starts the game, with no
extra program to install: Landlock and seccomp on Linux, the system
`sandbox-exec` on macOS, an AppContainer on Windows. On Linux,
[bubblewrap](https://github.com/containers/bubblewrap) (the package
`bubblewrap` of your distribution) is used on top if it is installed: other
files and programs are then not only out of reach but not there for the
game. `FERRITE_BWRAP=off` goes without it, and `FERRITE_BWRAP=<path>` uses
another `bwrap` than the one in `PATH`. If what is asked
for cannot be applied, the launch fails with a message; it never
silently runs unconfined. See
[the sandbox limits](limitations.md#stage-1d-game-sandbox) for what
they do not cover.

Mods (for profiles with a mod loader):

```sh
target/release/ferrite mod search sodium                    # Modrinth, selected profile
target/release/ferrite mod search jei --source curseforge --profile "Modded 1.21"
target/release/ferrite mod versions sodium                  # fitting versions, newest first; --incompatible lists all
target/release/ferrite mod add sodium lithium               # newest release + required dependencies
target/release/ferrite mod add curseforge:jei --channel beta
target/release/ferrite mod add modrinth:sodium --version <version-id> --dry-run
target/release/ferrite mod add ~/Downloads/sodium.jar       # a jar you have (see below)
target/release/ferrite mod project add ~/dev/my-mod         # a mod that you write, built for you (see below)
target/release/ferrite mod list                             # --json for scripts
target/release/ferrite mod update --check                   # then without --check to apply
target/release/ferrite mod update sodium                    # only this one, and what does not fit it then
target/release/ferrite mod change sodium --version 0.6.0    # put that one in place, newer or older
target/release/ferrite mod undo                             # back to the mods from before the update (see below)
target/release/ferrite mod off sodium                       # keep it, but do not load it; `mod on` loads it again
target/release/ferrite mod remove iris                      # --with-unused also removes Sodium
target/release/ferrite mod check                            # requirements of every jar in mods/
target/release/ferrite mod check --profile "Modded 1.21" --json
target/release/ferrite crash                                # why the last game crashed (see below)
target/release/ferrite mod culprit find                     # which mod is behind a problem (see below)
target/release/ferrite mod export                           # <profile>.mrpack, a Modrinth mod list
target/release/ferrite mod export --format curseforge -o mods.zip
target/release/ferrite mod import friends.mrpack --dry-run  # add a list's mods to the profile
```

Mods are looked up for the profile's Minecraft version and loader
(`latest-release` is resolved through the version manifest first), so
search results and the picked file always fit the profile, unless
`--incompatible` also lets versions for others in. A project is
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

**A jar you have** is added by its path, which has to end in `.jar`. It is
copied, so yours stays where it is.

- Modrinth, and CurseForge with an API key, are asked which mod it is, by
  its contents and not by its name. A mod that one of them knows is from
  then on like a downloaded one, with updates and other versions. One that
  neither knows counts as added by hand. What it needs is added in both
  cases.
- When the same mod is there already, that jar makes way, also one that you
  put there by hand; `mod undo` brings it back. The very same file is not
  added twice, but one that you put into the folder yourself is recorded if
  a source knows it.
- A file that is no mod, one for another loader, and one that by its own
  word does not run with the Minecraft version are told with the reason, and
  then nothing is added at all. If the mod has a version that fits, it is
  named. `--incompatible` adds a mod for another game all the same.
- Of several files with the same mod, the newest one that fits is added.

**A mod that you write** can be in a profile as its project, and Ferrite
builds it. You give the folder of the project, the command that builds it and
where the jar is then:

```sh
target/release/ferrite mod project add ~/dev/my-mod                       # Gradle and Maven: both are filled in
target/release/ferrite mod project add ~/dev/my-mod --command "./gradlew :fabric:build" --jar "fabric/build/libs/*.jar"
target/release/ferrite mod project list                                   # whether each changed since its build
target/release/ferrite mod project build                                  # now, changed or not; or only the ones you name
target/release/ferrite mod project set my-mod --jar "build/libs/my-mod-*.jar"
target/release/ferrite mod project set my-mod --auto-build false
target/release/ferrite mod project remove my-mod                          # with its jar; the project stays as it is
```

- **When it is built by itself:** before the game and before the profile's
  server starts, if the project is in git and its files are not the ones
  that the jar was built from. Changes that are not committed count, and so do new
  files, unless `.gitignore` names them; a commit that changes no file does
  not. Nothing is built while you only edit. `mod project list` and the Mods
  tab show what changed.
- **Without git**, or with `--auto-build false`, only `mod project build` and
  the hammer in the Mods tab build it.
- **When the build fails**, the jar from before stays and the game does not
  start, so that you never test old code without knowing. The end of the
  build's output says why. `profile launch --no-build` and `server start
  --no-build` start with the jars that are there.
- **Which jar:** `*` stands for any text in a name, and a folder alone for any
  jar in it. Jars with the source, the documentation or the unfinished mod
  (`-sources`, `-javadoc`, `-dev`) are passed over. Of several, one that this
  build wrote counts, or else the newest. When that leaves more than one,
  nothing is put in and they are named, for you to say it more exactly.
- **In the mods folder** the new jar takes the place of the old one, also when
  its name has another version in it. The first build adds what the mod needs
  from Modrinth or CurseForge, as for a jar that you have, and the copy of the
  mod that was there makes way. A project that is switched off stays off, and is
  not built by itself.
- **The command** runs in the folder of the project, with `sh` or on Windows
  with `cmd`. `./gradlew` works on both. It runs as you and outside of the
  sandbox, so add only projects that you trust. It is kept with the profile in
  Ferrite's own folder (`mod-projects/`), where neither the game nor a git
  history nor a modpack can put one in or change it. Copies of the profile,
  templates and exported lists do not have it. A project in a folder that a
  sandboxed game may write to is refused.

**A mod that is switched off** keeps its jar, with `.disabled` behind the
file name, as other launchers do it; the loaders pass over such files. When
other mods need it, `mod off` says so and changes nothing: `--with-needed`
switches those off too, `--only` just this one. `mod on` does the same with
the mods it needs. Mods that are off are updated like the others and stay
off, are left out of the mods check, and the server does not get them.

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

The launcher records what it installed in `<game dir>/.ferrite/mods.json`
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
newest version, also after the profile's Minecraft version changed. That is
a release, unless `--channel beta` or `alpha` lets others in, also for a mod
of which a beta is installed. A mod never goes back to an older version by
itself. Mods that came with a modpack are not updated one by one: the pack is
updated as a whole (see Modpacks below), and `mod change` moves one of them
alone.

`mod change <mod>` puts another version of an installed mod in place, a newer
or an older one, by its number or id, and the newest without `--version`. A
version for another Minecraft version or loader has to be let in with
`--incompatible`; the game may not start with it.

`update <mod>` updates only the mods you name. Before that it runs the mods
check on the `mods` folder as it would be then. When a new version does not
work with another installed mod, because it needs a newer one or breaks it,
and an update of that one settles this, it is made too and named. Errors
that no update settles are printed as a `warning:`; `--check` shows all of
this and changes nothing.

An update can be undone when the game fails with it:

```sh
target/release/ferrite mod undo --check   # only shows what would change
target/release/ferrite mod undo
target/release/ferrite mod redo           # makes the update again
```

- **Undoing** puts the old jars back and takes out the mods that came with
  the update. Nothing is downloaded, because `update` keeps the jars it
  replaces, and no git history is needed. Worlds, settings, resource
  packs and mods added since stay as they are.
- **Where it leads back to:** to before the last update. When the game did
  not run well after that one and you updated more mods, to before the
  first of them, so that you get the mods that worked.
- **It is never done by itself.** When the game crashes, or the mods check
  does not let it start, and mods were updated since it last ran well, the
  launch says so, and so does `ferrite crash`.
- **What changed since the update** is listed first: a mod you removed
  comes back if the update had changed it; one you added stays; a mod that
  came with the update stays when another one needs it now. A jar you
  replaced by hand is named and set aside: `mod redo` brings it back.
- **Warnings** name the worlds opened since the update (older mods may
  drop from them what only the newer ones know; copy such a world first),
  and mods that would then miss something.
- A jar of yours that took the place of an older copy of the mod counts as
  an update as well.
- The replaced jars are in `<root>/mod-updates/<profile>` until the next
  update, or until the profile is deleted.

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

When the game crashes, the launch ends with what is known about why. The
same can be asked for later:

```sh
target/release/ferrite crash                                       # the profile's last crash; --json for scripts
target/release/ferrite crash --file crash-2026-12-23_18.32.44-client.txt
```

- **"What the crash says"** stands in the crash report, in the log or in
  the mods' own files: a mod that failed to load, a mod that uses
  something another mod or this version of the game does not have, a
  change to the game that a mod could not make, mods the loader refused, a
  mod for a newer Java, no memory left, a full disk, Java refusing its
  options, no window, or Java itself crashing (with the graphics driver
  named when it was in there).
- **"What may be behind it"** is a guess: the mods whose code was running,
  the mod that adds the block or entity the game was working on, and a
  dependency override that lets mods run together that say they do not fit.
  A mod whose code was running is often not the one at fault.
- Under each cause stands what to try. Nothing is changed by itself.
- `--file` reads a report or a log from anywhere as one of the profile;
  names of mods come from the profile's `mods` folder.

When the crash does not say which mod it is, or something else is wrong,
`mod culprit` finds out by starting the game with parts of the mods:

```sh
target/release/ferrite mod culprit find                            # a crash while the game starts
target/release/ferrite mod culprit find --problem other            # you say after each start whether it is there
target/release/ferrite mod culprit find --problem other --world "New World" --keep create
target/release/ferrite mod culprit status                          # --json for scripts
target/release/ferrite mod culprit undo                            # take back the last answer
target/release/ferrite mod culprit forget
```

- **Your files stay as they are.** The game runs in a copy of the game
  directory (`<root>/culprit/<profile>/game`), which is brought back to
  the profile's state before each start. The profile's own mods, configs
  and worlds are only read. The copy has no world, unless `--world` names
  one; then each start gets a fresh copy of it, and opens it when the
  Minecraft version can. The copy is deleted when the search is done.
- **How many starts:** first with all mods, then with none, then with
  about half of the ones that may still be the cause, and last without
  the ones found. That is about 10 starts for 60 mods and 12 for 200.
- **Requirements are kept.** A mod is only tried together with what it
  requires, as the mods check sees it, dependency overrides included. For
  a requirement no mod declares, say `--needs mymod=cloth-config`. A start
  that cannot be told (answer `?`) is worked around.
- **Several mods.** When the problem needs two or more mods together, all
  of them are named. When several mods each cause it, the search goes on
  until it finds a set of mods that is free of it.
- **`--problem start-crash`** (default) needs nobody: a crash counts as
  the problem when its cause is the one seen with all mods in, and a game
  that has got to its title screen is closed. A crash with another cause
  is asked about, once.
- **`--problem other`** asks after each start. Answer while the game runs
  (this closes it) or after closing it yourself. A crash like one you
  have answered about is answered the same way.
- **`--keep`** names mods that stay in all the time, because the problem
  cannot be seen without them.
- **Stopping:** answer `p`, or press Ctrl-C. `mod culprit find` goes on
  with the start it was at. When mods were added, removed or updated in
  the meantime it says so, and `--start-over` begins anew.

Nothing is removed from the profile in the end; that is up to you.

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
`<game dir>/.ferrite/dependency-overrides.json` and taken out again at the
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
recorded in `.ferrite/packs.json` there, so `update` and `remove` know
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

From other launchers (each profile there becomes one here):

```sh
target/release/ferrite migrate list                              # what the launchers on this computer have
target/release/ferrite migrate copy "My world" --dry-run         # what would be copied, and what not
target/release/ferrite migrate copy "My world" "Fabric 1.21"     # copy these two
target/release/ferrite migrate copy --all --from prism           # all that Ferrite can run, of one launcher
target/release/ferrite migrate copy "Old Forge" --without-mods   # a loader that Ferrite does not support
target/release/ferrite migrate copy "Quilted" --with-fabric      # Fabric in the place of Quilt
target/release/ferrite migrate copy "My world" --only worlds,settings
target/release/ferrite migrate copy Pack --folder /mnt/games/Pack --version 1.21.1
target/release/ferrite migrate look-up --profile "My world"      # ask again where its mods are from
target/release/ferrite migrate play-time                         # add the play time to profiles copied before
```

Ferrite looks for the official launcher, Prism Launcher (and PolyMC),
MultiMC, CurseForge, the Modrinth App, ATLauncher, GDLauncher and Pandora
Launcher in their usual places. `--folder` takes any other place: the folder of a launcher, of
one of its profiles, or a game folder such as `.minecraft`.

- Everything is copied: worlds, mods with their settings, resource packs and
  shaders, options and the server list, screenshots, and what else is in the
  folder. `--skip` and `--only` choose among `worlds`, `mods`, `packs`,
  `settings`, `screenshots` and `other`. Logs, caches and the launcher's own
  files stay.
- The Minecraft version, the loader and its version, the memory, plain Java
  tuning, the window size and the group come along. What does not is listed.
- How long it was played comes along from Prism Launcher, MultiMC,
  CurseForge, the Modrinth App, GDLauncher and Pandora Launcher. The
  official launcher and ATLauncher do not keep it. `migrate play-time` adds it to profiles that
  were copied without it; when you played on in the other launcher, it adds
  what came since.
- A modpack of Pandora Launcher, which is one file there, becomes its mods,
  and one item in the list of mods: it can be switched off or removed as a
  whole. Mods that were off by themselves stay off.
- Nothing of the other launcher is changed, and accounts are not taken over.
- A copy that fails or is cancelled leaves nothing behind. The space on the
  disk is checked first.
- Close the game before. The other launcher can stay open.
- A profile that was copied before is marked in the list. Copying it again
  makes a second profile.

[Limitations](limitations.md) has the details, and which versions of the
launchers this was checked against.

Modpacks (as a new profile, or added to one):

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
recommends: the default for all profiles when that is as much, otherwise an
amount of its own, though not more than three quarters of the computer's
memory. Into that (empty) game directory it downloads every file the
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
  `.ferrite/mods.json`, so `ferrite mod list`, `update` and `remove` work
  on them like on mods added with `ferrite mod add`. For Modrinth
  packs they are found by their SHA-1; when Modrinth cannot be asked, the
  pack is installed anyway and the mods count as added by hand.
- Resource packs and shaders that Modrinth or CurseForge knows are
  written to `.ferrite/packs.json` the same way (for Modrinth packs found
  by their SHA-1), so `ferrite resourcepack` and `ferrite shader` list
  and update them. Which of them are on is left to the pack's own
  `options.txt` and shader settings.
- `.ferrite/modpack.json` in the game directory records the pack (name,
  version, source, loader, files) for `modpack status`.

**In a profile that exists**, or for its server:

```sh
target/release/ferrite modpack search adventure --profile "My world"        # only packs that fit it
target/release/ferrite modpack add modrinth:fabulously-optimized --profile "My world" --dry-run
target/release/ferrite modpack add modrinth:fabulously-optimized --profile "My world"
target/release/ferrite modpack off "Fabulously Optimized" --profile "My world"
target/release/ferrite modpack on "Fabulously Optimized" --profile "My world"
target/release/ferrite modpack remove "Fabulously Optimized" --profile "My world"
```

- `modpack search` looks on Modrinth, or on CurseForge with `--source
  curseforge`. The address of a pack's page finds that pack.
- A pack can be added when it is for the profile's Minecraft version and
  mod loader. Mods and files that are there already stay as they are, also
  when they are off or of another version.
- `modpack off` switches all mods of the pack off. Those that mods outside
  of the pack need stay on, unless `--with-needed` switches the others off
  too. `modpack on` leaves those off that were off by themselves before.
  Resource packs, shaders and settings of the pack are not touched.
- `modpack update` puts a newer version of the pack in place, see below.
- `modpack remove` takes the pack's mods and files away, but not a file
  that was changed since, a mod that others need or one that another pack
  has too. `--dry-run` names them. When the profile was made from the pack,
  the pack's settings stay, because nothing says which of them you changed.
- With `--server` all of them are about the packs of the profile's server.
  It gets the pack's server files and no mods that only run in the game.

**To a newer version of the pack:**

```sh
target/release/ferrite modpack update --check               # what is newer, and what would change
target/release/ferrite modpack update                       # all packs of the profile
target/release/ferrite modpack update "Fabulously Optimized" --version 12.2.0
target/release/ferrite modpack undo                         # back to the version from before
target/release/ferrite modpack redo                         # and there again
```

- What the pack brought is updated, added and removed: mods, resource packs,
  settings and other files. The loader version of the profile follows when it
  still was the pack's.
- **What you did stays.** A mod that you moved to another version, switched
  off, removed or added stays that way, and so does every file that is not as
  the pack left it. To know which these are, Ferrite downloads the version
  that is there once more and compares. `--take-mods` and `--take-files` take
  the pack's instead. `options.txt`, the server list and worlds are never
  replaced.
- A mod that the new version dropped stays when a mod of yours needs it.
- Everything is downloaded before the first file changes. When something
  fails or is cancelled, nothing has changed.
- Files that have to be downloaded by hand are listed as for `import`.
- A version for another Minecraft version or loader is not put into the
  profile. `--incompatible` tells about it, with the command that makes a new
  profile of it.
- A pack that was added from a file cannot be looked up.
- `modpack undo` puts back what the update replaced and removed, without a
  download. What you changed since stays. The last update is kept, in
  `<root>/mod-updates/<profile>`.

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

```sh
target/release/ferrite modpack fill --profile "My Pack" --watch
```

With `--watch` the command stays until nothing is missing and puts each
file in place when its download is finished. The window does this by
itself: while Ferrite is open and any profile misses such files, it looks
into the Downloads folder every two seconds, whatever page it shows.

- A download counts as finished when its SHA-1 is the published one, so
  one that is still running is never taken. For the rare file without a
  published SHA-1 the name and the size must be right and the file
  unchanged between two looks; without a size either, only `modpack fill`
  without `--watch` (in the window "Look in Downloads again") takes it.
- Files are copied. Nothing in the Downloads folder is moved, changed or
  deleted.
- One download goes to every profile that misses it.
- A file of yours at the place of a missing one is kept, and the list says
  so; `modpack fill` or "Look in Downloads again" replaces it.
- The window leaves a profile alone while its game or another job runs,
  and puts the files in place afterwards.
- The Downloads folder is the one the system names (on Linux
  `XDG_DOWNLOAD_DIR` in `~/.config/user-dirs.dirs`, on Windows also when it
  was moved to another drive). If your browser saves elsewhere, choose that
  folder with "Look in another folder…"; it is watched too until Ferrite is
  closed.

Profile templates (a starting point for new profiles):

```sh
target/release/ferrite template new "Fabric performance" --from "Modded 1.21"
target/release/ferrite template new Empty --loader fabric --description "Just a start"
target/release/ferrite template show "Fabric performance"
target/release/ferrite template add "Fabric performance" sodium lithium
target/release/ferrite template add "Fabric performance" --kind resource-pack faithful-32x --on
target/release/ferrite template remove "Fabric performance" lithium
target/release/ferrite template edit "Fabric performance" --memory 6144 --sandbox-files on
target/release/ferrite profile create "Old world" 1.20.1 --template "Fabric performance" --dry-run
target/release/ferrite profile create "Old world" 1.20.1 --template "Fabric performance"
target/release/ferrite template list                   # --json for scripts
target/release/ferrite template delete "Fabric performance"
```

A template holds a mod loader (Fabric, NeoForge or none), mods, modpacks,
resource packs and shader packs, and the settings a new profile gets (memory, JVM
and game arguments, sandbox settings, mods check). It holds no Minecraft
version and no files: each mod and pack is named by its project on
Modrinth or CurseForge. `--from` takes them from a profile: its loader,
the mods added on purpose (a mod only installed because another needs it
is left out and named), the recorded resource and shader packs with
which of them are on, and its settings. Jars and packs added by hand
cannot be named by a project and are left out with a note. A modpack goes in
as one item, unless it is off or came from a file; from a file its mods go in
one by one.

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

Straight into a singleplayer world:

```sh
target/release/ferrite profile launch "Modded 1.21" --world "New World"
```

A world is meant by the name of its folder in `saves` or by its name in
the game, which are often not the same: the second world called "New
World" is in the folder `New World (1)`, and renaming a world in the game
keeps its folder. When both fit different worlds, the folder wins; when
several worlds have the name, Ferrite asks for the folder. A world that is
not there is refused before the game starts, with the worlds there are.
This works from Minecraft 1.20 on (`--quickPlaySingleplayer`); older
versions have no way to open a world at the start, and Ferrite says so.
In the desktop app, the Worlds tab lists the worlds with an Open button.

Worlds you have as a zip file or a folder, such as a downloaded map or a
backup:

```sh
target/release/ferrite world add ~/Downloads/SkyIsland.zip ~/backup/"New World" --profile "Modded 1.21"
```

Each becomes a new world, copied into `saves`; what is there is never
written over, and a second world of the same name gets a folder such as
`New World (1)`. The world may be up to three folders down in the file, and
there may be several in one. A file is refused as a whole when a name in it
leads out of its folder. In the desktop app, drop them onto the profile.

Servers to join (the list of the game's Multiplayer screen):

```sh
target/release/ferrite multiplayer add play.example.org --name "Friends" --profile "Modded 1.21"
target/release/ferrite multiplayer list --profile "Modded 1.21"        # --json for scripts
target/release/ferrite multiplayer status --profile "Modded 1.21"      # ask them all: message, players, ping, version
target/release/ferrite multiplayer status play.example.org             # one, in the list or not
target/release/ferrite multiplayer edit Friends --address play.example.org:25570 --profile "Modded 1.21"
target/release/ferrite multiplayer move Friends 1 --profile "Modded 1.21"
target/release/ferrite multiplayer remove Friends --profile "Modded 1.21"
target/release/ferrite profile launch "Modded 1.21" --server Friends   # start the game and join
```

The list is the game's own file, `servers.dat` in the game directory, so
it is the same list in the game and in Ferrite, a modpack can bring one,
and profiles that share a game directory share it. A server is meant by
its name, its address or its number in the list; `profile launch
--server` also takes an address that is not in the list. Ferrite changes
only what you ask for: icons, your answer about a server's resource pack
and the addresses from Direct Connect stay (with a new address, the icon
and the answer of the old server go). The version before a change is kept
as `servers.dat_old`, as the game does. A file that cannot be read is
never written over.

`multiplayer status` asks the servers themselves, as the game's Multiplayer
screen does; the desktop app does it when the Multiplayer tab is opened. A
server sees your IP address then, and nothing else about you. The list of a
profile with a blocked network is not asked: the game can write that
file, and asking for a name in it would carry something out of a sandbox
that has no network.

Joining works from Minecraft 1.6 on: with Quick Play from 1.20
(`--quickPlayMultiplayer`), before that with the game's `--server` and
`--port`. A game with a blocked network cannot join. Change the
list while the game is closed: the game writes the file too.

This is about servers to join. The server that Ferrite runs for a profile
is `ferrite server`, next.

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
with `server mod add`, which takes jar files too, recorded in the server folder's
`.ferrite/mods.json`, and jars put there by hand) are never touched. The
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
`eula.txt`, the player lists, the mods, `.ferrite/server.json` (what was
installed) and a copy of the server's settings
(`.ferrite/server-setting.json`). The `.gitignore` written when it is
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
target/release/ferrite profile git log "Modded 1.21"                     # the commits, and what each changed
target/release/ferrite profile git show 1a2b3c4d                         # the same by name, with versions of mods
target/release/ferrite profile git restore 1a2b3c4d --check              # what going back would change
target/release/ferrite profile git restore 1a2b3c4d                      # mods, packs and settings go back
target/release/ferrite profile git restore 1a2b3c4d --world "New World"  # only this world goes back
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
copy of the profile's settings, written as `.ferrite/profile.json` into the
game directory before each commit (without the last-played time, which
changes on every launch). `enable` writes a `.gitignore` when the
directory has none, leaving out what changes on every start or what the
game rebuilds: `logs/`, `crash-reports/`, `debug/`, Fabric's `.fabric/`
cache, `.mixin.out/`, `.cache/`, `usercache.json`,
`usernamecache.json`, worlds' `session.lock`, the sandbox's
`.ferrite/sandbox/` and unfinished downloads. Edit that file to keep more
or less (for example add `saves/` to keep worlds out of the history). The
sandbox's folder is left out even when a `.gitignore` of your own does not
name it.

The git directory is `repos/<id>.git` under the data directory, not
`.git` in the game directory. The game may write to its game directory
(and does inside the sandbox), while git runs hooks and reads settings
from its git directory outside any sandbox; keeping it out of reach means
a mod cannot plant a hook or setting that runs when the launcher commits.
For the same reason a git repository inside the game directory is left out
of the history: git would follow the settings in it.
Use `ferrite profile git run -- <git arguments>` to run any git command on
the history (`diff`, `blame`, `gc`, ...).

`log` lists the commits, the newest first, with the parts each changed:
mods, resource packs and shader packs, settings (`options*.txt`,
`config`, `defaultconfigs`, `kubejs`, `scripts`), each world, other files
(screenshots, maps, the server list), and the profile's own settings.
`restore` goes back to one of them, given by its hash or the start of it.
The History tab of the desktop app does the same with **Go back**.

- **Nothing is lost.** What is not committed yet is committed first
  (`Before going back to ...`), and the result is one more commit (`Go
  back to ...`). No commit is changed or removed, so what was pushed stays
  valid. `restore` names the commit that holds how it was before; going
  back to that one takes it back.
- **Worlds stay unless you name them** (`--world`, or a tick in the app),
  because what was played in them since would be gone from the game. A
  world that was deleted since can come back in the same way. Worlds made
  since then always stay.
- **What goes back:** without a choice, mods, packs and settings. With
  `--mods`, `--packs`, `--settings`, `--world` or `--other` only those.
  Other files go back only with `--other`, which also removes the
  screenshots taken since.
- **The Minecraft version and the loader go back with the mods** when the
  profile has others now, because the mods would not run without them.
  Other settings of the profile, such as memory, stay.
- **Files that `.gitignore` leaves out stay as they are,** and are named
  when they are in the way. A world of which it leaves out region or
  `.dat` files cannot go back. `.gitignore` itself and the profile's id
  (`.ferrite/profile_id`) stay too.
- **A warning names the worlds played since then** that stay while the
  mods go back: older mods or an older Minecraft may lose things in them
  or not open them.
- It is refused while the game runs. The update that `mod undo` would take
  back is set aside while the mods are older than it.

For a server (`ferrite server git restore`), its world and its settings go
back. Its mods stay, because Install puts in those of the profile.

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
`Server`, and so do `Launcher::history_log`, `commit_changes`,
`plan_going_back` and `go_back`; `Launcher::server_history_before_start` and
`server_history_after_exit` commit around a server's run
(`ferrite_app::flows::server::run` calls them).
