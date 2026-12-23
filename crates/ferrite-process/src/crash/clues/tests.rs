use super::super::StartLog;
use super::*;
use std::time::Instant;

/// What Minecraft 1.21.1 wrote with Fabric 0.20.1 and NeoForge 21.1.268
/// when it was made to crash.
macro_rules! sample {
    ($name:literal) => {
        include_str!(concat!("../../../fixtures/crash/", $name))
    };
}

fn one(report: &str) -> Failure {
    let mut all = of_report(report);
    assert_eq!(all.len(), 1, "{all:#?}");
    all.remove(0)
}

fn from_log(text: &str) -> Vec<Failure> {
    let (mut log, now) = (StartLog::default(), Instant::now());
    text.lines().for_each(|l| log.line(l, now));
    log.failures(None)
}

fn id(id: &str) -> NamedMod {
    NamedMod::Id(id.to_owned())
}

fn mixin(config: &str, id: &str) -> NamedMod {
    NamedMod::Mixin {
        config: config.to_owned(),
        id: Some(id.to_owned()),
    }
}

#[test]
fn a_mod_whose_start_code_failed_is_named() {
    let f = one(sample!("fabric-missing-method.txt"));
    assert_eq!(f.named, [id("oldcaller")]);
    let expected = FailureKind::MissingMember {
        class: "ex.libby.Api".to_owned(),
        member: "newer()".to_owned(),
    };
    assert_eq!(f.kind, expected);
    assert_eq!(f.frames[0].class, "ex.oldcaller.Init");
    assert_eq!(f.frames[0].method, "onInitialize");

    let f = one(sample!("neoforge-missing-method.txt"));
    assert_eq!((f.named, f.kind), (vec![id("oldcaller")], expected));
    assert_eq!(f.frames[0].mod_id.as_deref(), Some("oldcaller"));

    let f = one(sample!("fabric-missing-class.txt"));
    assert_eq!(f.named, [id("noclass")]);
    let class = "ex.absent.Gone".to_owned();
    assert_eq!(f.kind, FailureKind::MissingClass { class });
    // The loader's own frames of the innermost cause come first.
    assert!(f.frames.iter().any(|f| f.class == "ex.noclass.Init"));
}

#[test]
fn what_is_no_fault_of_a_mod_is_told_apart() {
    let f = one(sample!("fabric-newer-java.txt"));
    let class = "ex.newjava.Init".to_owned();
    let (needs, has) = (25, 21);
    assert_eq!(f.kind, FailureKind::NewerJava { class, needs, has });
    let f = one(sample!("fabric-out-of-memory.txt"));
    assert_eq!(f.kind, FailureKind::OutOfMemory);
    let f = one(sample!("fabric-no-display.txt"));
    assert_eq!((f.kind, f.named), (FailureKind::NoWindow, vec![]));

    let all = from_log(sample!("fabric-no-opengl.log"));
    assert_eq!(all[0].kind, FailureKind::NoWindow);
    assert_eq!(
        all[0].summary,
        "GLFW error 65542: GLX: GLX extension not found."
    );
    // The same line in a game that runs is not what ended it.
    let started = format!(
        "{}\n[1] [Render thread/INFO]: Sound engine started\n",
        sample!("fabric-no-opengl.log")
    );
    assert_ne!(
        from_log(&started).first().map(|f| &f.kind),
        Some(&FailureKind::NoWindow)
    );
}

#[test]
fn frames_say_whose_code_ran() {
    let f = one(sample!("neoforge-tick.txt"));
    assert!(f.named.is_empty());
    let owner = |i: usize| f.frames[i].mod_id.as_deref();
    assert_eq!(owner(0), Some("ticker"));
    assert_eq!(f.frames[1].class, "net.neoforged.bus.ConsumerEventHandler");
    assert_eq!(owner(1), None);
    assert_eq!(f.kind, FailureKind::Other);

    let f = one(sample!("fabric-mixin-method.txt"));
    assert_eq!(f.frames[0].class, "net.minecraft.class_442");
    assert_eq!(f.frames[0].mod_id.as_deref(), Some("rendermixin"));
    assert_eq!(f.frames[1].mod_id, None);

    let frames = frames_of_java_crash(sample!("hs_err.txt"));
    assert_eq!(frames[0].class, "ex.nativ.Init");
    assert_eq!(frames[0].method, "onInitialize");
}

#[test]
fn a_mixin_names_its_config_and_mod() {
    for (text, target) in [
        (sample!("fabric-mixin.log"), "net.minecraft.class_442"),
        (
            sample!("neoforge-mixin.log"),
            "net.minecraft.client.gui.screens.TitleScreen",
        ),
    ] {
        let all = from_log(text);
        assert_eq!(all[0].named, [mixin("badmixin.mixins.json", "badmixin")]);
        let target = Some(target.to_owned());
        assert_eq!(all[0].kind, FailureKind::Mixin { target });
    }
    // Older versions of Mixin do not know the mod.
    let old = "org.spongepowered.asm.mixin.throwables.MixinApplyError: Mixin \
               [old.mixins.json:client.TheMixin] from phase [DEFAULT] in config \
               [old.mixins.json] FAILED during APPLY";
    let config = "old.mixins.json".to_owned();
    assert_eq!(named(old), [NamedMod::Mixin { config, id: None }]);
}

