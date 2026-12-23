use std::io::Write;
use std::time::Instant;

use ferrite_process::crash::StartLog;
use ferrite_profile::ModLoader;

use super::*;

/// What the real game wrote (see `ferrite_process::crash::clues`).
macro_rules! sample {
    ($name:literal) => {
        include_str!(concat!("../../../ferrite-process/fixtures/crash/", $name))
    };
}

/// A game directory with mods, for Minecraft 1.21.1.
struct Game {
    dir: tempfile::TempDir,
    env: Environment,
    overrides: Overrides,
}

impl Game {
    fn new(loader: ModLoader) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("mods")).unwrap();
        let mut env = Environment::new(loader);
        env.minecraft = Some("1.21.1".to_owned());
        env.java = Some(21);
        Self {
            dir,
            env,
            overrides: Overrides::default(),
        }
    }

    /// Put in the mod `id` with the given classes (or other files), each
    /// with what follows a `=` in it.
    /// `more` goes into its metadata.
    fn with(self, id: &str, more: &str, entries: &[&str]) -> Self {
        let name = format!("{}{} Mod", id[..1].to_uppercase(), &id[1..]);
        let (file, text) = match self.env.loader {
            ModLoader::Fabric => (
                "fabric.mod.json",
                format!(
                    r#"{{"schemaVersion":1,"id":"{id}","version":"1.2.3","name":"{name}"{more}}}"#
                ),
            ),
            ModLoader::NeoForge => (
                "META-INF/neoforge.mods.toml",
                format!(
                    "modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\nlicense=\"MIT\"\n[[mods]]\n\
                     modId=\"{id}\"\nversion=\"1.2.3\"\ndisplayName=\"{name}\"\n{more}"
                ),
            ),
        };
        let path = self.dir.path().join(format!("mods/{id}.jar"));
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file(file, opts).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
        for entry in entries {
            let (name, content) = entry.split_once('=').unwrap_or((entry, ""));
            zip.start_file(name, opts).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        self
    }

    fn explain(&self, record: CrashRecord) -> Vec<CrashCause> {
        explain_in(self.dir.path(), Some(&self.env), &self.overrides, record).causes
    }

    fn report(&self, text: &str) -> Vec<CrashCause> {
        self.explain(CrashRecord {
            failures: StartLog::default().failures(Some(text)),
            ..CrashRecord::default()
        })
    }

    fn log(&self, text: &str) -> Vec<CrashCause> {
        self.explain(record_of_log(text))
    }
}

fn record_of_log(text: &str) -> CrashRecord {
    let (mut log, now) = (StartLog::default(), Instant::now());
    text.lines().for_each(|l| log.line(l, now));
    CrashRecord {
        failures: log.failures(None),
        refused: log.refused(),
        ..CrashRecord::default()
    }
}

/// `[!]` stands before what is in the record, `[?]` before a guess.
fn lines(causes: &[CrashCause]) -> Vec<String> {
    let mut out = Vec::new();
    for c in causes {
        let mark = match c.basis {
            Basis::Record => "[!]",
            Basis::Guess => "[?]",
        };
        out.push(format!("{mark} {}", c.message()));
        out.extend(c.fixes.iter().map(|f| format!("  - {}", f.message())));
    }
    out
}

use ModLoader::{Fabric, NeoForge};

#[test]
fn a_method_that_another_mod_lacks() {
    let expected = [
        "[!] Oldcaller Mod 1.2.3 uses newer() of ex.libby.Api, which Libby Mod 1.2.3 does not have.",
        "  - Update Oldcaller Mod.",
        "  - Update Libby Mod.",
        "  - Remove Oldcaller Mod, or try the game without it.",
    ];
    let game = Game::new(Fabric)
        .with("oldcaller", "", &["ex/oldcaller/Init.class"])
        .with("libby", "", &["ex/libby/Api.class"])
        .with("other", "", &["ex/other/Init.class"]);
    let causes = game.report(sample!("fabric-missing-method.txt"));
    assert_eq!(lines(&causes), expected);
    assert_eq!(
        causes[0].who.as_ref().unwrap().file.as_deref(),
        Some("oldcaller.jar")
    );

    let game = Game::new(NeoForge)
        .with("oldcaller", "", &["ex/oldcaller/M.class"])
        .with("libby", "", &["ex/libby/Api.class"]);
    let causes = game.report(sample!("neoforge-missing-method.txt"));
    assert_eq!(lines(&causes), expected);
}

