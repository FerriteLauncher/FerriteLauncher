# Ferrite built with Nix, for flake.nix at the top of the repository:
#
#   ferrite     the window, the command, the desktop entry and the icons
#   cli, ui     the two programs on their own
#   portable    the two programs without references to /nix/store, for
#               computers without Nix (see below)
#   core-tests  the unit tests of the core crates
#   ui-tests    the tests of the desktop app
#   shell       what `nix develop` offers
{
  lib,
  stdenv,
  mkShell,
  rust_1_100,
  makeRustPlatform,
  symlinkJoin,
  runCommandCC,
  nukeReferences,
  perl,
  pkg-config,
  fontconfig,
  libxkbcommon,
  wayland,
  vulkan-loader,
  libGL,
  patchelf,
  darwin,
  git,
  bubblewrap,
  makeWrapper,
  libx11,
  libxcursor,
  libxext,
  libxi,
  libxinerama,
  libxrandr,
  libxxf86vm,
  libdecor,
  alsa-lib,
  libjack2,
  libpulseaudio,
  pipewire,
  udev,
  flite,
}:

let
  # The desktop app needs a newer Rust than nixpkgs uses by default.
  rust = rust_1_100.packages.stable;
  rustPlatform = makeRustPlatform { inherit (rust) cargo rustc; };

  root = ../..;
  # Only what the build reads, so that a change to the docs rebuilds nothing.
  sourceOf =
    paths:
    lib.fileset.toSource {
      inherit root;
      fileset = lib.fileset.unions paths;
    };
  coreFiles = [
    (root + "/Cargo.toml")
    (root + "/Cargo.lock")
    (root + "/crates")
  ];
  uiFiles = coreFiles ++ [
    (root + "/ui")
    (root + "/assets")
  ];

  inherit (stdenv.hostPlatform) isLinux isDarwin;

  # Libraries that the game opens by name while it runs, so that a Java
  # from /nix/store finds them: GLFW's for its window on X11 and Wayland
  # (without libXcursor and libXi the pointer is not hidden and turning
  # the view goes wrong under Xwayland), OpenAL's for sound, udev for
  # OSHI, Vulkan for mods that draw with it, flite for the narrator, and
  # libstdc++ for mods with natives. Ferrite puts a folder in front of the
  # game's LD_LIBRARY_PATH only when the system lacks one of its libraries
  # that the game opens (OPENED in crates/ferrite-launcher/src/
  # game_libraries.rs); Ferrite's own programs do not load them.
  gameLibraries = [
    libx11
    libxcursor
    libxext
    libxi
    libxinerama
    libxrandr
    libxxf86vm
    libGL
    wayland
    libxkbcommon
    libdecor
    alsa-lib
    libjack2
    libpulseaudio
    pipewire
    udev
    vulkan-loader
    flite
    (lib.getLib stdenv.cc.cc)
  ];

  # Nixpkgs asks for its own AWS-LC and OpenSSL. The versions in Cargo.lock
  # are built from source and linked in instead, as outside Nix, so the
  # programs need neither library to start.
  bundledCrypto = ''
    export AWS_LC_SYS_USE_SYSTEM=0 OPENSSL_NO_VENDOR=0
  '';

  # Without this the programs would need the very newest glibc; see the file.
  oldGlibc = runCommandCC "old-glibc.o" { } ''
    $CC -O2 -Wall -fno-builtin -ffunction-sections -c ${./old-glibc.c} -o $out
  '';
  linkerFlags = lib.optionalAttrs isLinux {
    NIX_LDFLAGS = toString (
      [ oldGlibc ]
      ++ map (name: "--wrap=${name}") [
        "acosf"
        "acoshf"
        "asinf"
        "atan2f"
        "cosh"
        "coshf"
        "hypotf"
        "sinh"
        "sinhf"
        "__isoc23_sscanf"
        "__isoc23_strtol"
        "__isoc23_strtoul"
        # Rust's standard library does without these when they are missing.
        # They have no definition in old-glibc.c, so they always are.
        "pidfd_getpid"
        "pidfd_spawnp"
      ]
      ++ [ "-lm" ]
    );
  };

  core = {
    version = (lib.importTOML (root + "/Cargo.toml")).workspace.package.version;
    src = sourceOf coreFiles;
    cargoLock.lockFile = root + "/Cargo.lock";
    strictDeps = true;
    nativeBuildInputs = [ perl ]; # OpenSSL's build
    preBuild = bundledCrypto;
    preCheck = bundledCrypto;
  };

  # ui/ is a workspace of its own with its own Cargo.lock.
  desktop = {
    version = (lib.importTOML (root + "/ui/Cargo.toml")).package.version;
    src = sourceOf uiFiles;
    cargoRoot = "ui";
    buildAndTestSubdir = "ui";
    cargoLock.lockFile = root + "/ui/Cargo.lock";
    strictDeps = true;
    nativeBuildInputs = [ perl ] ++ lib.optional isLinux pkg-config;
    # FreeType is built from source by its crate and linked in, so that the
    # portable copy starts where the system has none (NixOS with nix-ld).
    preBuild = bundledCrypto + lib.optionalString isLinux "export FREETYPE2_NO_PKG_CONFIG=1\n";
    preCheck = bundledCrypto;
    buildInputs = lib.optionals isLinux [
      fontconfig
      libxkbcommon
      wayland
    ];
    # The build script of gpui's Metal renderer looks for the gpui crate next
    # to its own, without a version in the name, and otherwise asks cargo in
    # a way that needs the network.
    postPatch = lib.optionalString isDarwin ''
      (cd "$cargoDepsCopy" && ln -s gpui-[0-9]* gpui)
    '';
    # Apple's Metal compiler comes with Xcode only, so the shaders are
    # compiled when the app starts instead.
    buildFeatures = lib.optional isDarwin "gpui_platform/runtime_shaders";
  };

  # The tests run once and are thrown away, so nothing is spent on making
  # them fast or debuggable. ui/Cargo.toml optimizes the dependencies of
  # debug builds for people who start the window from one.
  forTests = {
    dontCargoBuild = true;
    checkType = "debug";
    env.CARGO_PROFILE_DEV_DEBUG = "0";
    installPhase = "touch $out";
  };

  meta = {
    homepage = "https://github.com/FerriteLauncher/FerriteLauncher";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux ++ lib.platforms.darwin;
  };
