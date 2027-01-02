# Desktop app

`ferrite-ui` is the desktop window. It does everything the command does:
create, edit, copy and delete profiles (with the version check before
saving), install and play with live progress and the game's console, sign
in with Microsoft, add offline accounts once an owner is signed in, search and add mods, resource
packs and shaders with a plan to confirm first, check for updates, run the
mods check, find the mod behind a problem, set dependency and library overrides, import a Modrinth or
CurseForge modpack (including the files CurseForge does not allow to
download), import profiles from other launchers, start the game straight into one of the profile's worlds (the
Worlds tab), edit the game's server list, see who is on and join a server in one
click (the Multiplayer tab), choose for each profile the tab it opens on and
whether the page goes to the log when the game starts (the Advanced tab), choose what a sandboxed game may reach and see what it tried (the Sandbox tab), keep and push the git history, and run the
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
- **All profiles** (at the top of the sidebar) shows every profile as a
  card, group by group and by name: its Minecraft version, its loader, how
  many mods it has, when it was last played and for how long in all, and
  what happens while it is installed or played. Click a card to open the profile, or start and stop
  the game right there. The filter finds words in the name, the group, the
  version and the loader. The groups work as in the sidebar, by right-click
  or dragging, but are never folded here.
- **Rename a profile** by right-clicking it, in the sidebar or in All
  profiles, or on the Versions & Java tab of its page. Only its name
  changes: the game folder keeps its own, and a game that runs goes on. Two
  profiles cannot have the same name.