#[test]
fn a_class_that_nothing_has() {
    let game = Game::new(Fabric).with("noclass", "", &["ex/noclass/Init.class"]);
    let text = sample!("fabric-missing-class.txt");
    assert_eq!(
        lines(&game.report(text)),
        [
            "[!] Noclass Mod 1.2.3 uses the class ex.absent.Gone, which no installed mod has.",
            "  - Look on the page of Noclass Mod for other mods it needs.",
            "  - Update Noclass Mod.",
            "  - Remove Noclass Mod, or try the game without it.",
        ]
    );
    // Another version of an installed mod has such classes.
    let game = game.with("absent", "", &["ex/absent/deep/Other.class"]);
    assert_eq!(
        lines(&game.report(text))[..3],
        [
            "[!] Noclass Mod 1.2.3 uses the class ex.absent.Gone, which Absent Mod 1.2.3 does \
             not have.",
            "  - Update Noclass Mod.",
            "  - Update Absent Mod.",
        ]
    );
    // The game's own class: made for another version of it.
    let text = text
        .replace("ex/absent/Gone", "net/minecraft/class_9999")
        .replace("ex.absent.Gone", "net.minecraft.class_9999");
    assert_eq!(
        lines(&game.report(&text))[..2],
        [
            "[!] Noclass Mod 1.2.3 uses the class net.minecraft.class_9999, which this version \
             of the game or its mod loader does not have.",
            "  - Get the version of Noclass Mod that is made for Minecraft 1.21.1.",
        ]
    );
}

#[test]
fn a_missing_class_is_blamed_on_the_mod_that_uses_it() {
    // As with Iris 1.7.3 and Sodium 0.6.13: Iris makes a class of the game
    // use an old class of Sodium's, and the game loads it for Sodium.
    let report = "java.lang.RuntimeException: Could not execute entrypoint stage 'client' due \
to errors, provided by 'libby' at 'ex.libby.Init'!
\tat net.fabricmc.loader.impl.FabricLoaderImpl.x(FabricLoaderImpl.java:418)
Caused by: java.lang.NoClassDefFoundError: ex/old/Thing
\tat java.base/java.lang.ClassLoader.defineClass1(Native Method)
\tat net.fabricmc.loader.impl.launch.knot.KnotClassLoader.loadClass(KnotClassLoader.java:119)
\tat knot//net.minecraft.class_1921.<clinit>(class_1921.java:719)
\tat knot//ex.libby.Init.onInitializeClient(Init.java:26)
";
    let uses = ["ex/user/Main.class=\u{1}\0\u{c}ex/old/Thing"];
    let game = Game::new(Fabric)
        .with("libby", "", &["ex/libby/Init.class"])
        .with("user", "", &uses);
    assert_eq!(
        lines(&game.report(report))[0],
        "[!] User Mod 1.2.3 uses the class ex.old.Thing, which no installed mod has."
    );
    // With two that use it, or none, only the mod that failed is known.
    let failed = "[!] Libby Mod 1.2.3 failed while the game was loading it: \
                  java.lang.ClassNotFoundException";
    let failed = failed.replace(
        "ClassNotFoundException",
        "NoClassDefFoundError: ex/old/Thing",
    );
    for game in [
        game.with("other", "", &uses),
        Game::new(Fabric).with("libby", "", &["ex/libby/Init.class"]),
    ] {
        assert_eq!(lines(&game.report(report))[0], failed);
    }
}

