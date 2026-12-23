use super::*;

/// As Minecraft 1.21.1 with Fabric writes it.
fn fabric_report(number: u32) -> String {
    format!(
        "---- Minecraft Crash Report ----
// I just don't know what went wrong :(

Time: 2026-12-23 18:32:44
Description: Initializing game

java.lang.RuntimeException: Could not execute entrypoint stage 'main' due to errors, provided by 'badmod' at 't.Bad'!
\tat net.fabricmc.loader.impl.FabricLoaderImpl.lambda$invokeEntrypoints$0(FabricLoaderImpl.java:418)
\tat knot//net.minecraft.client.main.Main.main(Main.java:239)
Caused by: java.lang.IllegalStateException: bad mod number {number}
\tat knot//t.Bad.other(Bad.java:1)
\tat knot//t.Bad.onInitialize(Bad.java:1)
\tat net.fabricmc.loader.impl.FabricLoaderImpl.invokeEntrypoints(FabricLoaderImpl.java:414)
\t... 6 more


A detailed walkthrough of the error, its code path and all known details is as follows:
---------------------------------------------------------------------------------------

-- Head --
Thread: Render thread
Stacktrace:
\tat net.fabricmc.loader.impl.FabricLoaderImpl.lambda$invokeEntrypoints$0(FabricLoaderImpl.java:418)
"
    )
}

/// One section of a report as NeoForge 21.1 writes it.
fn neoforge_issue(id: &str, class: &str, number: u32) -> String {
    format!(
        "-- Mod loading issue for: {id} --
Details:
\tMod file: /root/mods/{id}.jar
\tFailure message: {id} ({id}) has failed to load correctly
\t\tjava.lang.IllegalStateException: number {number}
\tMod version: 1.0.0
\tException message: java.lang.IllegalStateException: number {number}
Stacktrace:
\tat java.base/java.util.Objects.requireNonNull(Objects.java:233) ~[?:?] {{}}
\tat TRANSFORMER/{id}@1.0.0/{class}.other(Bad.java:1) ~[bad.jar%23179!/:?] {{re:classloading}}
\tat TRANSFORMER/{id}@1.0.0/{class}.<init>(Bad.java:1) ~[bad.jar%23179!/:?] {{re:classloading}}

"
    )
}

fn neoforge_report(issues: &[String]) -> String {
    format!(
        "---- Minecraft Crash Report ----

Description: Mod loading failures have occurred; consult the issue messages for more details

net.neoforged.neoforge.logging.CrashReportExtender$ModLoadingCrashException: Mod loading has failed


A detailed walkthrough of the error, its code path and all known details is as follows:

{}-- System Details --
Details:
\tMinecraft Version: 1.21.1
",
        issues.concat()
    )
}

#[test]
fn a_report_names_the_innermost_cause() {
    let crash = Crash::from_report(&fabric_report(1));
    assert_eq!(
        crash.summary,
        "java.lang.IllegalStateException: bad mod number 1"
    );
    assert_eq!(
        crash.marks,
        BTreeSet::from([
            "java.lang.IllegalStateException at t.Bad.other(Bad.java:1), t.Bad.onInitialize(Bad.java:1)"
                .to_owned()
        ])
    );
    // The message does not matter, the place does.
    assert!(crash.same_as(&Crash::from_report(&fabric_report(2))));
    let other = fabric_report(1).replace("t.Bad.other", "u.Worse.other");
    assert!(!crash.same_as(&Crash::from_report(&other)));
}

#[test]
fn a_neoforge_report_lists_every_failure() {
    let both = Crash::from_report(&neoforge_report(&[
        neoforge_issue("one", "a.One", 1),
        neoforge_issue("two", "b.Two", 2),
    ]));
    assert_eq!(both.summary, "java.lang.IllegalStateException: number 1");
    assert_eq!(both.marks.len(), 2, "{both:?}");
    let two = Crash::from_report(&neoforge_report(&[neoforge_issue("two", "b.Two", 7)]));
    let three = Crash::from_report(&neoforge_report(&[neoforge_issue("three", "c.Three", 7)]));
    assert!(both.same_as(&two) && !both.same_as(&three));

    let missing = "-- Mod loading issue for: needy --
Details:
\tFailure message: Mod needy requires nowhere 1 or above
\t\tCurrently, nowhere is not installed
\tException message: <No associated exception found>

";
    let crash = Crash::from_report(&neoforge_report(&[missing.to_owned()]));
    assert_eq!(crash.summary, "Mod needy requires nowhere 1 or above");
}

#[test]
fn reports_without_an_exception_are_told_by_their_description() {
    let crash = Crash::from_report("---- Minecraft Crash Report ----\nDescription: Odd\n");
    assert_eq!(crash.summary, "Odd");
    assert!(!crash.marks.is_empty());
    assert!(!Crash::from_report("").marks.is_empty());
}

