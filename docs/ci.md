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

## The binary cache

[`.github/workflows/cachix.yml`](../.github/workflows/cachix.yml) builds the
flake's `default` and `portable` packages for each push to `main` and
uploads them, with what they need, to the Cachix cache
[`ferritelauncher`](https://ferritelauncher.cachix.org). People who use the
flake then download Ferrite instead of compiling it (see
[Using the cache](#using-the-cache)).

| System | Runner |
| --- | --- |
| `x86_64-linux` | `ubuntu-24.04` |
| `aarch64-linux` | `ubuntu-24.04-arm` |
| `aarch64-darwin` | `macos-26`; as in CI, a job that gets no Mac within a quarter of an hour shows as cancelled |

Only `main` is uploaded: the workflow starts for no other branch and no
pull request, and started by hand on another branch it does nothing. The
token is the repository secret `CACHIX_AUTH_TOKEN`, and only the step that
uploads has it; the build before it runs without. Without the secret the
jobs end at once with a notice, and nothing fails. GitHub gives secrets to
no pull request from a fork, but anyone who can push to a branch here could
change a workflow there to read it; a GitHub environment that only `main`
may use would close that.

The jobs read from the cache too, so a commit that changes nothing in the
build, such as one to the docs, is downloaded and not built again. Cachix
leaves out what `cache.nixos.org` already has, which is everything but
Ferrite's own programs. Its free plan holds 5 GB for open source projects
and removes what was used least recently once it is full, so old commits of
`main` go first.

### Using the cache

Nix uses the cache only when it is told to, and only trusts what the
cache's key signed. On NixOS or with nix-darwin:

```nix
nix.settings = {
  extra-substituters = [ "https://ferritelauncher.cachix.org" ];
  extra-trusted-public-keys = [
    "ferritelauncher.cachix.org-1:kgSx+qXR2xTAelCQG1cq9fB0d8R7TDcOEOs6q+9Ohmc="
  ];
};
```

With Nix on another system, add the same two settings to
`/etc/nix/nix.conf` and restart `nix-daemon`:

```
extra-substituters = https://ferritelauncher.cachix.org
extra-trusted-public-keys = ferritelauncher.cachix.org-1:kgSx+qXR2xTAelCQG1cq9fB0d8R7TDcOEOs6q+9Ohmc=
```

`cachix use ferritelauncher` does the same where the `cachix` command is
installed. Then `nix run github:FerriteLauncher/FerriteLauncher` and
`nix run github:FerriteLauncher/FerriteLauncher#portable` download the
newest `main`. A clone at another commit, or with changes, still builds.

## Trying a build

Each run keeps the app and the pictures of its window for three days under
**Artifacts** at the bottom of the run's page. They are for trying a
change, not releases: nothing is signed by a known developer. GitHub shows
them to anyone who can see the repository and is signed in.

| File | Runs on | First start |
| --- | --- | --- |
| `ferrite-linux-x86_64.tar.xz` | glibc 2.34 or later (Ubuntu 22.04, Debian 12, Fedora 35), a Wayland session, and the system's libxkbcommon and Vulkan driver; the game also needs libXcursor and libXi, or the pointer stays visible in it (the Log tab says so). Not NixOS; use the flake there | `tar -xf` it and run `ferrite/ferrite-ui` |
| `ferrite-macos-arm64.zip` | macOS 14 or later on Apple silicon | macOS blocks it as it is not notarized: `xattr -dr com.apple.quarantine Ferrite.app` allows it |
| `ferrite-windows-x86_64.zip` | 64-bit Windows 10 or later | SmartScreen warns: **More info**, then **Run anyway** |

Programs built by Nix normally load their libraries from `/nix/store` and
so start only where Nix is installed. `portable` in
[`packaging/nix/default.nix`](../packaging/nix/default.nix) is a copy that
uses the system's libraries instead, which is what the limits above come
from.
