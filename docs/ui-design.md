# Stage 2 UI design

This is the plan for Ferrite's desktop UI, written before any UI code. It
says how the UI is split into crates, how it holds state, how long-running
work reports back, which screens exist, and in which order to build them.
Where there is a choice, it gives a recommendation and the reason.

The owner took every recommendation ([Decisions](#decisions)), and the UI
has since been built in steps 2a to 2i. Where the code ended up differing
from this plan, the section says so; what was and was not tried is listed
under [Stage 2: gpui UI](limitations.md#stage-2-gpui-ui).

## 1. What the UI has to expose

Everything the CLI can do today (stages 1 to 1k), grouped the way a user
thinks about it:

| Area | What exists in the crates | CLI today |
| --- | --- | --- |
| Profiles | create, copy, edit, delete (optionally with the game dir), select, record played; `check_versions` before saving | `profile create/edit/copy/delete/select/show/list` |
| Versions and loaders | version manifest (release/snapshot/old), installed versions, Fabric and NeoForge versions per Minecraft version | `versions`, `loader list/install` |
| Install and launch | `prepare_profile` (install + Java), mods check before launch, `launch` with output lines, `after_exit` (git), `record_played` | `profile install`, `profile launch`, `launch` |
| Java | auto / major version / path, runtime download on or off, installed runtimes, Java mismatch warning | `java`, profile `--java` |
| Accounts | offline accounts, Microsoft device-code sign-in, tokens in the OS keychain, refresh on use, remove (and forget tokens) | `login`, `accounts` |
| Mods | search Modrinth / CurseForge, versions, plan with dependencies, apply, list, untracked files, update check, remove (refuses when required unless forced), mods check, switch off and on, mod lists (export / import) | `mod search/versions/add/list/update/remove/off/on/check/export/import` |
| Dependency overrides | list, add, remove `mod:dependency` | `profile overrides` |
| Libraries | list with overrides, set version or local jar, add, remove, reset, probe downloads | `profile library` |
| Resource packs and shaders | search, versions, add (remote or local `.zip`), switch on/off, update, remove, shader mod support and Iris/Oculus plan | `resourcepack`, `shader` |
| Modpacks | search, open (file, Modrinth, CurseForge), plan, create profile, import, add to a profile or its server, switch off and on, remove, files blocked by the author, fill from a folder, status | `modpack search/import/add/off/on/remove/status/fill` |
| Sandbox | the files and other programs, the network (allowed, following rules, blocked) and the account's token, each on its own; what this machine can enforce and what stays unprotected | `sandbox`, profile `--sandbox-files`, `--sandbox-network`, `--no-real-token` |
| Git history | enable (with remote), disable, status, commit, push, list commits and what they changed, go back to one, run any git command | `profile git` |
| Settings | data root, mirrors, CurseForge API key, Microsoft client id, concurrency | global flags and `FERRITE_*` variables |

## 2. gpui today, and what it means for us

Facts checked on 2026-12-19 against the published crates:

- **gpui 0.3.0** (crates.io, 2026-12-09) now lives in its own repository,
  `zed-industries/gpui`, under Apache-2.0. It is pre-1.0 and says releases
  can break the API.
- **No minimum Rust version.** gpui tracks the latest stable Rust and makes
  no MSRV promise. The workspace is at 1.85 (because of `keyring` 3.6), and
  the local toolchain is 1.97.
- **The platform layer is a separate crate.** Applications start with
  `gpui_platform::application().run(|cx: &mut App| …)`. On Linux,
  `gpui_platform` has a `wayland` and an `x11` feature (the Linux backend
  crate turns both on by default); only the application depends on
  `gpui_platform`, gpui-component does not. Windows uses DirectX 11, macOS
  Metal, Linux wgpu.
- **Core model:** the `App` owns all state. State lives in `Entity<T>`;
  an entity that implements `Render` is a view. `cx.notify()` asks for a
  redraw, `cx.observe` / `cx.subscribe` / `cx.emit` connect entities,
  `Global` types hold app-wide values. `AsyncApp` is the context that can
  be held across `.await`, and every entity access through it is fallible
  (the window may be gone).
- **Executors:** `cx.spawn` runs a future on the main thread;
  `cx.background_executor().spawn` runs a `Send` future on gpui's thread
  pool. Dropping a `Task` cancels it; `.detach()` keeps it running.
- **Platform services we need are there:** `prompt_for_paths` and
  `prompt_for_new_path` (native file dialogs), `open_url`, clipboard,
  `window_appearance` / `observe_window_appearance` (light or dark), file
  drops (`ExternalPaths`), `list` and `uniform_list` (virtualised lists).
- **Window icon:** `WindowOptions::icon` works on X11 only, so it is not
  used (section 2.1). On Wayland the compositor takes the icon from the
  `.desktop` file that matches `WindowOptions::app_id`; on Windows from the
  executable's resources; on macOS from the app bundle.
- **Text input:** gpui itself only ships an input *example*, not a widget.
  **gpui-component 1.0.0** (longbridge, 2026-12-14, Apache-2.0) pins
  `gpui = "=0.3.0"` and provides input, select, combobox, checkbox, switch,
  radio, button, dialog, sheet, notification, popover, tooltip, tabs,
  sidebar, table and virtual list with sorting, progress, spinner, badge,
  tag, form, settings page, status bar, title bar and themes. It needs
  `gpui_component::init(cx)` and a `Root` view at the top of each window
  (for dialogs and notifications).
- **Testing:** `#[gpui::test]` with `TestAppContext` (feature
  `test-support`) runs entities and views without a display; a headless
  context exists for rendering without a window.

What follows from that:

1. The UI crate gets its **own `rust-version`** (current stable) and pins
   `gpui`, `gpui_platform` and `gpui-component` with `=` versions.
   Upgrades are deliberate commits. The core crates keep 1.85, so the CLI
   still builds on the older toolchain. *As built:* a separate
   `rust-version` was not enough, because gpui also needs newer versions
   of dependencies the core crates share (`icu` 2.4 needs Rust 1.88), and
   one `Cargo.lock` would have raised them for the core crates too. The UI
   is therefore its own workspace in `ui/` (root `Cargo.toml` excludes it)
   with its own lock file and `rust-version = "1.100"`.
2. **Blocking work never runs on gpui's executors.** The core crates are
   blocking (`ureq`, the keychain's D-Bus client, `git`, `java` processes,
   16-thread download pools). Running them inside a gpui task would hold a
   gpui pool thread for minutes. They run on threads we own, and only
   their events cross into gpui (section 5).
3. **Use gpui-component** for widgets instead of writing our own text
   input, dialogs and tables. Views reach it only through a small
   `widgets` module, so a later swap or an upgrade touches one place.
4. **On Linux the UI targets Wayland only** (section 2.1).

### 2.1 Linux: Wayland only

Decided by the owner: on Linux the UI assumes a Wayland session.

- **Build:** `gpui_platform` with `default-features = false` and the
  `wayland` feature only (plus `font-kit`). The X11 backend and its xcb
  dependencies are not built.
- **Without Wayland:** when `WAYLAND_DISPLAY` is not set, or the
  connection fails, the UI prints one clear message ("Ferrite's window
  needs a Wayland session; the `ferrite` command works without one") and
  exits with an error, instead of a gpui panic. There is no X11 fallback
  for plain X11 desktops (Xorg sessions, X forwarding); the CLI keeps
  working there.
- **Window decorations:** GNOME's compositor draws no server-side title
  bars, so the window asks for client-side decorations and draws its own
  title bar (gpui-component's `TitleBar`) with move, resize and the window
  buttons. *As built:* on compositors that insist on server-side
  decorations (sway was tried) gpui-component's title bar hides its window
  buttons and the compositor's own decorations are used for closing and
  resizing; the rest of the title bar looks the same.
- **Icon:** Wayland has no per-window icon. The compositor matches
  `WindowOptions::app_id` (`ferrite`) to `ferrite.desktop`, which names
  the icon. Without an installed `.desktop` file (for example
  `cargo run`), the dock shows a generic icon; that is expected.
- **File dialogs and links:** file dialogs and opening URLs go
  through the desktop portal (`xdg-desktop-portal`); a system without a
  portal backend has no file dialog. Paths can still be typed or dropped
  on the window. Both are checked at step 2b.
- **The game is not affected.** The UI's display server says nothing about
  how Minecraft draws: the game's LWJGL/GLFW still connects through X11
  (XWayland on a Wayland desktop) unless the profile changes that, and the
  sandbox lets the game reach the socket of that display. The UI
  only has to pass `DISPLAY` (and `WAYLAND_DISPLAY`) on to the game as the
  CLI does today.

## 3. Crate layout

```text
front ends   ferrite-cli            ferrite-ui (gpui, binary)
app layer    ferrite-app            (new, no gpui: services, jobs, settings, flows)
facade       ferrite-launcher
...          (unchanged)
```

### 3.1 New crate `ferrite-app`

A front-end-neutral layer between `ferrite-launcher` and the two front
ends. It has no gpui dependency, so everything in it is tested like the
rest of the workspace, and the CLI uses it too (one behaviour, two front
ends).

| Module | Contents |
| --- | --- |
| `services` | `Services`: data root, base `LauncherConfig`, one shared HTTP `Client`, the `TokenStore`, app settings. `launcher_for(&Profile)` builds a `Launcher` with the profile applied (the config is per profile today). `Send + Sync`, cloned into worker threads. |
| `settings` | `AppSettings` stored in `<root>/settings.json`: mirrors, concurrency, Microsoft client id, theme, last window size. The CurseForge API key goes into the keychain (service `ferrite`, entry `curseforge-api-key`), not into the file. |
| `jobs` | Job runner: `JobId`, `JobKind`, `JobEvent`, `JobHandle { cancel, events }`, one OS thread per job, event channel. |
| `progress` | Folds `LaunchEvent`, `InstallEvent`, `LoaderEvent`, download `Progress` and `ImportEvent` into one `JobProgress { stage, label, done, total, bytes }`. The CLI's printer can draw from it too. |
| `flows` | The multi-step operations that are in the CLI today, without printing (see 3.2). |
| `problems` | `Problem { title, detail, causes, hint }` from a `LauncherError`, with a hint *kind* (`SignInAgain`, `InstallFirst`, `ChooseJava`, `OpenPage(url)`, `SetCurseForgeKey`, `AddRemote`…) that each front end words itself. |
| `log` | A bounded line buffer for game output (ring buffer, default 100 000 lines) and an optional log file per launch. |

### 3.2 What moves out of `ferrite-cli`

The CLI's own comment says it "only parses arguments and prints", but some
decisions live there today and the UI needs the same ones:

| Today in the CLI | Moves to | Why |
| --- | --- | --- |
| `resolve_session` (find account, refresh, save the updated account) | `ferrite-app::flows::session` | The UI must save a refreshed account the same way. |
| The launch sequence in `start` and `profile launch`: session, `prepare_profile`, mods check gate, `launch`, `record_played`, wait, `after_exit` | `flows::play` emitting `PlayEvent`s (`Progress`, `CheckReport`, `Started { pid }`, `Line`, `Exited { code }`, `History`) | The order matters (account before downloads, git after exit), so it is written once. |
| `check::before_launch` (Strict / Warn / Off) | `flows::play` returns the report; the front end decides how to show it | The CLI prints, the UI asks. |
| `check_versions` with `--force` | `flows::profile::save_checked` returning `Saved` or `NeedsConfirmation(VersionCheck)` | `--force` becomes "Save anyway" in the UI. |
| `after_version_change` notes | `flows::profile` returning a list of `Note`s | Same notes in both front ends. |
| Modpack import, `default_downloads()`, fill | `flows::modpack` | Same steps and the same Downloads lookup. |
| Microsoft login (`start_device_code`, `poll_until_done`, keychain check) | `flows::login` using `poll_once` in a loop that checks a `CancelToken` | The UI needs a Cancel button; `poll_until_done` cannot be cancelled. |
| Plan-then-apply for mods and packs (`apply` helpers) | `flows::mods`, `flows::packs` | The UI shows the plan, then applies it. |

The CLI keeps argument parsing, text output, `--dry-run` / `--force`
flags and exit codes.

### 3.3 Small changes in `ferrite-launcher`

- **Error texts that name CLI commands** (`pass --java`, `run ferrite login
  again`, `install it with ferrite profile install`, `give one with
  --remote`) become neutral; the CLI adds its command hints from the
  `problems` hint kind. Otherwise the UI would tell users to type commands.
- **Stopping the game.** `GameProcess::wait` takes `self`, and `kill` needs
  `&mut self`. The play flow therefore polls `try_wait` (every 200 ms) and
  checks a stop flag, so the UI's Stop button works and `after_exit` still
  runs after a stop.
- Confirm that `Launcher` is `Send` (it holds a `Mutex` and an
  `Arc<dyn TokenStore>`, both fine) and keep it that way with a compile
  test, because the play flow moves it into a thread for the whole game
  session (the pending git push lives inside it).

### 3.4 New crate `ferrite-ui`

The gpui binary. Only views, view state and wiring; no launcher logic.

```text
ui/                   its own workspace (see section 2), not under crates/
  Cargo.toml          rust-version = "1.100", gpui and gpui-component pinned
  Cargo.lock
  build.rs            Windows: embed assets/icons/ferrite.ico
  linux/ferrite.desktop
  src/
    main.rs           Wayland check, one copy per data folder, load settings, start gpui
    main_window.rs    open, raise and close the window; what goes on without it
    running_copy.rs   the lock of the copy that runs, and how a second start reaches it
    raise.rs          bring the window to the front (Wayland tokens)
    tray.rs           the icon in the system tray: ksni on Linux, tray-icon elsewhere
    state.rs          AppState (Global): Services, settings, model entities
    background.rs     run short blocking work on a thread, await the result
    icons.rs          fetch or read a mod's or pack's picture, shrink it, cache it
    mod_icons.rs      the picture beside a mod's name in lines, buttons and dialogs
    strings.rs        every user-facing text (for a later translation)
    models/
      profiles.rs     ProfilesModel: list, selection, reload
      accounts.rs     AccountsModel
      jobs.rs         JobsModel, Job (progress, log, state), per-profile busy check
      catalog.rs      CatalogModel: version manifest, loader versions (cached per session)
      icons.rs        IconsModel: pictures loaded by worker threads (per session)
      pictures.rs     PicturesModel: the pictures of a project's details (per dialog)
    views/
      shell.rs        window layout: title bar, sidebar, content, status bar
      overview.rs     every profile as a card
      profile.rs      profile header and tabs
      profile_icon.rs, icon_picker.rs  the icon of a profile, and choosing it
      play.rs, mods_tab.rs, packs_tab.rs (resource packs and shaders),
      versions_tab.rs, sandbox_tab.rs,
      advanced_tab.rs (arguments, libraries),
      history_tab.rs  the tabs
      going_back.rs   the commits of a history, and going back to one
      new_profile.rs, profile_actions.rs (copy, delete), version_fields.rs
      memory_field.rs  how much memory: slider, number and who decides
      installed_mods.rs  the list of mods with the modpacks, for a profile or a server
      add_dialog.rs   search and plan for mods, resource packs and shaders
      add_modpack.rs  the Modpacks tab of Add mods
      pack_picker.rs  choosing a modpack: search, address or file, and its version
      project_details.rs  the panel beside the results of a search: description, links, pictures
      import_modpack.rs  import dialog and the missing-files dialog
      problem.rs      error dialog with the hint's button
      console/        the output of a game or a server, and searching it
      settings.rs, accounts.rs, jobs.rs
    widgets.rs        small shared pieces on top of gpui-component, such as the filter above a list
    rows.rs           a long list in a page that scrolls: only the rows in view are built
    theme.rs          Ferrite colours on top of gpui-component's theme
    assets.rs         embedded SVG/PNG (AssetSource)
```

Settings live in `AppState` rather than a model entity of their own, and
there are no custom gpui actions or key bindings yet (Ctrl+F for the log is
an observer of all keys in the profile's page).

The console of the Log tab and of the Server tab is one view,
`views/console/`. A log is shown from its first line on, so a `uniform_list`
would not do: it counts in `f32` pixels, which get too coarse at about a
million rows. The console counts its position in rows (`viewport.rs`),
lays out only the rows that show and paints them itself. The log lives in
`ferrite_app::log`: chunks of 64 KiB, of which the newest 8 MiB are in
memory and the others in a file. A search (`search.rs`) keeps no list of its
matches, which may not fit in memory: it counts them
per chunk on a thread, and looks for the next one from where it is.

The description of a project is Markdown with HTML in it (Modrinth) or
HTML (CurseForge), written by strangers. gpui-component's `TextView` lays it
out as text; it runs no script and loads nothing by itself. What Ferrite
adds in `ferrite_sources::details`:

- Only `http` and `https` addresses become links (`web_address`), a tooltip
  shows the address, and the browser opens only on a click. Relative
  addresses belong to the project's site, and CurseForge's `/linkout`
  addresses are replaced with the ones they lead to.
- Pictures of the source's own servers (`cdn.modrinth.com`,
  `media.forgecdn.net`) load by themselves, as the icons do. Any other server
  would learn who looks at the project, so its pictures wait for "Load them",
  which counts for that project until the dialog closes.
- `TextView` goes one call deeper for each element inside another, so a
  description made for it could use up the stack and end Ferrite. One nested
  deeper than any real one (`Description::is_too_deep`; the 400 most
  downloaded projects of Modrinth reach 37 of the 64 allowed) is not laid out,
  and the panel points to the project's page.

`PicturesModel` loads those pictures with four threads, up to 12 MiB each,
scales them to what the panel can show, and keeps 96 MiB of them at most.

Icons of mods and packs (Mods tab, Resource packs and Shaders tabs, the
add dialog) come from the address the source gave (Modrinth's `icon_url`,
CurseForge's logo thumbnail; kept in the installed record as `icon_url`)
or, without one or when it cannot be fetched, from the file itself
(Fabric's and Quilt's `icon`, a mods.toml `logoFile`, else `pack.png`).
Four worker threads fetch them while the row shows a tile with the
name's first letter; each is shrunk to a 64 px square PNG under
`<root>/cache/icons`, named by a hash of its address or of the file's
path, size and time of change. Nothing prunes that folder yet; the files
are a few kilobytes each.

A mod is never shown by its name alone: `mod_icons.rs` puts its picture
beside it in what the mods check and a crash say, in the buttons there, in
plans, questions, the history and the lists of what requires a mod. Such
places know a title, a file or an id. `ModsOf` finds the picture among the
installed mods with it, which `IconsModel` reads once for a folder. Several
mods in one sentence become a row of pictures with names (`ModNames`) under
the sentence. Notifications and the titles of jobs are text only.

Name: crate `ferrite-ui`; the binary is `ferrite-ui` while it is built, and
the packaged app is called "Ferrite" (section 9).

## 4. State

Three kinds of state, kept apart:

1. **Domain data on disk** (profiles, accounts, mods record, packs record,
   settings). The files stay the source of truth, as for the CLI. The UI
   never edits them directly; it calls `ferrite-app` on a job thread and
   then reloads the affected model.
2. **Model entities** (`ProfilesModel`, `AccountsModel`, `JobsModel`,
   `CatalogModel`, `SettingsModel`) hold the last loaded copy and emit
   events. They live in `AppState`, a gpui `Global`, so any view can reach
   them.
3. **View state** (text in an input, the selected tab, scroll position,
   search results of an open dialog) lives in the view entity and is
   dropped with it.

Rules:

- Views `observe` models and re-render; they never cache domain data
  across renders.
- After a job that changed files finishes, the job's completion handler
  reloads exactly the models it touched (`ProfilesModel` after a profile
  edit, the profile's mods list after a mod change).
- When the window regains focus, profiles and accounts are reloaded, so
  changes made with the CLI at the same time show up. No file watcher in
  the first version.
- Reads are small but still disk I/O. Loading profiles, accounts and a
  mods record also runs on a job thread (marked "quiet": no row in the jobs
  list). Only reading `settings.json` at start-up happens on the main
  thread.

## 5. Long-running jobs

### 5.1 Running

```text
view action ──▶ JobsModel::start(kind, closure)
                    │  spawns std::thread "ferrite-job-<id>"
                    ▼
            ferrite-app flow (blocking) ──events──▶ async channel
                                                       │
        cx.spawn (main thread) ◀───────────────────────┘
            drains the channel, updates Job entity, cx.notify()
```

- One OS thread per job. The download pool inside the core crates keeps
  its own 16 threads, so the job thread mostly waits.
- The channel is `async-channel` (one small crate): the job thread uses
  `send_blocking`, the gpui side `recv().await` inside `cx.spawn`, and the
  CLI uses `recv_blocking`.
- **Coalescing:** the receiving task drains everything that is waiting,
  keeps only the newest progress per stage, appends all log lines and
  warnings, then notifies once. That caps redraws at the frame rate even
  when 16 download threads report per file.
- The `Task` that drains the channel is owned by the `Job` entity, so
  closing its views does not stop the job, and the job finishes even if no
  view watches it.

### 5.2 The `Job` entity

```text
Job {
  id, kind (Install | Play | ModAdd | ModUpdate | PackAdd | ImportModpack
            | SignIn | GitPush | …),
  profile: Option<ProfileId>,
  state: Queued | Running | Succeeded | Failed(Problem) | Cancelled,
  progress: JobProgress,          // stage, fraction, bytes
  warnings: Vec<String>,
  log: LogBuffer,                 // Play jobs only
  cancel: CancelToken,
}
```

### 5.3 Cancelling

- Downloads, installs, processors, mods, packs and modpack import already
  take a `CancelToken`; Cancel sets it, and the job ends as `Cancelled`.
- Sign-in polls with `poll_once` and checks the token between polls.
- A running game has **Stop** instead of Cancel: the play flow kills the
  process (section 3.3), then still runs `after_exit` so the git history
  is committed.
- Closing the window while jobs run asks first, unless Ferrite stays in the
  system tray, where they go on. Quitting cancels the jobs and stops servers;
  Ferrite then waits without a window for the servers to save their worlds,
  and for games that are played, which are left running.

### 5.4 Who may run at the same time

The core crates were written for one CLI process at a time, so the UI
keeps the same assumption for anything that writes:

- **Per profile:** one writing job at a time (install, mods, packs,
  libraries, edit, import, git). While the game of a profile runs, its
  mods, packs and settings are read-only in the UI, with a banner saying
  why.
- **Shared files** (`versions/`, `libraries/`, `assets/`, `runtimes/`):
  installs of the same Minecraft version are serialised by a lock keyed
  on the version id. Different versions can install in parallel.
- Searches and other reads run freely.

## 6. Screens and navigation

### 6.1 Window layout

```text
┌──────────────┬───────────────────────────────────────────────┐
│ [icon] Ferrite│  Profile header: name · 1.21.1 · Fabric 0.16  │
│              │  [ ▶ Play ]  last played · play time           │
│ Profiles     ├───────────────────────────────────────────────┤
│  ● Vanilla   │  Tabs: Log | Mods | Resource packs | Shaders   │
│  ● Create    │        | Versions & Java | Advanced | History  │
│  ● FO 6.5    │                                               │
│              │  (tab content)                                │
│ + New        │                                               │
│ ⇩ Import pack│                                               │
├──────────────┤                                               │
│ (avatar) Steve ▾│                                            │
│ ⚙ Settings   │                                               │
├──────────────┴───────────────────────────────────────────────┤
│ status bar: 2 jobs running · downloading assets 64%   [Jobs] │
└──────────────────────────────────────────────────────────────┘
```

- **Sidebar:** profiles (recently played first until the user puts them in
  an order of their own, with the icon, version and loader of each),
  those without a group first
  and then each group, under a row that folds it and shows how
  many profiles it has (highlighted when it is folded over the profile on
  show). A profile's context menu has what the buttons of its page do,
  "Rename…" (a dialog with the name; Enter saves), "Change icon…", and a menu with the
  groups, "No group" and "New group…"; a group's has Rename and Dissolve.
  A group that is dropped on the title of another one takes its place.
  Profiles are dragged (`views/reorder.rs`)
  between two others, where a line shows the place, or onto the name of a
  group or the "Profiles" title, which is highlighted; that puts them into
  the group or out of any. The two never show together, and nothing shows
  where a drop changes nothing. A place in a group is also a way into it.
  Escape gives a drag up. Near its upper and lower edge a list scrolls
  while something is dragged. The first profile put to a place makes the
  order as it was shown there the user's own (`ferrite_profile::order`),
  the same in the sidebar and on All profiles; a button beside the title
  then sorts automatically again, after a question. Folded groups are kept
  in `settings.json`, groups themselves only in the profiles
  (`ferrite_profile::groups`). Below: "New profile", "Templates", the
  account switcher, Settings.
- **Icons of profiles:** `views/profile_icon.rs` draws one at every size: in
  the sidebar, on cards, beside the pointer while dragging, on the profile's
  page, in the jobs panel and in the question before deleting. The dialog
  (`views/icon_picker.rs`) saves with the click that chooses. It takes the
  pictures of the lists (`models/icons.rs`) and leaves out what has none.
  They are under the symbols and the buttons, which so stay in place while
  the pictures are looked for. The one chosen is read again from where it is
  from, at 128 pixels, and kept by `ferrite_profile::icon`.
- **Main area:** the selected profile, also when Ferrite starts. With no
  profiles, the main area shows an empty state with "New profile" and,
  smaller, a link to its "From another launcher" tab.
- **All profiles** (`views/overview.rs`, opened from the top of the
  sidebar): every profile as a card in as many columns as fit, those
  without a group first and then each group with its "…" menu. Groups are
  not folded here, whatever the sidebar does. Without an order of the
  user's own the profiles of each are sorted by name, so that no card
  moves from under the pointer when a game starts or ends. A card shows
  version, loader and number of mods (read on a worker thread when the
  page opens, when the profiles change and when a job ends), then when it
  was last played, the progress of its launch or that this failed, below
  it how long it was played, and Play, Stop or Cancel. Play does what it
  does on the profile's page: it goes to the Log tab unless "On play" is
  off, and then the page stays and a failure is told in a notification.
  The context menu and dragging are the sidebar's. A filter keeps the
  profiles in which every word is found (name, group, version, loader).
- **Context menus and dragging:** each kind of element has a menu
  (`views/menu.rs` has the entries that several share). It offers what the
  buttons of the element do, under the same conditions and with the same
  questions, never more than that to destroy something. Three dots say that
  a dialog comes first. What can be ordered or copied is dragged as a
  `Carried` (`views/carry.rs`), which knows its list and what another
  profile gets of it. In its own list a line shows the place; a profile in
  the sidebar or on All profiles is highlighted when it can take a copy,
  which goes the way of a file dropped from outside (`views/add_files.rs`).
  Nothing is dragged out of the window: a file manager may move what it
  gets, and the profile would lose it without a question.
- **Status bar:** running jobs and the newest progress; it opens the jobs
  panel (a sheet) with every job, its warnings and errors.

Navigation is one `Route` held in a `Navigator` entity:
`Overview | Profile { id, tab } | Settings | Accounts |
Appearance(account id) | Templates | Template(id)`. No back stack; dialogs and
sheets sit on top.

### 6.2 Profile tabs

A profile's page opens on the tab chosen for the profile ("Opens on" in
its Advanced tab). Without one it starts on Log and is then left as it
was. The chosen tab shows each time the page is opened after another one;
a page that shows the log of a running launch or game stays on it.

Starting the game (Play, a world's Open, a server's Join) goes to the
Log tab, unless "On play" in the Advanced tab is off. The page then stays
on its tab, and a launch that fails says why in a notification with a
button to the Log tab. Installing always goes to the Log tab, the only
place that shows its progress in full.

| Tab | Contents | Built on |
| --- | --- | --- |
| Log | Play/Stop, progress of the current launch, the game console (virtual list, stdout/stderr colours, search, copy, "open log folder"), warnings | `flows::play`, `LogBuffer` |
| Mods | table of installed mods (switch, icon, name, version, source, required by) with a filter above. A modpack is one row with a switch and Remove, which opens to show its mods; a filter shows the ones it finds under their pack. Jars added by hand are rows too. Switching off what others need asks first. Narrow windows leave columns out; "Check for updates" (the newer version shows on the row, and a click on it puts it in place; Update all in the panel of what was found), "Check mods", Add (opens the search dialog), Import list and Export list (mod lists, section 6.3), Remove; dependency overrides in a section below | `flows::mods`, mods check, mod lists |
| Resource packs | list with on/off switches and order, Add (search or local `.zip`, also by drag and drop), update, remove | `flows::packs` |
| Shaders | shader mod state (Iris / Oculus / none for this version), pick the active shader pack, add, update, remove | `flows::packs`, `shader_support` |
| Worlds | the worlds in the profile's game folder, last played first: icon, name in the game, folder when it is another one, version, when it was last played, with Open (starts the game and goes straight into it). Read again when the tab is opened and when the game ends. Before 1.20 Open is off and a note says why; a damaged world says so and can be opened, because the game may repair it. "Start anyway" after a failed mods check still opens the world | `Launcher::worlds`, `Services::launcher_into` |
| Multiplayer | the game's server list (`servers.dat`): icon, name and address of each server with its message in its colors (made darker or lighter where the theme needs it), players, ping and version, or why it gave no answer. The servers are asked when the tab is opened and with Refresh; an answer stays until the next one is there. With Join (starts the game and goes straight to it), move up and down, edit, remove after a confirmation; Add. An edit is refused when the list is no longer the one shown. A profile whose network is blocked has Join off, the servers are not asked, and a note says why. "Start anyway" after a failed mods check still joins the server | `Launcher::server_list`, `ferrite_multiplayer::status`, `Services::launcher_into` |
| Versions & Java | Minecraft version picker, loader and loader version, Java (auto / version / path with file dialog), runtime download switch, memory, window size; "Install now" | `flows::profile::save_checked` |
| Sandbox | everything about what the game may reach, saved as soon as it is chosen: three parts that do not depend on each other and have no switch above them. **Files and other programs**: whether they are kept from the game, with what this machine enforces and what stays unprotected; the folders of yours that the game may read or write, each with that choice (added with the system's folder picker, refused when they would open too much); **Network**: Allow all, Follow rules or Block all, where one that this machine cannot do is off, with a line on why and what to turn on; what a game that runs now makes of a change (at once, for new connections, from its next start); the rules and what happens without one, shown only while they count and kept otherwise, and whether encrypted connections are opened for rules about a path (when never, those rules show as off, with what becomes of their site); **Account**: whether the token is kept from the game. With open files, a line at the network and at the token says how a mod could get around them. A second part, "Access log", is never shown together with these settings, so that what happened is not taken for what is set: two tables, folders and network, of what the game tried to reach, the latest first, read again each second. The first column says in words how the last try ended; only the last one is a setting (Block, Read or Write for the folder, Allow or Block for the whole host), in the same form as in the settings: the chosen way is a pale green tag when it allows and a pale red one when it blocks, the others have no color, and nothing else on the tab has these colors; with a menu for narrower rules or other folders. Where no single rule counts (an allowed or a blocked network, open files) that column is not there, and a line says why the table is empty or cannot decide anything | `flows::access`, `sandbox_support` |
| Advanced | the tab the profile opens on, whether the page goes to the Log tab when the game starts, whether the hashes of the game files are compared at each launch ("Install now" always does), mods check mode, game directory, JVM and game arguments, libraries (list, set, add, remove, reset) | `sandbox_support`, library overrides |
| History | git on/off, remote, changes since the last commit, Commit now, Push now; the commits, 30 at a time, each with what it changed (mods with their versions) when clicked, and Go back, a dialog in which mods, packs and settings are ticked and worlds are not, and which names the worlds that older mods may harm | history API, `Launcher::go_back` |
| Server | "Create server" when the profile has none; then what is installed (or that the profile changed since), whether the user agreed to the Minecraft EULA, the server folder, Install / Install again, Delete (with its world, after a confirmation), Start / Stop / End now; progress of an install; the server's console with a command field; memory and the `server.properties` port, message and player count; the profile mods with a switch each (on: the server gets it; what says whether it works on a server; left-out mods another one needs); the mods of the server alone with Add (the search dialog for the server) and Remove; the server's own git history, the History tab's view for the server folder (its own repository and remote; commits before a start and after the stop). Start before the EULA opens a dialog with "Read the EULA" and "I have read the EULA and agree"; only that button records the agreement | `flows::server`, `flows::history` |

### 6.3 Dialogs

- **New profile** (`views/add_profile.rs`) is the one entry for a
  new profile. Its tabs are "New", "From a modpack" and "From another
  launcher"; each keeps what was entered while another is on show, and a
  dropped file or folder goes to the tab it is for. The tabs are gone once
  an import runs, and when the dialog is opened for a template.
- **New profile, New:** template (none by default), name, group (only when
  there are groups), version (releases
  by default, a switch for snapshots and old versions), loader and its
  version, game directory (own / shared / folder). Version problems show
  inline before saving. With a template the loader comes from it (newest
  stable version, not changeable here) and, each time the version or the
  folder changes, `flows::templates::plan` runs in the background: a
  panel lists each mod and pack of the template with the version it gets
  or why it is left out (no version for this Minecraft, download on
  CurseForge's site only, could not be looked up), and the mods added
  because others need them. Create saves the profile, opens it, names
  what was left out in a notification and installs the plan as one job;
  the packs the template has on are switched on.
- **Templates** (a page, `Route::Templates`): the templates with their
  summary (loader and counts) and description, New profile and Delete on
  each, and "New template": a name and either a loader (empty template)
  or a profile to start from, which shows what the template gets, the
  dependencies left out and the files added by hand that cannot go in.
  The same dialog opens as "Save as template" from a profile's header.
- **A template** (a page, `Route::Template(id)`): name, description and
  loader; the mods, resource packs and shader packs with their icons and
  a button to take each out (packs with On, the shader pack with In use);
  modpacks are a section of their own;
  "Add …" opens the Add mods / packs search, which here only collects
  the selected projects (no versions, no plan) for the Minecraft version
  the template was made from; and the settings new profiles get (memory,
  JVM arguments, the three parts of the sandbox without rules, mods check, each "Default" when unset). Changes
  stay a draft until Save; Discard drops them.
- **New profile, From a modpack:** source (file picker or dropped file, or
  search Modrinth / CurseForge modpacks), then a preview of the plan (Minecraft
  and loader version, file count and size, optional files with switches),
  the profile name, Import, and at the end the blocked-files step
  (section 7).
- **New profile, From another launcher** (`views/migrate.rs`): the
  profiles found in other launchers with a tick each, none set at first, and
  one for all of a launcher and one for all of them, which leave out what was
  copied before and what needs a decision; how long they were played, a button to add that to a profile copied without it, and "Choose
  folder…"; then for each chosen one its name, version, size and what is
  not copied, with one set of ticks for the parts to copy; then Copy as
  one job and a line for each on how it went.
- **Add mods / packs:** search with source filter and a results list where
  each result can be selected; the selection stays while the search text
  or the source changes, and a bar under the results names it. Next shows
  the selection with a version picker per project ("Newest that fits" by
  default) and a button to take one out; a project with no fitting
  version blocks Review until it is taken out. Review builds one plan for
  the whole selection (`plan_install_many` / `plan_add_many`), so shared
  dependencies are added once, a selected mod that another one requires
  stays "asked for", and nothing is downloaded unless every project can
  be installed. The plan lists what is added ("required by …") and
  Install runs it as one job.
- **Details beside the results** (`views/project_details.rs`): wherever
  Ferrite searches Modrinth or CurseForge (Add mods and its Modpacks tab,
  resource packs, shaders, templates, the server's mods, New profile from a
  modpack), a panel right of the list tells about one result: name, author,
  summary, links (its page, source code, issues, wiki, Discord, donations),
  when it was updated, loaders, Minecraft versions, categories, license,
  gallery and the whole description. The first result shows by itself; a
  click on another row shows that one, and only the button picks it. The
  panel stays beside the versions, the plan and the preview of a modpack.
  Below 1000 px of window width there is no room for both: a click on a row
  then puts the details in the place of the list, with "Back to the list"
  and the row's button. The look-up runs beside the search, so the list
  never waits for it, and stays known until the dialog closes; a failed one
  says why, with "Try again".
- **Add mods, Modpacks** (`views/add_modpack.rs`): the second tab of Add mods
  for a profile, its server and a template. The search shows packs that fit
  the profile and marks those it has. Choose reads the pack and shows what
  it adds, what is there already and stays, and a version picker; Add
  modpack runs as one job. For a pack of another Minecraft version or
  loader, from a file or an address, "Make a profile of it instead" goes on
  in New profile. In a template Choose only collects the pack, of any
  Minecraft version.
- **Export mod list** (Mods tab): format (Modrinth `.mrpack` or
  CurseForge `.zip`), then the list as it will be written: every mod it
  names and every jar it leaves out with the reason (the source does not
  know the file, no CurseForge key, file missing). The list holds no mod
  files, so nothing else can stand in for a left-out jar. "Save to" has a
  path field (Downloads and the profile's name by default) and Choose…;
  Save list writes it.
- **Import mod list** (Mods tab): a file field with Choose… and Read,
  then what the list adds to this profile: the install plan as Add mods
  shows it, mods that stay as installed, listed versions swapped for ones
  that fit this profile, and warnings for mods with no fitting version,
  files to download by hand and files nobody knows. The list's overrides
  are not copied. Add mods runs it as one job.
- **What went wrong** (Log tab, after a crash; a panel between the error
  and the log): each cause with a tag, "In the crash" or "A guess", one or
  two sentences, and what to try. Buttons lead to the tabs where the
  fixes are made and to the crash report. The first of them is the
  primary one when the crash itself tells the cause; otherwise "Find
  problem mod" is. A launch from another tab has the first cause in its
  notification when it is certain.
- **Updating one mod** (Mods tab): what "Check for updates" found stays on
  offer until it is made, dismissed or no longer fits the folder, also after
  mods were switched, removed or updated; the look at the folder that this
  needs asks no service for versions. A click updates at once when only that mod
  changes. Otherwise a dialog lists the plan, says which mods are updated
  along and why, and warns of mods that would not fit any more, with
  "Update anyway". Each update that goes along has a switch, on at first.
  It is about the update and not about the mod, unlike the switches in the
  list of mods, so a line below says that the mod stays on, and the line of
  one that is switched off reads "Sodium stays at 0.6.0". The plan is made
  again at each click, so what only that mod needed goes as well and the
  warnings follow; the button waits for it. When all of them cannot be made at once, such as with one
  that has to be downloaded by hand, the panel says why and the others can
  still be made one by one. Eight updates show in the panel, more scroll.
- **Undo update** (Mods tab, and the Log tab after a failed launch): the
  Mods tab has its button beside the filter, which tells how many mods the
  last update changed and when. Once the game failed with it, that is a line
  above the list in the warning colour. The
  panels of a crash and of the mods check have the same button, as the
  primary one, when mods were updated since the game last ran well. It
  never happens without the dialog, which lists each mod with both
  versions, then what the player should know (worlds opened since, jars
  changed by hand, mods that would miss something), then what stays. After
  it, the button offers "Redo update".
- **Fixes in the mods check** (Mods, Log and Server tab, and the panel of
  Find problem mod): below each finding stand the buttons that may settle
  it, the likeliest first. When versions do not fit, there is one for
  either mod ("Change Sodium", "Change Sodium Extra"). A click puts the
  newest version in place that takes the finding away and breaks nothing
  else; when more is to change, or a finding would be left, the dialog of
  an update asks first. The arrow beside every button that changes or adds
  a version opens the list to choose one by hand. What is less likely
  wanted (switching the mod off, ignoring what it says) is under "…". When
  no version settles it, a line below the finding says so. The folder is
  checked again after any change, so a finding goes once it is settled.
  The first 40 findings show.
- **Add mod project** (Mods tab, in the menu beside Add mods): the folder,
  the build command, where the jar is, and whether it is built when something
  changed. Picking a folder fills in what is usual for Gradle and Maven,
  unless something else was typed. A line says that the command runs outside
  of the sandbox. A running build is a line at the top of the tab, with the
  last line of its output and Cancel; one that failed is a panel there, with
  the end of the output and "Build again". The row has a hammer where
  others have their version, and a badge when the source changed, the
  last build failed or none was made yet.
- **Find problem mod** (Mods tab, and the Log tab after a crash): what goes
  wrong (a crash at start, or something the player sees), the world to
  open, and under "More options" the mods that stay in and requirements
  the mods do not declare. The search itself is a panel at the top of the
  Mods tab and not a dialog, because the game is played meanwhile and the
  search may last for days: it shows which start it is and with which
  mods, asks "Is the problem there?", and at the end lists what was found
  with a Remove button for each mod. While it runs, the page's Play button
  is "Pause search".
- **Microsoft sign-in:** checks the keychain first, shows the code with a
  Copy button and "Open sign-in page" (`open_url`), waits with a spinner,
  Cancel at any time.
- **Accounts:** list, select, add offline, remove (with the keychain
  outcome), and "Skin and cape" on each account. Until an account in the
  list is confirmed to own Minecraft (`Account::owns_minecraft`), the
  offline section shows why instead of the name field, and offline
  accounts read "Offline, cannot play yet". Adding and playing check again
  in `ferrite-launcher`, which also looks for the sign-in in the keychain;
  a refused play has a "Go to Accounts" button.
- **Skin and cape** (a page, `Route::Appearance(account id)`, with a back
  button to Accounts): on the left the player drawn by
  `ferrite_skin::render` into a `RenderImage` at the window's pixel
  density, turned by dragging (anywhere on the page once started), with
  Front, Back and an outer-layer switch; on the right, for a Microsoft
  account, the skin (file field with Choose…, Enter and drop; classic or
  slim arms; "Use the default skin") and the owned capes as tiles with
  their outer side and "No cape". Every choice is pending and shown in the
  preview; "Save changes" sends the skin first, then the cape
  (`flows::appearance::apply`), Discard drops them. Under them, "Every
  launch" has the switch "Put this skin and cape back at every launch"
  (`flows::kept_look`): on keeps what Minecraft services show now (not
  pending choices), and later saves on this page become the kept look; a
  note says when the services show something else, which the next launch
  puts back. A play job shows a put-back as a note and a failure as a
  warning. An offline account shows the default skin the game gives its
  name and why it cannot change.

  Under the skin, the **skin library** (`flows::skin_library`): skins
  added from files ("Add skin files…", or "Add to library" for a file
  just chosen) and the own skins Ferrite saw on the user's accounts, as
  tiles with a small front view drawn on a worker thread, the skin's name
  (or whose skin it was) and a note: In use, Kept (the look put back at
  every launch), how long ago it was seen, or Added. Choosing a tile makes
  that skin the pending skin with its arm model, like a file, so "Save
  changes" sends it and a kept look follows; the chosen skin can be
  renamed (Enter) or removed from the library, which changes no account.
  Minecraft services keep no history, so the help text says that earlier
  skins show once Ferrite has seen them.

  Why a turnable 3D preview drawn in software: gpui 0.3 has no 3D or
  custom shader API, and its paths fill only flat polygons, so a model of
  about 70 textured faces would mean thousands of paths per frame. The
  renderer is a few hundred lines of plain Rust (orthographic projection,
  each face filled with an exact affine texture mapping, a depth buffer,
  twice the size averaged down), needs no UI toolkit and is unit tested.
  In an optimized build (the UI's debug build optimizes its dependencies)
  it draws a 480 x 800 picture, the preview on a screen with twice the
  density, in about 20 ms, and the 240 x 400 one in about a quarter of
  that, so it runs on the UI thread while dragging. A 2D front-and-back picture would not show
  the sides, the outer layer's depth or how a cape hangs.
- **Settings:** data folder (read-only, with "Open"), Microsoft client id
  (empty for Ferrite's own), CurseForge API key (stored in the keychain),
  concurrency, theme, the memory of all profiles, on Windows a switch for
  rules about the network (Windows asks for an administrator; it cannot be
  switched again until the service is there or gone), and a collapsed "Mirrors"
  section for the endpoint URLs.
- **Memory** (`memory_field.rs`; Versions & Java, Settings, a template, the
  Server tab): who decides, a slider as long as the computer's memory in
  steps of 512 MB, and the exact number beside it, which also takes "6 GB".
  Without an amount of its own a profile shows the default for all profiles,
  or about what Java takes (a quarter of the computer's memory); moving the
  slider gives it an amount of its own. The slider is amber above three
  quarters of the computer's memory and red from nine tenths on, with a line
  that says why. A server does not go by the default, because it runs beside
  the game. The first heap size (`-Xms`) only shows when it is set or asked
  for.

### 6.4 Texts

- What a page or a control already shows is not said again below it.
- Help under a control is one short sentence, and only where a player could
  choose wrongly without it. What is rarely needed is in the control's
  tooltip or in [usage.md](usage.md).
- A question or a warning says what is lost, what stays and what cannot be
  known. Making it shorter never leaves one of these out.

## 7. Errors and confirmation-style flows

Where things show:

| Situation | Shown as |
| --- | --- |
| Invalid input in a form (name, version, path) | inline under the field; Save disabled |
| A job failed in the background | notification with the problem title and a "Details" button; the job row keeps the full cause chain with Copy |
| A job failed in an open dialog | inline at the bottom of the dialog, the dialog stays open |
| `LaunchEvent::Warning`, sandbox warnings, Java mismatch | collected on the job, a warning badge, and a banner on the Log tab |
| Problems with a fix | the hint becomes a button: "Sign in again", "Install", "Open page", "Set CurseForge key", "Choose Java" |

The CLI's confirmation-style flags map to explicit steps:

| CLI | UI |
| --- | --- |
| `--dry-run` | a preview step in the dialog (plan or new profile shown first, then Confirm). Always shown for mod, pack and modpack plans. |
| `--force` after a failed version check | the errors are listed, Save stays the main button only when the check passed; otherwise a secondary "Save anyway" |
| Mods check `Strict` failing before launch | on the Log tab: "Open Mods" and "Start anyway" (once, like `--skip-mod-check`), and under them every error and warning in a list that scrolls, so that the buttons are in sight however long it is, each with buttons that may settle it (section 6.3). Once nothing is left, "Play" takes the place of "Start anyway". The server's check has the same on the Server tab |
| `mod remove` of a mod others require | a confirmation naming the mods that need it |
| `mod remove --with-unused` | an unchecked "Also remove Sodium, which no other mod needs without Iris", naming the mods only this one still needed; shown only when there are any. Mods pulled in as dependencies carry no tag in the list and stay by default, since players use many of them (Sodium with Iris) on their own |
| `profile delete` | a confirmation with an unchecked "Also delete the game folder (saves, mods, options)" when the profile has its own folder |
| CurseForge files the author keeps on CurseForge | a list with "Open page" per file, "Look in Downloads again" (fill) and the folder used; the profile can be played once all are in place |
| Keychain not working before sign-in | the sign-in dialog stops with the problem before any code is shown |
| Git push failed after the game | a warning notification; the commit itself is kept |

## 8. Theme and icon

- **Colours** come from the icon's palette, set as gpui-component theme
  tokens in `theme.rs`, never written in views:
  - accent `#E8914A` (rust orange), pressed `#CF6223`, highlight `#FFC766`
    (the glowing notch) for focus rings and progress;
  - dark surfaces from the icon tile, `#16171B` and `#30323A`;
  - a light theme with the same accent on neutral greys;
  - a black theme, chosen only by hand: every surface is `#000000`, thin
    lines part them, and only cards, buttons, menus and the row under the
    pointer are lighter.
- **Light or dark** follows the system (`window_appearance`), with an
  override in Settings (Light, Dark or Black). `settings.json` keeps Black
  as `"theme": "dark"` with `"theme_black": true`, so a Ferrite from before
  it reads the file and shows Dark.
- **Fonts:** the system UI font. Japanese and other CJK text needs font
  fallback to work; this is checked on all three systems at the first
  milestone, since mod names and profile names can be in any script.
- **Icon in the UI:** `ferrite-mark.svg` (the block without the tile) in
  the sidebar header and empty states, embedded through an `AssetSource`.
- **Icon of the app:**
  - Linux: `WindowOptions::app_id = "ferrite"`, a `ferrite.desktop` with
    `Icon=ferrite`, and the `linux/hicolor` tree installed (Wayland has no
    per-window icon).
  - Windows: `ferrite.ico` embedded by `build.rs`.
  - macOS: `ferrite.icns` in the `.app` bundle.

## 9. Packaging

Packaging is its own step after the screens work: an `.app` bundle on
macOS, a portable `.exe` plus installer on Windows, a `.desktop` file with
icons (and later Flatpak or AppImage) on Linux. Unsigned macOS builds hit
the keychain prompt described under "Because of library", so signing
matters there.

*As built* (step 2i), each script builds both programs in release mode:

| OS | Script | Result |
| --- | --- | --- |
| Linux | `packaging/linux/install.sh` | binaries, `.desktop` entry (with `Exec` pointing at the installed program) and hicolor icons under `~/.local`, `PREFIX` or `DESTDIR`; `--uninstall` |
| macOS | `packaging/macos/bundle.sh` | `dist/macos/Ferrite.app` (Info.plist, `ferrite.icns`, the command inside `Contents/MacOS`) and a zip; signed with `SIGN_IDENTITY`, ad hoc otherwise |
| Windows | `packaging/windows/package.ps1` + `ferrite.iss` | portable zip, and an Inno Setup installer (per user by default) when `iscc` is installed; `ui/build.rs` embeds the icon and release builds use the windows subsystem |

Only the Linux script was run (into a temporary prefix); the macOS and
Windows ones were written without access to those systems. Flatpak,
AppImage, notarization and code signing on Windows are still to do.

## 10. Testing

| Layer | How |
| --- | --- |
| `ferrite-app` | ordinary unit tests with the in-memory `Transport` and temp dirs: flows, progress folding, problem mapping, job runner (cancel, coalescing, per-profile lock). |
| CLI on top of `ferrite-app` | the existing `tests/e2e/*.sh` must pass unchanged after the move; they are the guard that behaviour did not change. |
| Models and views | `#[gpui::test]` with `TestAppContext`: a fake `Services` (pointing at a temp root and the in-memory transport) drives jobs; tests check that events reach `Job`, that models reload after a job, that forms block invalid input, that routes change. |
| Whole app | an end-to-end run against the same fake mirror and fake Modrinth / CurseForge servers the CLI tests use (`FERRITE_ROOT` and the mirror variables work for the UI too), driven by a test that opens the window, creates a profile, launches the fake game and reads its console. Runs in CI inside a headless Wayland compositor (sway with `WLR_BACKENDS=headless`, or weston's headless backend) with software rendering (Mesa's lavapipe for wgpu); screenshots with `grim`. Xvfb is not used, since the UI has no X11 backend. The fake game itself still needs an X server only if it opens a window, which it does not. |
| Real services | a manual checklist with screenshots, like the earlier real-server test of the CLI, on Linux Wayland (GNOME and KDE at least), and on Windows and macOS when available. |

## 11. Staged plan

Each step ends with tests green and a commit per change.

| Step | Scope | Done when |
| --- | --- | --- |
| 2a | `ferrite-app`: services, settings, jobs, progress, problems, flows; CLI moved onto it; neutral error texts | `cargo test --workspace` and all e2e scripts pass; the CLI behaves as before |
| 2b | `ferrite-ui` skeleton: gpui start-up, theme, icon, window, sidebar with profiles, empty state, settings page (read and save) | runs on Linux Wayland (GNOME and KDE), with its own title bar and the icon from the `.desktop` file; a clear message without Wayland; CJK text renders |
| 2c | Jobs and Play: install with progress, launch, console, Stop, mods-check dialog, jobs panel; accounts (offline and Microsoft sign-in) | the fake game starts from the UI and its output shows; a real game starts on Linux |
| 2d | Profiles: new, edit (Versions & Java with the version check), copy, delete | every profile setting the CLI has can be changed |
| 2e | Mods tab and dependency overrides | search, add with plan, update, remove, check against the fake APIs |
| 2f | Resource packs and shaders tabs | same, plus switching packs and the shader mod |
| 2g | Modpack import dialog, including blocked files | the e2e packs import from the UI |
| 2h | Advanced (sandbox, libraries, arguments) and History tabs | everything in section 1 is reachable |
| 2i | Packaging per OS; README "Stage 2" limitations filled in | installable builds on each OS |

State (December 2026): all steps are built, with a commit per change and
the tests and e2e scripts green after each. Every "Done when" was checked
on Linux under a headless sway session against the fake servers, with
these exceptions: GNOME and KDE were not tried (2b), no real game was
started from the window (2c, only the fake game), and Windows and macOS
builds were neither made nor run (2i).

## Decisions

The owner chose the recommended answer to each question below.

1. **Component library:** use gpui-component (recommended; it has the
   input, dialogs, tables and themes we need, and pins the same gpui), or
   build our own widgets on bare gpui (more control, much more work).
2. **UI language:** English only at first (recommended, with all text
   in one place so a Japanese translation can follow), or Japanese and
   English from the start.
3. **Microsoft client id:** at first the CLI required `--client-id` and the
   UI asked for one in Settings. Now that the project has its own approved
   Azure application, both use its id unless another is given.
4. **CurseForge API key:** stored in the keychain from Settings
   (recommended), or kept like the CLI (environment variable only).
5. **Where the console lives:** a Log tab in the profile (recommended
   first), or a separate window per running game (gpui supports several
   windows; can be added later).
6. **Toolchain:** the UI crate on the latest stable Rust while the core
   stays on 1.85 (recommended), or raise the whole workspace (which would
   also allow `keyring` 4).
