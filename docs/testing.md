# Testing

```sh
cargo test --workspace        # unit tests; no network needed
bash tests/e2e/run.sh         # end-to-end launch against a local fake mirror
bash tests/e2e/offline.sh     # offline play only with a signed-in owner of the game
bash tests/e2e/token.sh       # what a sandboxed game can do with the account's token
bash tests/e2e/sandbox_rules.sh  # what it may connect to, and the log of what it tried
bash tests/e2e/mods.sh        # end-to-end mod commands against fake Modrinth/CurseForge APIs
bash tests/e2e/modpack.sh     # end-to-end modpack import against the same fake APIs
bash tests/e2e/modpack_update.sh  # updating modpacks against the same fake APIs
bash tests/e2e/migrate.sh     # copying profiles of other launchers from made-up folders
bash tests/e2e/packs.sh       # end-to-end resource pack and shader commands against the same fake APIs
bash tests/e2e/modlist.sh     # end-to-end mod list export and import against the same fake APIs
bash tests/e2e/skins.sh       # end-to-end skin and cape commands against fake Minecraft services
bash tests/e2e/kept_skin.sh   # a kept skin and cape put back before launches of the fake game
bash tests/e2e/skin_library.sh  # the skin library against fake Minecraft services
bash tests/e2e/templates.sh   # profile templates against the fake Modrinth API
bash tests/e2e/groups.sh      # sorting the profile list into groups, its order, and icons
bash tests/e2e/folders.sh     # game folders that got another name
bash tests/e2e/history.sh     # the commits of a git history, and going back to one
bash tests/e2e/server.sh      # profile servers against fake server jars and the fake APIs
bash tests/e2e/multiplayer.sh # the game's server list, and joining a server at start, with the fake game
bash tests/e2e/worlds.sh      # opening a singleplayer world at start, with the fake game
bash tests/e2e/culprit.sh     # finding the mods behind a problem, with the fake game
bash tests/e2e/crash.sh       # what Ferrite says about a crash, with the fake game
bash tests/e2e/undo.sh        # undoing an update of mods, with the fake game and the fake Modrinth
bash tests/e2e/mod_project.sh  # mods built from a project of the user's, with the fake game
bash tests/e2e/play_time.sh   # how long profiles were played, with the fake game
bash tests/e2e/all.sh         # all of the end-to-end tests, or the ones named after it
```

The end-to-end scripts build a debug `ferrite` and test that. Set
`FERRITE_E2E_BIN` to a program to test it instead, for example a release
build.

What they share is in `tests/e2e/common.sh`. `wait_for_server` waits until a
fake server answers, however long it takes to start. A test that fails ends
with what `ferrite` said last and the end of its servers' logs.

Unit tests that start a program of their own, such as a script in place of
`java`, write it with `ferrite_process::testing::write_script`. One written
with `fs::write` now and then fails to start on Linux ("Text file busy")
while other tests start programs.

GitHub runs these checks on Linux, macOS and Windows for every push; see
[Continuous integration](ci.md).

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

`tests/e2e/token.sh` starts a version of the fake game with a fake of
Mojang's library in it, which joins a server, changes the skin and sends the
token elsewhere, against `fake_services.py`. It checks what of that works in a
sandbox, with only chosen servers in reach, with the token handed over, with
only the token kept from it, with a version whose addresses cannot be changed, and
without a network.

`tests/e2e/sandbox_rules.sh` has the fake game open files and web addresses
of `fake_sites.py` on this computer, encrypted and not, with rules by
protocol, name and path, also ones that change while it runs, and with
`https` kept closed, and checks what reached the site and what is in the log.
It also allows all of the network and blocks it, before the start and while the
game runs, and does the same with open files.

`tests/e2e/windows.ps1` does some of both on Windows, with the packaged
command: the token stays with Ferrite, a profile with rules does not start
without the network helper, and with it, with Java 21 and 25, a rule about a
path of `https` is followed, one about all names below one too, and `https`
stays closed when it should, also for a game that runs. An allowed and a blocked
network are tried with the files kept and with open files. It installs the helper
as an administrator, puts a password into the Credential Manager and asks
`one.one.one.one` and `example.com`: it is for the CI, not for your computer.

`tests/e2e/run.sh` does the same for mod loaders: a fake Fabric meta service and a fake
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
and into `libraries`, a secret environment variable, a TCP connection
to the mirror, and the account's token in the keyring, which it asks for
over the session bus. The test launches it with the levels of older
versions, `off`, `filesystem` and `strict`, and checks each result. `ferrite-confine` also has unit tests that
apply real Landlock rules and the seccomp filter in a forked child, and
`crates/ferrite-confine/tests/runner.rs`: it starts itself as the game under
the sandbox's helper and tries sockets that it must not reach, and looks for
files and programs that it should not see. Where `bwrap` works it does all of
that twice, with bubblewrap and without; `FERRITE_TEST_BWRAP=1` makes it fail
where `bwrap` does not work.
`crates/ferrite-confine/tests/escape.rs` does the same on Windows and macOS:
as the game, it tries files, links, stored passwords, other programs, the
system's ways to start something, and the network. On macOS that needs
`cargo test`: in the sandbox that Nix builds in, macOS allows no other one.
With `FERRITE_TEST_JAVA_HOMES` (folders, separated as in `PATH`) it also
starts each of those Javas in the sandbox and has it make a temporary file
and find the real paths of others, as mod loaders do. One of them must be a
JDK. The Windows CI gives it Java 25.0.1, which needs such a path to start,
and the runner's Java 8, 17, 21 and 25.