#[test]
fn a_mod_that_needs_a_newer_java() {
    let game = Game::new(Fabric).with("newjava", "", &["ex/newjava/Init.class"]);
    let causes = game.report(sample!("fabric-newer-java.txt"));
    assert_eq!(
        lines(&causes),
        [
            "[!] Newjava Mod 1.2.3 needs Java 25, and the game ran with Java 21.",
            "  - Let the profile use Java 25.",
            "  - Get the version of Newjava Mod that is made for Minecraft 1.21.1.",
        ]
    );
    assert_eq!(causes[0].fixes[0].place(), Some(FixPlace::Versions));
    // The mod is not there any more.
    let causes = Game::new(Fabric).report(sample!("fabric-newer-java.txt"));
    assert_eq!(
        lines(&causes),
        [
            "[!] A mod needs Java 25, and the game ran with Java 21.",
            "  - Let the profile use Java 25.",
        ]
    );
}

#[test]
fn a_change_that_could_not_be_made() {
    for (loader, text, class) in [
        (
            Fabric,
            sample!("fabric-mixin.log"),
            "net.minecraft.class_442",
        ),
        (
            NeoForge,
            sample!("neoforge-mixin.log"),
            "net.minecraft.client.gui.screens.TitleScreen",
        ),
    ] {
        let game = Game::new(loader).with("badmixin", "", &["badmixin.mixins.json"]);
        assert_eq!(
            lines(&game.log(text)),
            [
                &format!(
                    "[!] A change that Badmixin Mod 1.2.3 makes to the class {class} could not \
                     be made. It may be made for another version, or another mod changes the \
                     same place."
                ),
                "  - Get the version of Badmixin Mod that is made for Minecraft 1.21.1.",
                "  - Remove Badmixin Mod, or try the game without it.",
            ]
        );
        // Without the mod's id, by the file of the change.
        let nameless = text.replace(" from mod badmixin", "");
        assert_eq!(game.log(&nameless), game.log(text));
    }
}

#[test]
fn code_that_was_running_is_a_guess() {
    let game = Game::new(NeoForge)
        .with("ticker", "", &["ex/ticker/H.class"])
        .with("other", "", &["ex/other/M.class"]);
    let expected = [
        "[?] The error came from Ticker Mod 1.2.3.",
        "  - Update Ticker Mod.",
        "  - Remove Ticker Mod, or try the game without it.",
    ];
    assert_eq!(lines(&game.report(sample!("neoforge-tick.txt"))), expected);

    // Code that a mod added to a class of the game.
    let game = Game::new(Fabric).with("rendermixin", "", &[]);
    assert_eq!(
        lines(&game.report(sample!("fabric-mixin-method.txt")))[0],
        "[?] The error came from Rendermixin Mod 1.2.3."
    );

    // A library's error, reached from a mod, by way of Fabric API.
    let report = "---- Minecraft Crash Report ----
java.lang.NullPointerException: x
\tat java.base/java.util.Objects.requireNonNull(Objects.java:233)
\tat knot//ex.libby.Api.draw(Api.java:1)
\tat knot//ex.user.Screen.draw(Screen.java:1)
\tat knot//net.fabricmc.fabric.impl.Events.run(Events.java:1)
\tat knot//net.minecraft.class_310.method_1523(class_310.java:1285)
";
    let game = Game::new(Fabric)
        .with("fabric-api", "", &["net/fabricmc/fabric/impl/Events.class"])
        .with("libby", "", &["ex/libby/Api.class"])
        .with("user", "", &["ex/user/Screen.class"]);
    let causes = game.report(report);
    let messages: Vec<String> = causes.iter().map(CrashCause::message).collect();
    assert_eq!(
        messages,
        [
            "The error came from Libby Mod 1.2.3.",
            "User Mod 1.2.3 was at work when the game crashed.",
        ]
    );
    assert!(causes.iter().all(|c| c.basis == Basis::Guess));
}