- **A profile's icon** shows wherever the window names the profile. Click it
  on the profile's page, or right-click the profile: a click takes a symbol
  in the color picked above them, or one of the pictures of its modpacks,
  mods, packs and worlds; a file works too (PNG, JPEG, WebP or GIF). A
  picture is copied, so it stays when the mod is removed. The symbols are
  from [Lucide](https://lucide.dev) (ISC license). Without an icon the first
  letter of the name shows.
- **Groups** sort the profile list in the sidebar. Right-click a profile
  (or use the folder button on its page) to put it into a group, a new one
  or none, or drag it onto the group's name; dropping it on "Profiles" at
  the top takes it out. Profiles without a group come first, then the
  groups by name, or in the order you give them: drop one on the name of
  another to put it in its place. Click a group to fold it, which is
  remembered; its "…" menu renames or dissolves it, and dissolving keeps
  the profiles. A group
  is there as long as a profile is in it.
- **Your own order:** drag a profile between two others, in the sidebar or
  in All profiles. A line shows where it will be, also in another group,
  and a long list scrolls when you hold the profile near its edge. Escape
  gives up. Until then the sidebar has the profiles played last at the top
  and All profiles sorts by name. From then on both keep your order,
  whatever is played: new profiles come last and a copy after its
  original. The button beside "Profiles" sorts automatically again.
- **Right-click** nearly anything for what can be done with it: profiles,
  groups, mods, modpacks, packs, worlds, servers, accounts, templates and
  what is in them, skins of the library, earlier states in the history,
  search results and jobs. The menus have what the buttons do, and a few
  things more, like opening the page of a mod on Modrinth or CurseForge,
  showing its file, or copying it to another profile. What asks first as a
  button asks first there too. A right click on the account in the sidebar
  changes to another one.
- **Drag** resource packs, multiplayer servers, accounts and the resource
  packs of a template to put them in another order. A resource pack that is
  dropped among those that are on is switched on, and one dropped on those
  that are off is switched off. Drag a mod, a pack, a world or a server to
  a profile to copy it there: like a file from outside, it replaces nothing
  without asking, and a mod for another version is looked up for the one
  the profile has. Drag a profile to "Templates" to save it as one. Nothing
  is removed by dragging, and Escape gives up.
- **New profile** starts from nothing (or a template), from a modpack or
  from another launcher; the tabs at the top of the dialog choose which.
  Looking at another tab keeps what was entered. A modpack file or a
  launcher's folder dropped on the dialog opens in its tab.
- **From another launcher** (a tab of New profile, and a link on the first
  page while there are no profiles) shows what other launchers on this
  computer have. Tick what to copy, and the next page says for each what
  becomes of it, what is not copied, and how much space it takes; the ticks
  below choose parts such as worlds or mods for all of them. "Choose
  folder…" looks anywhere else. The other launcher keeps everything. The
  time a profile was played there comes along when the launcher keeps it;
  for one that was copied without it, "Add its play time" in the list does
  that. See
  [Usage](usage.md) for which launchers and what is copied.
- **A modpack is one item** in the Mods tab. Its switch turns all its mods
  off and on; click it to see them, each with a switch of its own. "Add
  mods" has a Modpacks tab, for a profile, its server and a template, which
  searches Modrinth and CurseForge and takes the address of a pack's page or
  a file. What is in the profile already stays as it is.
- **Mods that you write** can be in a profile as their project: "Add mod
  project" in the menu beside "Add mods" asks for the folder, the command that
  builds it and where the jar is then, and fills in what is usual for Gradle
  and Maven. It is built at once, and again before the game or the server
  starts when git shows a change, committed or not. The hammer in the row
  builds it now. When a build fails, the game does not start, the jar from
  before stays, and the error is shown with "Build again" and "Start
  anyway". See [Usage](usage.md) for the details.
- **Read about a mod before adding it**: the searches for mods, modpacks,
  resource packs and shaders show the details of a result on the right: its
  description, pictures, license, versions and links to its page, source
  code, issues, wiki and Discord. Click another result to read about that
  one; only "Select" or "Choose" picks it. In a window narrower than 1000
  pixels the details take the place of the list, with "Back to the list".
  Links open in the browser. Pictures from sites other than Modrinth and
  CurseForge are left out until you click "Load them", because those sites
  would see that you look at the project.
- **The field above a list finds what is in it**: mods (also those in a
  modpack that is closed), resource packs, shader packs, worlds and the
  servers of the Multiplayer tab. Several words narrow it further.
- **Modpack files that must be downloaded by hand** go into place by
  themselves: click "Open page" for each, download it with the browser, and
  the list ticks it off. The list can be closed meanwhile; a note says what
  arrived, and the Mods tab opens the list again while something is
  missing. See [Usage](usage.md) for what is taken and what is not.
- **The log shows every line** of the running or last game, from the first
  one on, however long it gets. It follows the newest line. Scroll up to
  read, and it stays there; a button says how many lines came since and
  goes back to them. Long lines are read by scrolling sideways (Shift and
  the wheel, a touchpad, the arrow keys or the scrollbar). "Copy all" takes
  all of it, or the newest 256 MiB. The console in the Server tab is the same.
- **Select text of the log** with the mouse, across as many lines as you
  like: it scrolls on while you drag beyond the edge. A double click selects a
  word, a triple click a line, and Shift and a click go on to that place.
  Ctrl+C (Cmd+C on macOS), the right mouse button or "Copy selection" copies
  it, and Ctrl+A selects everything. New lines do not move what you select.
- **Open the logs of earlier games** with the list above the log. It has the
  files of the game's `logs` folder, also the compressed ones, with the day
  and time the game started, and the crash reports. Type a part of the date
  to find one. They are searched, selected and copied like the log of the
  running game. Before the first game since Ferrite started, the log of the
  last one shows. A log that a game still writes to goes on. When you press
  Play, the new game's log shows.
- **Search the log** with "Search" or Ctrl+F (Cmd+F on macOS). All lines are
  searched, not only those that show, and upper and lower case are the
  same. Enter goes to the next match, Shift+Enter to the one before, and
  Esc closes the search. The other lines stay, so what happened around a
  match can be read.
- **When the game crashed**, the log has a panel with what went wrong:
  the mod and the reason, what to try, and buttons to the tabs where that
  is done. "In the crash" marks what the crash itself says and "A guess"
  what only looks likely. When it does not say which mod it was, "Find
  problem mod" is the way on. See [Usage](usage.md) for what it can tell.
- **Choose the version of a mod** wherever one is added, updated or changed.
  Shown are the releases for the profile's Minecraft version and loader. "Beta
  and alpha versions" and "Incompatible versions" bring in the others. Both are
  remembered, and count for every mod in every profile: for what "Add mods"
  finds, for what counts as the newest version, and for updates. One for
  another Minecraft version or loader is marked, and a dialog says so before it
  is put in place.
- **Drop files onto a profile and they go where they belong**, whatever tab is
  open: mods, resource packs, shader packs, worlds (a zip or a folder) and
  modpacks, also several kinds at once. What a file is, is told by what is in
  it, not by its name. The page says that it takes files while some are over
  it. Afterwards a note says what went where, with a button to each tab; the
  open tab stays. A profile in the sidebar or a card on All profiles takes
  files too.
  - A dialog asks first when a file could be more than one thing, when a world
    was last played in a newer Minecraft version or one with its name is there,
    and for a modpack: as a new profile or, where it fits, into this one. A
    world always becomes a new one, beside those that are there.
  - A data pack belongs to one world, so it is named and left out.
  - Anywhere else in the window, a modpack opens New profile, and for other
    files Ferrite says where to drop them.
  - The server's own mods in the Server tab, and the dialogs that take files,
    keep what is dropped onto them for themselves.
- **Jar files on the computer** are added like that, or onto the server's own
  mods in the Server tab, or onto the "Add mods" dialog, or with "Add from
  file" there and behind the arrow of "Add mods". They are copied. A mod that fits is added at once, recognised by its
  contents, so that it gets updates if Modrinth or CurseForge knows it. In
  all other cases a dialog says what is up with each file before anything is
  copied, and what can be done: a mod for another loader or Minecraft
  version can be replaced with the version that fits, or added all the same;
  one that is there in another version is replaced; what the mods need is
  listed and downloaded with them; a file that is no mod is left out.
- **Newer versions** show in the Mods tab without asking for them: in green on
  the row of the mod, and as one line above the list. Ferrite looks when the
  list opens and the last look is more than half an hour ago; "Check for
  updates" looks at once. A click on the green version puts it in place. It
  fills as far as it is downloaded, and then moves up to where the old version
  was. Further ones that are clicked meanwhile follow by themselves. In the
  open list of updates, a click on the version chooses another one than the
  newest. A dialog asks first when more has to change (the new version needs a
  mod that is missing, or a newer version of another one) or when another mod
  would not work with it. A mod that would be updated along has a switch
  there: switched off, it is not updated and stays on, with the version it
  has. The dialog then warns of what would not work that way. "Update all"
  makes all but those that must be downloaded by hand.
- **Another version of an installed mod**, newer or older: click its version
  in the list. In "Add mods", mods that are installed have a button for it,
  "Installed" or "Update" with an arrow beside it; the versions show under
  the details, or when the pointer is on the button.
- **Modpacks are updated as a whole.** Newer versions are looked for of the
  pack, not of the mods in it; another version of one of them can still be
  chosen from its row. A click on the green version of the pack lists what
  changes and what stays as you have it: mods that you changed, removed or
  added, and settings that are not as the pack left them. For a version for
  another Minecraft version it offers a new profile instead. See
  [Usage](usage.md).
- **Undo update** (in the Mods tab, and in the log when the game failed
  after mods were updated) goes back to the mods from before the update.
  A dialog lists what changes first, with the worlds opened since. "Redo
  update" makes it again. Worlds and settings stay as they are. The update of
  a modpack has the same.
- **Find problem mod** (in the Mods tab, and in the log after the game
  crashed) starts the game again and again with parts of the mods. It
  asks what goes wrong: for a crash while the game starts nobody has to
  watch, and for anything else the Mods tab asks after each start whether
  the problem is there. The search can be paused, an answer taken back,
  and it goes on after Ferrite was closed. The game runs in a copy, so the
  profile stays as it is; the mods that were found can be removed right
  there. See [Usage](usage.md) for how it works.
- **A profile's game folder can be renamed** in the file manager, also
  while the window is open: Ferrite finds it when the window is used
  again. When it is not certain which folder it is, the page of the
  profile lists the ones it could be, and Play waits until one is chosen.
  See [Usage](usage.md).
- **One window**: starting Ferrite while it is open brings its window to the
  front, also when it is minimised or closed to the system tray. Only another
  data directory (`FERRITE_ROOT`) gets a window of its own. A copy that
  crashed is never in the way of the next start, and one that hangs is waited
  for for ten seconds. The `ferrite` command works beside the window.
- **Closing the window** quits Ferrite, unless **Settings > When the window is
  closed** says to stay in the system tray (on macOS the menu bar): while a
  profile runs, which is its game, its server or a search for a problem mod,
  or always. In the tray everything goes on, downloads and installs too. A
  click on the icon opens the window again, on the page it was on, and its
  menu has "Quit Ferrite", which asks first when that would end some work.
  When something fails meanwhile, such as a game that crashes, the window
  opens by itself and shows it. With "while a profile runs" Ferrite quits
  when nothing runs any more. GNOME shows no tray icons without the extension
  "AppIndicator and KStatusNotifierItem Support"; Settings says so, and
  closing the window quits there.
- **Play time**: a profile's page and its card tell how long it was
  played, up to the last game that ended. Ferrite measures it while the
  game runs. So when you close the window during a game, Ferrite goes on
  without it until the game has ended, and then quits; the git history is
  committed then, too. Starting Ferrite meanwhile brings the window back. A
  server is stopped first, and Ferrite waits until it has saved its world.
  [Usage](usage.md) says what is counted.
- **Discord**: while a game is played, the player's Discord profile says
  "Playing Minecraft", with the profile's name, the Minecraft version and
  how long it has been played (the newest game, when more than one runs),
  beside Minecraft's icon with Ferrite's small in its corner.
  **Settings > On Discord** shows the game and the profile (the default),
  only the game, or nothing. Without a game it shows nothing, unless the
  switch under it is turned on: then it says "Playing Ferrite" and "In the
  launcher" beside Ferrite's icon while Ferrite's window is open (not while
  only its icon is in the system tray). Ferrite itself tells the Discord
  app on the same computer, as its own Discord application
  (`ferrite_discord::FERRITE_APPLICATION_ID`); the game and its mods take
  no part, and a sandboxed game still cannot reach Discord. The icons are
  the pictures `minecraft` and `ferrite` under "Art Assets" of that
  application. The talking is done on a thread of its own: without Discord
  nothing waits, Discord is looked for again every 15 seconds while there
  is something to show, and one that was started meanwhile or restarted
  gets the presence within a minute. With "Show nothing" Ferrite does not
  talk to Discord.