The sandbox of Windows loads a small Java agent into the game
(`crates/ferrite-confine/java`). Its jar is in the repository, so that a build
needs no JDK. After a change of the source, run `compile.sh` there; with
`--check` it says whether the jar is what the source compiles to, which the CI
asks too.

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
CurseForge and one found nowhere; switches mods off and on, refused while others need
them, and updates one that is off; updates one mod of three by itself, then
one whose new version needs a newer version of another, which goes along, and
warns of a mod that the update would break; puts older, beta and incompatible
versions in place. It also runs `ferrite mod check` on a
jar added by hand that misses a mod, needs a newer Minecraft and breaks
an installed mod, in text and as JSON. It needs only python3 and cargo.

`tests/e2e/modpack_update.sh` updates packs of that server: a mod that was
changed, one that is off, one of the user's own and changed settings stay, and
the update is undone and made again, with everything as it was each time. It
also covers a version for another Minecraft version, a server that does not
answer, a pack from a file, one that was added beside other mods, and a
CurseForge pack with a file to download by hand.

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
browser); imports the CurseForge zip as a local file with that file
picked up from the Downloads folder right away; and runs `modpack fill
--watch` while the file arrives in pieces under another name, as with a
browser. It also searches for packs, switches one off and on with a mod that
was off before, and adds one to a profile that has some of its mods and
removes it again.

`tests/e2e/migrate.sh` makes folders as the official launcher, Prism
Launcher, the Modrinth App, CurseForge and Pandora Launcher have them, in a
home of its own, and uses the same fake server. It lists them, copies one with
a mod that the fake Modrinth knows and updates that mod, copies one with Forge
without its mods, one of Pandora with a modpack that it then switches off and
on, the rest in one go, one with a link followed, and one from a folder
that says nothing about its version; adds the play time to a profile that
was copied without it; refuses a copy that does not fit on the disk; and
compares every file, time and inode of the other launchers with
before. No sign-in may be in what was copied.
`crates/ferrite-migrate/fixtures/make_databases.py` makes the databases that
it and the unit tests read.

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

`tests/e2e/multiplayer.sh` uses the fake game and keyring of `run.sh`. It
edits a `servers.dat` like the game's (an icon, answers about a server, a
Direct Connect entry) and reads the result with NBT code of its own
(`servers_dat.py`), then launches the fake game into servers by name,
number and address and checks what it received: the Quick Play option,
also with Fabric, and `--server` and `--port` for a version without it. It
checks that a version from before 1.6 and a blocked network say that they
cannot join, and that a damaged list is left as it is. It also asks a
server of its own (`fake_status_server.py`) for its status, next to one
that is off.

`tests/e2e/worlds.sh` uses the same fake game and keyring. It writes worlds
like the game's (`level_dat.py`), two of them with the name of another
one's folder or the same name, and launches the fake game into them by
folder and by name, also with Fabric, with a blocked network and without a
profile, checking that the game received the folder. It checks what is
refused before the game starts: a world that is not there, a name that
several worlds have, a version from before 1.20, and offline play without
an owner of the game. It also adds worlds from zips and folders, one of them
twice, checks that both are there and can be opened, and that a world that is
the profile's already and a file that is no zip are refused.

`tests/e2e/culprit.sh` uses the same fake game and keyring. The fake game
is told which mods it has a problem with, alone or together, and crashes
with a report like the real one's or only prints a line; it also damages
the configs, worlds and jars it finds, as a real one may. The test lets a
crash at start be found without anyone answering, answers for a problem
that two mods cause together in a world, stops and goes on after each
answer, takes one back, keeps a mod in, adds a requirement no mod
declares, and checks after each search that not one file of the
profile's game directory changed. It checks the messages for a problem
that is not of the mods, for mods changed meanwhile and for mods that do
not go together.

`tests/e2e/crash.sh` uses the same fake game and keyring. The fake game
ends as the real one did: it writes the crash reports and prints the logs
in `crates/ferrite-process/fixtures/crash`, which Minecraft 1.21.1 wrote
with Fabric and NeoForge when small mods made it crash. The test checks
what is said after the launch and by `ferrite crash`, in text and as
JSON: a mod that does not fit another one, a guess with the way to the
search for the problem mod, a crash without a report, games that end with
exit code 0 after an error, a crash that tells nothing, a file from
elsewhere, and a game that ends well.

`tests/e2e/undo.sh` uses the same fake game and keyring, with the fake
Modrinth of `mods.sh`. It updates a mod, lets the game crash and checks
that the launch and `ferrite crash` name the way back, that `--check`
changes nothing, that going back works with Modrinth stopped and leaves
worlds and settings as they were, that the update can be made again, that
an update which worked is not blamed for a later crash, that the mods
check stopping the launch counts as failing too, and that deleting the
profile deletes the kept jars.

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

`tests/e2e/history.sh` starts no game. It makes a history with an update of
mods from the fake Modrinth, a world that was played and one that is new,
and goes back: it checks that a preview changes nothing, that worlds and
screenshots stay, that everything is as before after going forward again,
that one world goes back by itself, that nothing does while a Java program
holds that world's lock as the game does (`HoldLock.java`), and that the
Minecraft version goes back with the mods.

`tests/e2e/mod_project.sh` has a project whose "compiler" is a script that
packs a jar and writes down that it ran. It checks when it runs before the
fake game and when not (nothing changed, a commit alone, a change that is not
committed, a new file, a mod that is off, no git), that the new jar
takes the place of the old one, that a build that fails starts nothing and
leaves the jar, and that the command is neither in the game's folder nor in a
copy or a template of the profile. `tests/e2e/server.sh` does the same before
a server starts.

## The desktop app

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