#[test]
fn a_mod_that_failed_to_load_is_in_the_record_and_its_helper_a_guess() {
    let report = "java.lang.RuntimeException: Could not execute entrypoint stage 'main' due to \
errors, provided by 'user' at 'ex.user.Init'!
\tat net.fabricmc.loader.impl.FabricLoaderImpl.x(FabricLoaderImpl.java:418)
Caused by: java.lang.IllegalStateException: no
\tat knot//ex.libby.Api.start(Api.java:1)
\tat knot//ex.user.Init.onInitialize(Init.java:1)
";
    let game = Game::new(Fabric)
        .with("libby", "", &["ex/libby/Api.class"])
        .with("user", "", &["ex/user/Init.class"]);
    assert_eq!(
        lines(&game.report(report)),
        [
            "[!] User Mod 1.2.3 failed while the game was loading it: \
             java.lang.IllegalStateException: no",
            "  - Update User Mod.",
            "  - Remove User Mod, or try the game without it.",
            "[?] The error came from Libby Mod 1.2.3.",
            "  - Update Libby Mod.",
            "  - Remove Libby Mod, or try the game without it.",
        ]
    );
    let damaged = report.replace(
        "java.lang.IllegalStateException: no",
        "com.google.gson.JsonSyntaxException: End of input",
    );
    assert_eq!(
        lines(&game.report(&damaged))[..2],
        [
            "[!] User Mod 1.2.3 could not read a file, which may be its settings: \
             com.google.gson.JsonSyntaxException: End of input",
            "  - Move the settings of User Mod out of the config folder; it then makes new ones.",
        ]
    );
}