#[test]
fn frames_are_read_as_every_loader_writes_them() {
    let is = |text: &str, expected: &str| assert_eq!(frame(text).as_deref(), Some(expected));
    is("a.B.c(B.java:1)", "a.B.c(B.java:1)");
    is("knot//a.B.c(B.java:1)", "a.B.c(B.java:1)");
    is(
        "TRANSFORMER/mod@1.0/a.B.<init>(B.java:1) ~[a/b.jar:?] {re:mixin,pl:x}",
        "a.B.<init>(B.java:1)",
    );
    is(
        "knot//net.minecraft.class_1.handler$zza000$somemod$onTick(class_1.java:9)",
        "net.minecraft.class_1.handler$somemod$onTick(class_1.java:9)",
    );
    is(
        "a.B.lambda$run$0(Unknown Source)",
        "a.B.lambda$run$0(Unknown Source)",
    );
    assert_eq!(frame("... 6 more"), None);
}

fn log(lines: &[&str]) -> StartLog {
    let mut log = StartLog::default();
    let now = Instant::now();
    for l in lines {
        log.line(l, now);
    }
    log
}

#[test]
fn a_crash_without_a_report_is_read_from_the_log() {
    let l = log(&[
        "[18:33:52] [Render thread/ERROR]: Error starting SoundSystem. Turning off sounds & music",
        "java.lang.IllegalStateException: Failed to open OpenAL device",
        "\tat a.Sound.open(Sound.java:1)",
        "Exception in thread \"main\" java.lang.ExceptionInInitializerError",
        "\tat a.Main.main(Main.java:1)",
        "\tSuppressed: java.lang.Exception: other",
        "Caused by: org.spongepowered.asm.mixin.injection.InjectionError: Critical injection failure",
        "in two lines",
        "\tat a.Mixin.apply(Mixin.java:5)",
    ]);
    let crash = l.crash(Some(1), None);
    assert!(
        crash
            .summary
            .starts_with("org.spongepowered.asm.mixin.injection.InjectionError")
    );
    assert_eq!(
        crash.marks.first().unwrap(),
        "org.spongepowered.asm.mixin.injection.InjectionError at a.Mixin.apply(Mixin.java:5)"
    );
    assert!(!crash.refused);

    let native = |address: &str| {
        let frame = format!("# C  [libGLX_nvidia.so.0+{address}]");
        log(&[
            "# A fatal error has been detected by the Java Runtime Environment:",
            "# Problematic frame:",
            &frame,
        ])
        .crash(Some(134), None)
    };
    assert!(native("0x12").same_as(&native("0xff")));
    assert_eq!(
        native("0x12").summary,
        "Java crashed in C  [libGLX_nvidia.so.0+0x12]"
    );

    let none = log(&["hello"]);
    assert_eq!(
        none.crash(Some(3), None).summary,
        "the game stopped with exit code 3"
    );
    assert!(!none.crash(Some(3), None).same_as(&none.crash(None, None)));
}

#[test]
fn a_refusal_of_the_loader_is_noticed() {
    let l = log(&[
        "[18:32:39] [main/WARN]: Mod resolution failed",
        "[18:32:39] [main/ERROR]: Incompatible mods found!",
        "net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible!",
        "\tat net.fabricmc.loader.impl.FabricLoaderImpl.load(FabricLoaderImpl.java:207) ~[fabric-loader-0.20.1.jar:?]",
    ]);
    assert!(l.refused() && l.crash(Some(1), None).refused);
    assert!(log(&["Missing or unsupported mandatory dependencies:"]).refused());
    assert!(!log(&["Loading 5 mods:"]).refused());
}

#[test]
fn the_title_screen_is_told_by_the_quiet_after_loading() {
    let start = Instant::now();
    let at = |s: u64| start + Duration::from_secs(s);
    let mut l = StartLog::default();
    l.line("[18:33:52] [main/INFO]: Loading 5 mods", at(0));
    assert!(!l.settled(at(500)), "a game that hangs while loading");
    let minute = Duration::from_secs(60);
    assert!(l.silent_for(minute, at(60)) && !l.silent_for(minute, at(59)));
    l.line(
        "[18:33:52] [Render thread/INFO]: Sound engine started",
        at(10),
    );
    l.line(
        "[18:33:53] [Render thread/INFO]: Created: 1024x512x0 minecraft:textures/atlas/gui.png-atlas",
        at(15),
    );
    assert!(!l.settled(at(20)) && !l.silent_for(minute, at(500)));
    assert!(l.settled(at(25)));
    // A game that keeps logging counts after a while.
    for s in 16..80 {
        l.line("tick", at(s));
        assert_eq!(l.settled(at(s)), s >= 75, "{s}");
    }
}
