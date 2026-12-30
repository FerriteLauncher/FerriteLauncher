# Continuous integration

[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) builds and tests
Ferrite on GitHub's runners for every push to a branch and every pull
request. It can also be started by hand from the Actions page.

| Job | Linux (x86_64) | macOS (Apple silicon) | Windows (x86_64) |
| --- | --- | --- | --- |
| Format and lints | `cargo fmt`, clippy, a check with Rust 1.85 for the core crates, shellcheck | | clippy for the core crates, with the unit tests |
| Unit tests | `nix flake check` | `nix flake check`, in the same job as the app | `cargo test` for both workspaces |
| App | `nix build .#portable`, packed as a tar | the same, made into `Ferrite.app` by `packaging/macos/bundle.sh` | `packaging\windows\package.ps1` (the zip and the installer) |
| The window opens | in sway without a screen, with Mesa's software Vulkan | on the runner's desktop | on the runner's desktop |
| End-to-end tests | all | those that start no game: `mods`, `modlist`, `modpack`, `packs`, `templates`, `groups`, `folders`, `server` | `windows.ps1`, about the sandbox; the other scripts need a UNIX system |

The window and end-to-end tests run what was packaged, not a separate
build. `tests/smoke/window.sh` and `window.ps1` start the app with an
empty data directory, wait for its window, take a picture of it and check
that the words in it can be read. Then they start it a second time, which
has to end and leave the first one alone. On Windows the window is closed to
the system tray and opened again by another start; on Linux it is closed
without a tray, which has to end the app.

On Linux, the end-to-end tests run on Ubuntu as it is, where `bwrap` is
installed but forbidden to ordinary users. Those that use the sandbox then
run again after it was allowed (see
[the sandbox limits](limitations.md#stage-1d-game-sandbox)).

GitHub has few free Macs. A job that gets none within a quarter of an hour
shows as cancelled, and the run as failed: **Re-run failed jobs** on the
run's page tries again.

The workflow only reads the repository: its token has no other permission
and it uses no secrets, so pull requests from forks run the same way.
Every action, GitHub's own included, is pinned to a commit.

## Trying a build

Each run keeps the app and the pictures of its window for three days under
**Artifacts** at the bottom of the run's page. They are for trying a
change, not releases: nothing is signed by a known developer. GitHub shows
them to anyone who can see the repository and is signed in.

| File | Runs on | First start |
| --- | --- | --- |
| `ferrite-linux-x86_64.tar.xz` | glibc 2.34 or later (Ubuntu 22.04, Debian 12, Fedora 35), a Wayland session, and the system's FreeType, libxkbcommon and Vulkan driver. Not NixOS; use the flake there | `tar -xf` it and run `ferrite/ferrite-ui` |
| `ferrite-macos-arm64.zip` | macOS 14 or later on Apple silicon | macOS blocks it as it is not notarized: `xattr -dr com.apple.quarantine Ferrite.app` allows it |
| `ferrite-windows-x86_64.zip` | 64-bit Windows 10 or later | SmartScreen warns: **More info**, then **Run anyway** |

Programs built by Nix normally load their libraries from `/nix/store` and
so start only where Nix is installed. `portable` in
[`packaging/nix/default.nix`](../packaging/nix/default.nix) is a copy that
uses the system's libraries instead, which is what the limits above come
from.
