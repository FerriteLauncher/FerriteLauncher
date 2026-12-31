# Accounts and sign-in

How Ferrite signs in to a Microsoft account, what it keeps, who may play
offline, and which servers it talks to. The command-line side is in
[Using the ferrite command](usage.md); what has and has not been tested is
in [Limitations](limitations.md).

## Signing in

`ferrite login`, or **Sign in with Microsoft** in the desktop app, runs the
OAuth 2.0 device code flow with the scopes `XboxLive.signin offline_access`:

1. Ferrite checks that the system keychain can store tokens. Without a
   working keychain it stops here.
2. It asks `login.microsoftonline.com` (the `consumers` tenant) for a code
   and shows the code and Microsoft's address.
3. The player opens that address in their own browser and signs in there.
   Ferrite never sees the password.
4. Ferrite exchanges the Microsoft token for an Xbox Live token
   (`user.auth.xboxlive.com`) and an XSTS token
   (`xsts.auth.xboxlive.com`), and that one for a Minecraft access token
   (`api.minecraftservices.com/authentication/login_with_xbox`).
5. It reads the account's Minecraft profile
   (`api.minecraftservices.com/minecraft/profile`). "Not found" means that
   the account does not own the game, and the sign-in fails.

The code is in [`ferrite_accounts::auth`](../crates/ferrite-accounts/src/auth/microsoft.rs).

Step 2 names the application that asks, by its application (client) ID.
Mojang only lets applications it has approved call Minecraft services;
Ferrite's own ID is approved and built in, so there is nothing to set up.
The ID is public, not a secret: this flow uses no client secret.

To use an approved ID of your own instead, give the command `--client-id`
or `FERRITE_CLIENT_ID`, or enter it in the desktop app's settings (the app
does not read the variable, nor the command the settings). An account keeps
the ID it signed in with, because its refresh token works only with that
one; to change it, sign in again.

## Where the tokens are

| What | Where | Used for |
| --- | --- | --- |
| Minecraft access token | System keychain, `ferrite`: `<uuid>/access-token` | Given to the game at launch, or used for it ([below](#the-token-and-the-game)); reading and changing the account's skin and cape |
| Microsoft refresh token | System keychain, `ferrite`: `<uuid>/refresh-token` | Getting a new access token when the old one has expired; never given to the game |
| Player name, UUID, Xbox user ID, token expiry, client ID, the address that confirmed ownership | `accounts.json` in the data directory | Showing the account and choosing it |

The keychain is the login keychain on macOS, Credential Manager on
Windows, and the Secret Service (GNOME Keyring, KWallet) on Linux. There is
no fallback to a file. The Microsoft access token and the Xbox tokens are
used during the sign-in and are not stored.

Ferrite leaves the access token out when it prints a command line
(`--dry-run`).

`ferrite accounts remove`, or removing the account in the desktop app,
deletes its keychain entries. It does not revoke anything at Microsoft; the
player can do that on their Microsoft account's page for apps with access.

## The token and the game

Whoever has the Minecraft access token can use the account for about a day:
join servers, and change its name, skin and cape. Where a profile does not
keep it from the game, the game
gets it on its command line, as with every launcher, where its mods and
other programs of the same user can read it.

With **Keep the access token from the game** in the profile's Sandbox tab
(`--no-real-token`), from Minecraft
1.16 on, the game gets a stand-in: a random text that means nothing to
Mojang's servers. Ferrite tells the game, through Java properties that
Mojang's own library reads, to send what it asks these servers to Ferrite
instead, on this computer. There Ferrite puts the token into the requests
that the game itself makes, and sends them on:

- joining a server, and the key for signed chat;
- what the account may do, blocked players, friends, reports, and
  Minecraft's telemetry;
- Realms.

It refuses everything else, above all changing the name, the skin or the
cape, and says so in the game's log. Each server that the account joins is
in the log too.

A mod can no longer take the account along. **It can still join servers as
the player while the game runs**, also for somebody elsewhere who tells it
which one, because joining a server is what the game does.

What else to know:

- A mod that sends the token to Mojang by itself, and does not read the
  properties, stops working. Of the 300 most downloaded Fabric mods for
  1.21.1 on Modrinth (December 2026) that was one function of one mod:
  uploading a skin from Entity Texture Features. For such a mod, turn off
  **Keep the access token from the game** in the profile's Sandbox tab, or
  use `ferrite profile edit <profile> --real-token`.
- The game keeps running when Ferrite is quit, but can no longer join a
  server.
- This is a setting of its own and works with open files too, but protects
  less then: a mod that is made for it can read the token where the system
  keeps it (the keychain, Credential Manager), as any program of the same user
  can. It still helps against mods that only read what the game was given.
- With a blocked network the stand-in is all that the game gets.
- With older versions the game gets the token as before. The launch says
  so. On Windows the game reaches Ferrite through a small program of
  Ferrite's in its own sandbox, since Windows keeps it from other programs.
  See [the sandbox limits](limitations.md#stage-1d-game-sandbox).

The code is in [`ferrite-token-relay`](../crates/ferrite-token-relay/src/lib.rs).
The Modrinth App works the same way.

## Offline play

Offline play is for owners of the game. `--offline`, stored offline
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

The check runs on the player's own computer, so it has limits: ownership is
asked again when a token is refreshed, not at each offline launch, and
someone who changes the source or forges the stored entries can get past
it. See [Limitations](limitations.md#stage-1-core-crates-and-cli).

## Servers Ferrite talks to

The project runs no server of its own, and Ferrite contains no telemetry or
analytics. It contacts these, over HTTPS, when the feature is used:

| Server | For |
| --- | --- |
| `piston-meta.mojang.com`, `piston-data.mojang.com`, `libraries.minecraft.net`, `resources.download.minecraft.net` | Minecraft's version list, game files, libraries, assets and Java runtimes |
| `login.microsoftonline.com`, `user.auth.xboxlive.com`, `xsts.auth.xboxlive.com`, `api.minecraftservices.com` | Signing in, checking ownership, skins and capes |
| `sessionserver.mojang.com`, `api.minecraftservices.com`, `discovery.minecraftservices.com`, `pc.realms.minecraft.net` and other addresses of Realms | What a sandboxed game asks them, sent on with the token ([above](#the-token-and-the-game)) |
| `textures.minecraft.net` | The account's skin and cape pictures |
| `meta.fabricmc.net`, `maven.fabricmc.net`, `maven.neoforged.net` | Mod loaders and their libraries |
| `api.modrinth.com`, `api.curseforge.com` and the download addresses they give | Mods, packs and modpacks (CurseForge only with your own API key). When the list of a profile's mods is opened, the window asks for newer versions of them, at most every half an hour |

NeoForge's installer tools fetch Mojang's mappings from
`launchermeta.mojang.com`. A modpack may name files on GitHub or GitLab, a
library override can name any repository, and git history pushes to the
remote you set. Version files can name other addresses for their libraries.
Other addresses can be set for a mirror or for tests. The game and its mods
make their own connections once started.