#[test]
fn refusals_have_no_exception_of_a_mod() {
    let f = one(sample!("neoforge-needs.txt"));
    assert_eq!((f.kind, f.named), (FailureKind::Refused, vec![id("needy")]));
    assert_eq!(
        f.summary,
        "Mod needy requires libby 2 or above; Currently, libby is 1.2.3"
    );
    let f = from_log(sample!("fabric-needs.log")).remove(0);
    assert_eq!(f.kind, FailureKind::Refused);
    assert_eq!(
        f.summary,
        "Mod 'Needy Mod' (needy) 1.2.3 requires version 2.0.0 or later of mod 'Libby API' \
         (libby), but only the wrong version is present: 1.2.3!; Mod 'Needy Mod' (needy) \
         1.2.3 requires version 1.0 or later of absentlib, which is missing!"
    );
}

#[test]
fn errors_of_java_itself_are_read() {
    let kind = |text: &str| from_log(text).remove(0).kind;
    let library = "libjvm.so".to_owned();
    assert_eq!(
        kind(sample!("java-crash.log")),
        FailureKind::Native { library }
    );
    let vm = "Error occurred during initialization of VM\n";
    let refused = "\nError: Could not create the Java Virtual Machine.\n\
                   Error: A fatal exception has occurred. Program will exit.\n";
    for (text, expected) in [
        (
            format!("{vm}Could not reserve enough space for 943718400000KB object heap"),
            FailureKind::NoMemoryForJava,
        ),
        (
            "#\n# There is insufficient memory for the Java Runtime Environment to continue."
                .to_owned(),
            FailureKind::NoMemoryForJava,
        ),
        (
            format!("Unrecognized VM option 'Bogus'{refused}"),
            FailureKind::JavaOptions("Unrecognized VM option 'Bogus'".to_owned()),
        ),
        (
            format!("{vm}Initial heap size set to a larger value than the maximum heap size"),
            FailureKind::JavaOptions(
                "Initial heap size set to a larger value than the maximum heap size".to_owned(),
            ),
        ),
    ] {
        assert_eq!(kind(&text), expected, "{text}");
    }
}

#[test]
fn an_exception_that_the_game_outlived_is_no_cause() {
    let exception = "java.lang.IllegalStateException: no such sound\n\tat a.B.c(B.java:1)\n";
    let chat = |n: usize| "[1] [Render thread/INFO]: [CHAT] hello\n".repeat(n);
    assert_eq!(
        from_log(&format!("{}{exception}{}", chat(5), chat(3)))[0].summary,
        "java.lang.IllegalStateException: no such sound"
    );
    assert!(from_log(&format!("{exception}{}", chat(30))).is_empty());
    assert!(from_log("nothing special\n").is_empty());
}

#[test]
fn the_messages_of_every_java_are_read() {
    let kind =
        |class: &str, message: &str| FailureKind::of(&format!("java.lang.{class}: {message}"));
    let member = |class: &str, member: &str| FailureKind::MissingMember {
        class: class.to_owned(),
        member: member.to_owned(),
    };
    for message in ["'void a.b.C.go(int, a.b.D)'", "a.b.C.go(ILa/b/D;)V"] {
        assert_eq!(kind("NoSuchMethodError", message), member("a.b.C", "go()"));
    }
    for message in [
        "Class a.b.C does not have member field 'int size'",
        "'int a.b.C.size'",
    ] {
        assert_eq!(kind("NoSuchFieldError", message), member("a.b.C", "size"));
    }
    assert_eq!(kind("NoSuchFieldError", "size"), FailureKind::Other);
    let lacks = "Receiver class a.B does not define or inherit an implementation of the \
                 resolved method 'abstract void go()' of interface c.D.";
    assert_eq!(
        kind("AbstractMethodError", lacks),
        FailureKind::MissingOverride {
            class: "a.B".to_owned(),
            interface: "c.D".to_owned(),
        }
    );
    let again = "Could not initialize class a.b.C";
    assert_eq!(kind("NoClassDefFoundError", again), FailureKind::Other);
    assert_eq!(
        FailureKind::of("java.io.IOException: No space left on device"),
        FailureKind::DiskFull
    );
    assert_eq!(
        FailureKind::of("com.google.gson.JsonSyntaxException: java.io.EOFException: End"),
        FailureKind::DamagedData
    );
}

#[test]
fn a_report_says_what_was_handled() {
    let report = "---- Minecraft Crash Report ----
Description: Ticking block entity

java.lang.NullPointerException: x
\tat knot//a.B.tick(B.java:1)


A detailed walkthrough of the error, its code path and all known details is as follows:
-- Block entity being ticked --
Details:
\tName: gears:press // a.B
\tBlock: Block{gears:press}[facing=north]
\tBlock location: World: (1,2,3)
-- Entity being ticked --
\tEntity Type: minecraft:pig (net.minecraft.class_1452)
\tEntity Name: Pig
\tName: What: ever
";
    assert_eq!(one(report).handled, ["gears:press"]);
}