#[test]
fn refused_mods_are_explained_by_what_their_jars_say() {
    let needs = r#","depends":{"libby":">=2.0.0","absentlib":">=1.0"}"#;
    let game = Game::new(Fabric)
        .with("needy", needs, &[])
        .with("libby", "", &[]);
    assert_eq!(
        lines(&game.log(sample!("fabric-needs.log"))),
        [
            "[!] Needy Mod 1.2.3 requires absentlib >=1.0, which is not installed.",
            "  - Install absentlib (>=1.0).",
            "  - Remove Needy Mod, or try the game without it.",
            "[!] Needy Mod 1.2.3 requires libby >=2.0.0, but libby 1.2.3 (libby.jar) is installed.",
            "  - Get another version of Libby Mod (>=2.0.0).",
            "  - Update Needy Mod.",
        ]
    );
    // What several mods miss is told once.
    let game = Game::new(Fabric)
        .with("a1", r#","depends":{"lib":">=1"}"#, &[])
        .with("b1", r#","depends":{"lib":">=1"}"#, &[]);
    let told = |game: &Game| lines(&game.log(sample!("fabric-needs.log")));
    let install = "[!] A1 Mod 1.2.3 requires lib >=1, which is not installed. B1 Mod needs it too.";
    assert_eq!(told(&game), [install, "  - Install lib (>=1)."]);
    let game = game.with("c1", r#","depends":{"lib":"*"}"#, &[]).with(
        "d1",
        r#","depends":{"lib":"*"}"#,
        &[],
    );
    assert_eq!(
        told(&game),
        [
            "[!] A1 Mod 1.2.3 requires lib >=1, which is not installed. B1 Mod and 2 other mods \
             need it too.",
            "  - Install lib.",
        ]
    );
    // Where the jars tell nothing, the loader's own words are left.
    let quiet = Game::new(Fabric).with("needy", "", &[]);
    let causes = quiet.log(sample!("fabric-needs.log"));
    assert_eq!(causes.len(), 1);
    assert!(
        causes[0]
            .message()
            .starts_with("The mod loader refused the mods: Mod 'Needy Mod' (needy) 1.2.3 requires")
    );

    let needs = "[[dependencies.needy]]\nmodId=\"libby\"\ntype=\"required\"\n\
                 versionRange=\"[2,)\"\nordering=\"NONE\"\nside=\"BOTH\"\n";
    let game = Game::new(NeoForge)
        .with("needy", needs, &[])
        .with("libby", "", &[]);
    assert_eq!(
        lines(&game.report(sample!("neoforge-needs.txt"))),
        [
            "[!] Needy Mod 1.2.3 requires libby [2,), but libby 1.2.3 (libby.jar) is installed.",
            "  - Get another version of Libby Mod ([2,)).",
            "  - Update Needy Mod.",
        ]
    );
}

#[test]
fn memory_java_and_the_graphics_driver() {
    let game = Game::new(Fabric).with("eater", "", &["ex/eater/Init.class"]);
    assert_eq!(
        lines(&game.report(sample!("fabric-out-of-memory.txt"))),
        [
            "[!] The game ran out of its memory.",
            "  - Give the game more memory.",
            "[?] The error came from Eater Mod 1.2.3.",
            "  - Update Eater Mod.",
            "  - Remove Eater Mod, or try the game without it.",
        ]
    );
    let first = |text: &str| lines(&game.log(text))[..2].to_vec();
    assert_eq!(
        first(sample!("fabric-no-opengl.log")),
        [
            "[!] The game could not open its window: GLFW error 65542: GLX: GLX extension not \
             found.",
            "  - Update the graphics driver.",
        ]
    );
    assert_eq!(
        first("#\n# Problematic frame:\n# C  [nvoglv64.dll+0x12]\n"),
        [
            "[!] Java itself crashed in nvoglv64.dll, a part of the graphics driver.",
            "  - Update the graphics driver.",
        ]
    );
    // None of these needs a mod loader.
    let vm = "Error occurred during initialization of VM\nCould not reserve enough space for \
              9KB object heap";
    let dir = tempfile::tempdir().unwrap();
    let none = Overrides::default();
    let all = explain_in(dir.path(), None, &none, record_of_log(vm));
    assert!(all.is_certain());
    assert_eq!(all.causes[0].fixes, [Fix::LessMemory, Fix::CloseOthers]);
}

#[test]
fn a_crash_of_java_itself_names_the_code_that_ran() {
    let game = Game::new(Fabric).with("nativ", "", &["ex/nativ/Init.class"]);
    let record = || CrashRecord {
        pid: Some(7),
        ..record_of_log(sample!("java-crash.log"))
    };
    let java = "[!] Java itself crashed in libjvm.so.";
    assert_eq!(lines(&game.explain(record())), [java]);
    fs::write(
        game.dir.path().join("hs_err_pid7.log"),
        sample!("hs_err.txt"),
    )
    .unwrap();
    assert_eq!(
        lines(&game.explain(record()))[..2],
        [java, "[?] The error came from Nativ Mod 1.2.3."]
    );
}

#[test]
fn packages_are_looked_for_from_the_closest() {
    assert_eq!(
        packages_of("net.author.lib.a.C"),
        ["net/author/lib/a/", "net/author/lib/"]
    );
    assert_eq!(packages_of("ex.lib.C"), ["ex/lib/"]);
    assert_eq!(packages_of("lib.C"), [""; 0]);
}

#[test]
fn nothing_is_made_up() {
    let game = Game::new(Fabric).with("other", "", &["ex/other/Init.class"]);
    assert_eq!(game.log("nothing special\n"), []);
    // Only the game's own code.
    let report = "java.lang.IllegalStateException: x\n\tat knot//net.minecraft.class_1.a(X:1)\n";
    assert_eq!(game.report(report), []);
    // The loader took a mod that the check would not have.
    let unfit = Game::new(Fabric).with("a1", r#","depends":{"lib":">=1"}"#, &[]);
    assert_eq!(
        lines(&unfit.report(report))[0],
        "[?] A1 Mod 1.2.3 requires lib >=1, which is not installed."
    );
    let killed = CrashRecord {
        killed: true,
        ..CrashRecord::default()
    };
    let causes = game.explain(killed);
    assert_eq!((causes.len(), causes[0].basis), (1, Basis::Guess));
}

#[test]
fn what_was_handled_and_overrides_are_guesses() {
    let report = "java.lang.IllegalStateException: x
\tat knot//net.minecraft.class_1.a(X:1)

A detailed walkthrough of the error, its code path and all known details is as follows:
-- Block entity being ticked --
\tName: gears:press // net.minecraft.class_2
";
    let mut game = Game::new(Fabric).with("gears", r#","depends":{"libby":">=2.0.0"}"#, &[]);
    assert_eq!(
        lines(&game.report(report))[0],
        "[?] The game was working on gears:press, which Gears Mod 1.2.3 adds."
    );
    let rule = ferrite_profile::DependencyOverride::parse("gears:libby").unwrap();
    game.overrides = Overrides::new([rule]);
    assert_eq!(
        lines(&game.report(report))[3..],
        [
            "[?] An override makes the loader pass over what Gears Mod 1.2.3 says about libby.",
            "  - Remove the dependency override gears:libby.",
        ]
    );
}