in
rec {
  cli = rustPlatform.buildRustPackage (
    core
    // {
      pname = "ferrite-cli";
      cargoBuildFlags = [ "--package=ferrite-cli" ];
      doCheck = false; # core-tests
      env = linkerFlags;
      meta = meta // {
        description = "Command of the Ferrite Minecraft launcher";
        mainProgram = "ferrite";
      };
    }
  );

  ui = rustPlatform.buildRustPackage (
    desktop
    // {
      pname = "ferrite-ui";
      doCheck = false; # ui-tests
      env = linkerFlags;
      # Opened by name while running, so the linker did not record them.
      postFixup = lib.optionalString isLinux ''
        patchelf --add-rpath ${
          lib.makeLibraryPath [
            libGL
            vulkan-loader
            wayland
          ]
        } $out/bin/ferrite-ui
      '';
      meta = meta // {
        description = "Window of the Ferrite Minecraft launcher";
        mainProgram = "ferrite-ui";
      };
    }
  );

  ferrite = symlinkJoin {
    name = "ferrite-${desktop.version}";
    paths = [
      ui
      cli
    ];
    nativeBuildInputs = lib.optional isLinux makeWrapper;
    postBuild = lib.optionalString isLinux ''
      for program in ferrite ferrite-ui; do
        wrapProgram $out/bin/$program \
          --prefix FERRITE_GAME_LIBRARY_PATH : ${lib.makeLibraryPath gameLibraries}
      done
      install -Dm644 ${root + "/ui/linux/ferrite.desktop"} $out/share/applications/ferrite.desktop
      mkdir -p $out/share/icons
      cp -r ${root + "/assets/icons/linux/hicolor"} $out/share/icons/hicolor
    '';
    meta = ui.meta // {
      description = "Minecraft: Java Edition launcher";
    };
  };

  core-tests = rustPlatform.buildRustPackage (
    core
    // forTests
    // {
      pname = "ferrite-core-tests";
      cargoTestFlags = [ "--workspace" ];
      nativeCheckInputs = [ git ] ++ lib.optional isLinux bubblewrap;
      # Tests of ferrite_multiplayer::status ask servers of their own.
      __darwinAllowLocalNetworking = true;
    }
  );

  ui-tests = rustPlatform.buildRustPackage (
    desktop
    // forTests
    // {
      pname = "ferrite-ui-tests";
      checkFeatures = desktop.buildFeatures;
      cargoTestFlags = [
        "--config"
        "profile.dev.package.'*'.opt-level=0"
      ];
    }
  );

  # Programs built by Nix load their libraries from /nix/store, so they do
  # not start on a computer without it, and on one with Nix but not NixOS
  # the window finds no graphics driver. This copy uses the system's own
  # libraries instead: on Linux glibc 2.34 or later, FreeType, libxkbcommon,
  # Wayland and Vulkan, on macOS what every Mac has. CI offers it for
  # download.
  portable = stdenv.mkDerivation {
    pname = "ferrite-portable";
    inherit (desktop) version;
    dontUnpack = true;
    nativeBuildInputs = [
      nukeReferences
    ]
    ++ (if isDarwin then [ darwin.autoSignDarwinBinariesHook ] else [ patchelf ]);
    installPhase = ''
      install -Dm755 -t $out/bin ${cli}/bin/ferrite ${ui}/bin/ferrite-ui
    ''
    + lib.optionalString isLinux ''
      patchelf --remove-rpath --set-interpreter ${
        {
          x86_64 = "/lib64/ld-linux-x86-64.so.2";
          aarch64 = "/lib/ld-linux-aarch64.so.1";
        }
        .${stdenv.hostPlatform.parsed.cpu.name}
      } $out/bin/*
      for program in $out/bin/*; do
        objdump -T "$program" | grep -o 'GLIBC_[0-9.]*' | sort -Vu >versions
        newest=$(tail -n1 versions)
        echo "$program needs $newest"
        if [ "$(printf '%s\n' "$newest" GLIBC_2.34 | sort -V | tail -n1)" != GLIBC_2.34 ]; then
          objdump -T "$program" | grep -F "($newest)"
          echo "add these to old-glibc.c, or raise the version here and in docs/ci.md" >&2
          exit 1
        fi
      done
    ''
    + lib.optionalString isDarwin ''
      for program in $out/bin/*; do
        for library in $(otool -L "$program" | awk '/^\t\/nix\/store/ { print $1 }'); do
          case $library in
            */libiconv.2.dylib | */libc++.1.dylib | */libobjc.A.dylib) ;;
            *) echo "macOS has no $library to use instead" >&2; exit 1 ;;
          esac
          install_name_tool -change "$library" "/usr/lib/''${library##*/}" "$program"
        done
      done
    ''
    + ''
      # What is left are names of folders in /nix/store that nothing opens.
      nuke-refs $out/bin/*
    '';
    dontPatchELF = true;
    allowedReferences = [ ];
    inherit (ferrite) meta;
  };

  shell = mkShell {
    packages = [
      rust.cargo
      rust.rustc
      rust.clippy
      rust.rustfmt
    ];
    inputsFrom = [
      cli
      ui
    ];
  };
}