- **Settings** (at the bottom of the sidebar) hold the memory of every
  profile without an amount of its own (kept in `profiles/_defaults.json`,
  where the `ferrite` command finds it too), the theme, what closing the
  window does, what Discord shows, the
  Microsoft client ID to sign in with instead of Ferrite's own (see
  [Accounts and sign-in](accounts.md#signing-in)), the CurseForge API key (kept in the OS keychain), the number of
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

## Installing

Each script builds the window and the command in release mode, then
packages them with the icon. Add `--no-build` (`-NoBuild` on Windows) to
package builds you already made.

| OS | Command | Result |
| --- | --- | --- |
| Linux | `packaging/linux/install.sh` | Installs `ferrite-ui`, `ferrite`, the `.desktop` entry and the icons into `~/.local` (`PREFIX`, `DESTDIR` and `--uninstall` are supported), so Ferrite appears in the desktop's app list |
| macOS | `packaging/macos/bundle.sh` | `dist/macos/Ferrite.app` and a zip of it; set `SIGN_IDENTITY` (and `BUNDLE_ID`) to sign with your Developer ID, otherwise it is signed ad hoc |
| Windows | `powershell -ExecutionPolicy Bypass -File packaging\windows\package.ps1` | A portable zip in `dist\windows`, and an installer when Inno Setup's `iscc` is on `PATH` (per user by default, Start menu entry, optional desktop icon) |

On Windows the icon is embedded into the `.exe` by `ui/build.rs`, and
release builds open no console window. See
[Stage 2: gpui UI](limitations.md#stage-2-gpui-ui) for what has not been
tried.

### With Nix

On Linux and on Macs with Apple silicon, the flake builds everything,
Rust included (Nix needs the `nix-command` and `flakes` features). With
[the binary cache](ci.md#using-the-cache) turned on, `main` is downloaded
instead:

```sh
nix run github:FerriteLauncher/FerriteLauncher   # start it without installing
nix build                    # in a clone: the window, the command and the icons in ./result
nix build .#cli              # only the command
nix flake check              # the unit tests of both workspaces
nix develop                  # a shell with Rust, clippy, rustfmt and the libraries
```

On NixOS the window finds the system's graphics driver. On other Linux
systems with Nix it does not, and no window appears: use `.#portable`
there, which has the same programs made to load the system's libraries
(`nix run .#portable`; see [Continuous integration](ci.md#trying-a-build)
for what it needs). Java downloaded by Ferrite does not start on NixOS
without `nix-ld`; choose an installed Java there.

The game opens some libraries by name while it runs, such as libXcursor
and libXi for its window on X11: without them the pointer stays visible in
the game and turning the view goes wrong under Xwayland. Ferrite from the
flake gives the game those that the system lacks, from `/nix/store`. Other
builds of Ferrite use the system's, and the Log tab says when one of these
two is missing.
