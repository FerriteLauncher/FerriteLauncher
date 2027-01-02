# Ferrite

<img src="assets/icons/ferrite.svg" alt="Ferrite icon" width="96" height="96">

Ferrite is an open-source launcher for Minecraft: Java Edition, written in
Rust. It has a desktop app and a command line tool that share the same
profiles.

**NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH
MOJANG OR MICROSOFT.**

## What it does

- **Profiles:** a Minecraft version, a mod loader (Fabric or NeoForge),
  memory, Java and other settings, with a game folder for each profile.
- **Mods and packs:** find, install, update and remove mods, resource packs
  and shaders from Modrinth and CurseForge, with their dependencies, and
  check for missing or incompatible mods before the game starts.
- **Crashes explained:** when the game crashes, see which mod it was, why,
  and what to try, as far as the crash tells; what is only a guess says so.
- **Any version:** choose which version of a mod to add, update to or go back
  to, with betas and incompatible ones on request.
- **Updates undone:** when the game fails after an update of mods, go back to
  the mods from before with one button. Worlds and settings stay as they are.
- **Problem mods:** when the game crashes or something is wrong, start it
  with parts of the mods until the ones behind it are found. This happens in
  a copy of the game folder.
- **Your own mods:** put the project of a mod that you write into a profile.
  Ferrite builds it, and builds it again before the game starts when git shows
  a change.
- **Modpacks:** search Modrinth and CurseForge, start a profile from a
  modpack or add one to a profile, switch it off as a whole, and update it
  without losing what you changed.
- **From other launchers:** copy profiles with their worlds, mods and
  settings from the official launcher, Prism Launcher, MultiMC, CurseForge,
  the Modrinth App, ATLauncher, GDLauncher or Pandora Launcher.
- **Skins and capes:** preview and change those of a signed-in account.
- **Sandbox:** keep the game and its mods away from the rest of your files.
- **Worlds and servers:** start the game straight into one of your worlds or
  a server, and edit the game's server list.
- **Drag and drop:** drop mods, packs, worlds and modpacks onto a profile, and
  they go where they belong, or drag them from one profile to another. A right
  click shows what can be done with nearly anything.
- **History and servers:** keep a profile in git, and run a server for it.

## Status

Ferrite is at an early stage, and there are no ready-made downloads yet.

- Mojang lets Ferrite sign players in, and a real account has signed in
  with it (December 2026). This is no endorsement: Ferrite is not an
  official Minecraft product. Changing skins and capes was only tested
  against simulated answers.
- Installing Minecraft, Fabric and NeoForge from the command line and
  starting them was tested with the real game on Linux, as far as the title
  screen. The desktop app was tested
  on Linux (Wayland) with a stand-in for the game.
- On Windows and macOS, the unit tests pass and the window opens, on
  GitHub's runners. No game was started there.

[Limitations](docs/limitations.md) lists what was tested and what was not.

## Accounts, tokens and ownership

- **Sign-in happens on Microsoft's page.** Ferrite shows a code, and you
  enter it in your own browser (the OAuth 2.0 device code flow, scopes
  `XboxLive.signin offline_access`). Ferrite never sees your password.
- **Tokens stay in your system's keychain:** the login keychain on macOS,
  Credential Manager on Windows, the Secret Service on Linux. There is no
  fallback to a file. Removing the account deletes them.
- **Only owners can play.** Ferrite asks Minecraft services for the
  account's Minecraft profile, and an account without the game cannot sign
  in.
- **Offline play is for owners too.** It needs an account that is signed in
  on the same computer and was confirmed to own the game. No option turns
  this check off.
- **No servers of ours and no telemetry.** Your tokens go only to
  Microsoft, Xbox Live and Minecraft services (or an address you set in
  their place for tests), and the Minecraft access token to the game you
  start.
- **The token can be kept from the game** (Minecraft 1.16 and newer; new
  profiles on Linux start like that). It gets a stand-in then, and Ferrite makes the game's
  requests to Minecraft services with the token, so a mod cannot take your
  account along.

[Accounts and sign-in](docs/accounts.md) describes each step, what is
stored, the limits of the ownership check and every server Ferrite talks
to.

## Game files

This repository contains no Minecraft code, assets or other game files.
Ferrite downloads them to the player's computer from Mojang's own servers
and checks them against the checksums Mojang publishes. Mod loaders come
from the Fabric and NeoForge projects, and mods from the sites that host
them. The icon is original artwork.

## Building

The command line tool needs Rust 1.85 or later and a C compiler:

```sh
cargo build --release
target/release/ferrite --help
```

The desktop app needs Rust 1.100 or later. On Linux it also needs Wayland,
a Vulkan driver and a few development packages, listed in
[Desktop app](docs/desktop-app.md):

```sh
cargo run --release --manifest-path ui/Cargo.toml
```

Sign in with a Microsoft account that owns the game, then play:

```sh
target/release/ferrite login
target/release/ferrite launch latest-release
```

## Documentation

- [Accounts and sign-in](docs/accounts.md)
- [Using the ferrite command](docs/usage.md)
- [Desktop app](docs/desktop-app.md): building, settings and packaging
- [Architecture](docs/architecture.md): the crates and what each one does
- [UI design](docs/ui-design.md)
- [Testing](docs/testing.md)
- [Continuous integration](docs/ci.md): what GitHub builds and tests, and trying a build
- [Limitations](docs/limitations.md)
- [App icon](docs/app-icon.md)

## License

Ferrite is under the [MIT License](LICENSE), copyright 2026 yuko1101.

`ui/patches/cosmic-text` is a changed copy of
[cosmic-text](https://github.com/pop-os/cosmic-text) by System76, under MIT
or Apache-2.0. Its licenses and
[what was changed](ui/patches/cosmic-text/FERRITE-PATCH.md) are in that
folder. Other libraries are downloaded by Cargo when building and keep
their own licenses.

Minecraft and other product names are trademarks of their owners.
