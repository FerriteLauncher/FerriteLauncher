use super::*;
use ferrite_profile::dep_override::DependencyOverride;

use crate::scan::{LanguageLoader, ModEntry, ModLoader, Relation, ScannedJar, Side, VersionRange};

fn entry(id: &str, version: &str) -> ModEntry {
    ModEntry {
        id: id.into(),
        version: Some(version.into()),
        name: None,
        provides: Vec::new(),
        side: Default::default(),
    }
}

fn relation(kind: RelationKind, by: &str, id: &str, range: &str) -> Relation {
    Relation {
        kind,
        id: id.into(),
        range: VersionRange::Fabric(vec![range.into()]),
        by: by.into(),
        ordering: Default::default(),
        side: Default::default(),
    }
}

/// A mod `id` that requires `needs` (`"lib"` or `"lib >=2"`).
fn a_mod(id: &str, needs: &[&str]) -> ScannedJar {
    ScannedJar {
        mods: vec![entry(id, "1.0.0")],
        relations: needs
            .iter()
            .map(|n| {
                let (dep, range) = n.split_once(' ').unwrap_or((n, "*"));
                relation(RelationKind::Required, id, dep, range)
            })
            .collect(),
        metadata_file: Some("fabric.mod.json"),
        ..ScannedJar::default()
    }
}

fn env(loader: ModLoader) -> Environment {
    Environment {
        minecraft: Some("1.21.1".into()),
        loader_version: Some("0.16.10".into()),
        java: Some(21),
        side: Side::Client,
        ..Environment::new(loader)
    }
}

fn index(jars: Vec<(&str, ScannedJar)>) -> ModIndex {
    let mut index = ModIndex::default();
    for (file, jar) in jars {
        index.insert(file, jar);
    }
    index
}

fn suspects(jars: Vec<(&str, ScannedJar)>) -> Suspects {
    Suspects::new(
        &index(jars),
        &[],
        &env(ModLoader::Fabric),
        &Overrides::default(),
        &Rules::default(),
    )
}

fn set(files: &[&str]) -> BTreeSet<String> {
    files.iter().map(|f| (*f).to_owned()).collect()
}

/// `n` mods that require nothing: `m000`, `m001`, ...
fn plain(n: usize) -> Vec<(String, ScannedJar)> {
    (0..n)
        .map(|i| {
            let id = format!("m{i:03}");
            let jar = a_mod(&id, &[]);
            (id, jar)
        })
        .collect()
}

fn of(jars: &[(String, ScannedJar)]) -> Suspects {
    suspects(jars.iter().map(|(f, j)| (f.as_str(), j.clone())).collect())
}

/// Play the search to its end with `game` telling what a start shows.
fn play(s: &Suspects, game: impl Fn(&BTreeSet<String>) -> Outcome) -> (Verdict, Vec<Trial>) {
    let mut trials: Vec<Trial> = Vec::new();
    loop {
        match s.next(&trials) {
            Next::Done(v) => return (v, trials),
            Next::Try(a) => {
                assert!(
                    !trials.iter().any(|t| t.mods == a.mods),
                    "asked twice about {:?}",
                    a.mods
                );
                assert!(trials.len() < 200, "the search does not end");
                let outcome = game(&a.mods);
                trials.push(Trial {
                    mods: a.mods,
                    outcome,
                });
            }
        }
    }
}

fn happens_if(yes: bool) -> Outcome {
    if yes { Outcome::Happens } else { Outcome::Gone }
}

/// The files of each culprit's parts.
fn found(v: &Verdict) -> Vec<Vec<BTreeSet<String>>> {
    match v {
        Verdict::Found { culprits, .. } => culprits
            .iter()
            .map(|c| c.parts.iter().map(|p| p.files.clone()).collect())
            .collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn one_mod_of_many_is_found_in_few_starts() {
    for n in [1, 2, 3, 7, 64, 100] {
        let s = of(&plain(n));
        for bad in [0, n / 2, n - 1] {
            let bad = format!("m{bad:03}");
            let (v, trials) = play(&s, |mods| happens_if(mods.contains(&bad)));
            assert_eq!(
                v,
                Verdict::Found {
                    culprits: vec![Culprit {
                        parts: vec![Part {
                            files: set(&[&bad]),
                            required_by: set(&[]),
                        }]
                    }],
                    leave_out: set(&[&bad]),
                    confirmed: true,
                }
            );
            // With all, without any, the halvings, alone, without it.
            assert!(trials.len() <= halvings(n) + 4, "{n}: {}", trials.len());
        }
    }
}

#[test]
fn the_number_of_starts_left_is_right_when_all_goes_well() {
    let s = of(&plain(64));
    let mut trials: Vec<Trial> = Vec::new();
    let mut left = Vec::new();
    while let Next::Try(a) = s.next(&trials) {
        left.push(a.starts_left);
        let outcome = happens_if(a.mods.contains("m037"));
        trials.push(Trial {
            mods: a.mods,
            outcome,
        });
    }
    assert_eq!(left, [10, 9, 8, 7, 6, 5, 4, 3, 2, 1]);
}

#[test]
fn a_problem_that_is_not_there_or_not_of_the_mods() {
    let s = of(&plain(10));
    let (v, trials) = play(&s, |_| Outcome::Gone);
    assert_eq!((v, trials.len()), (Verdict::NotReproduced, 1));
    let (v, trials) = play(&s, |_| Outcome::Unclear);
    assert_eq!((v, trials.len()), (Verdict::NotReproduced, 1));
    let (v, trials) = play(&s, |_| Outcome::Happens);
    assert_eq!((v, trials.len()), (Verdict::NotMods { kept: set(&[]) }, 2));
    // Without mods it could not be told; the search goes on.
    let (v, _) = play(&s, |mods| match mods.len() {
        0 => Outcome::Unclear,
        _ => happens_if(mods.contains("m004")),
    });
    assert_eq!(found(&v), [[set(&["m004"])]]);
}

#[test]
fn mods_that_only_clash_together_are_all_named() {
    let s = of(&plain(40));
    let (v, trials) = play(&s, |mods| {
        happens_if(mods.contains("m003") && mods.contains("m031"))
    });
    assert_eq!(found(&v), [[set(&["m031"]), set(&["m003"])]]);
    assert!(trials.len() <= 2 + 6 + 1 + 5 + 1 + 1, "{}", trials.len());

    let (v, _) = play(&s, |mods| {
        happens_if(["m003", "m020", "m031"].iter().all(|m| mods.contains(*m)))
    });
    assert_eq!(
        found(&v),
        [[set(&["m031"]), set(&["m020"]), set(&["m003"])]]
    );
}

#[test]
fn several_mods_that_each_cause_it_are_all_found() {
    let s = of(&plain(40));
    let (v, _) = play(&s, |mods| {
        happens_if(
            mods.contains("m005")
                || mods.contains("m030")
                || (mods.contains("m011") && mods.contains("m012")),
        )
    });
    let Verdict::Found {
        leave_out,
        confirmed,
        ..
    } = &v
    else {
        panic!("{v:?}")
    };
    assert!(confirmed);
    assert_eq!(*leave_out, set(&["m005", "m012", "m030"]));
    assert_eq!(found(&v).len(), 3);
}

/// Every set tried holds what its mods require.
fn assert_complete(s: &Suspects, trials: &[Trial]) {
    for t in trials {
        for j in s.index.jars().iter().filter(|j| t.mods.contains(&j.file)) {
            for r in &j.jar.relations {
                if r.kind == RelationKind::Required {
                    assert!(
                        s.index
                            .jars()
                            .iter()
                            .any(|o| t.mods.contains(&o.file) && o.jar.ids().any(|i| i == r.id)),
                        "{} started without {}",
                        j.file,
                        r.id
                    );
                }
            }
        }
    }
}

#[test]
fn required_mods_stay_in() {
    let s = suspects(vec![
        ("api.jar", a_mod("api", &[])),
        ("app.jar", a_mod("app", &["lib"])),
        ("extra.jar", a_mod("extra", &["app"])),
        ("lib.jar", a_mod("lib", &["api"])),
        ("other.jar", a_mod("other", &["api"])),
        ("solo.jar", a_mod("solo", &[])),
    ]);
    for bad in ["api.jar", "app.jar", "extra.jar", "lib.jar", "solo.jar"] {
        let (v, trials) = play(&s, |mods| happens_if(mods.contains(bad)));
        assert_complete(&s, &trials);
        assert_eq!(found(&v), [[set(&[bad])]], "{bad}");
    }
    // Leaving the library out takes along what needs it.
    let (v, _) = play(&s, |mods| happens_if(mods.contains("lib.jar")));
    let Verdict::Found {
        culprits,
        leave_out,
        ..
    } = v
    else {
        panic!()
    };
    assert_eq!(
        culprits[0].parts[0].required_by,
        set(&["app.jar", "extra.jar"])
    );
    assert_eq!(leave_out, set(&["app.jar", "extra.jar", "lib.jar"]));
}

#[test]
fn mods_that_require_each_other_are_one() {
    let s = suspects(vec![
        ("a.jar", a_mod("a", &["b"])),
        ("b.jar", a_mod("b", &["a", "lib"])),
        ("lib.jar", a_mod("lib", &[])),
        ("z.jar", a_mod("z", &["a"])),
    ]);
    let (v, trials) = play(&s, |mods| happens_if(mods.contains("b.jar")));
    assert_complete(&s, &trials);
    assert_eq!(found(&v), [[set(&["a.jar", "b.jar"])]]);
}

#[test]
fn a_bundled_mod_and_its_version_count() {
    // `old` bundles lib 1, `new` bundles lib 2, `app` needs lib 2.
    let bundle = |id: &str, version: &str| ScannedJar {
        bundled: vec![entry("lib", version)],
        ..a_mod(id, &[])
    };
    let s = suspects(vec![
        ("a-old.jar", bundle("old", "1.0.0")),
        ("app.jar", a_mod("app", &["lib >=2"])),
        ("new.jar", bundle("new", "2.0.0")),
        ("solo.jar", a_mod("solo", &[])),
    ]);
    let (v, trials) = play(&s, |mods| {
        if mods.contains("app.jar") && !mods.contains("new.jar") {
            return Outcome::Unclear;
        }
        happens_if(mods.contains("app.jar"))
    });
    assert!(trials.iter().all(|t| t.outcome != Outcome::Unclear));
    assert_eq!(found(&v), [[set(&["app.jar"])]]);
}

#[test]
fn a_part_that_the_check_refuses_is_passed_over() {
    // `picky` cannot live with lib 1, which `old` bundles; the whole
    // folder works because `new` brings lib 2, which the loader prefers.
    let bundle = |id: &str, version: &str| ScannedJar {
        bundled: vec![entry("lib", version)],
        ..a_mod(id, &[])
    };
    let mut picky = a_mod("picky", &["lib >=2"]);
    picky
        .relations
        .push(relation(RelationKind::Breaks, "picky", "helper", "<2"));
    let mut jars = vec![
        ("a-old.jar", bundle("old", "1.0.0")),
        ("n-new.jar", bundle("new", "2.0.0")),
        ("picky.jar", picky),
    ];
    let more: Vec<String> = (0..5).map(|i| format!("m{i}.jar")).collect();
    for (i, f) in more.iter().enumerate() {
        jars.push((f, a_mod(&format!("m{i}"), &[])));
    }
    let s = suspects(jars);
    let (v, trials) = play(&s, |mods| happens_if(mods.contains("picky.jar")));
    assert_complete(&s, &trials);
    assert_eq!(found(&v), [[set(&["picky.jar"])]]);
    for t in &trials {
        let units: BTreeSet<usize> = (0..s.units.len())
            .filter(|u| s.units[*u].files.is_subset(&t.mods))
            .collect();
        assert!(s.starts(&units), "{:?}", t.mods);
    }
}

#[test]
fn overrides_drop_a_requirement() {
    let jars = vec![
        ("app.jar", a_mod("app", &["lib"])),
        ("lib.jar", a_mod("lib", &[])),
    ];
    let overrides = Overrides::new([DependencyOverride::parse("app:lib").unwrap()]);
    let s = Suspects::new(
        &index(jars),
        &[],
        &env(ModLoader::Fabric),
        &overrides,
        &Rules::default(),
    );
    assert!(s.units.iter().all(|u| u.needs.is_empty()));
}

#[test]
fn a_requirement_missing_for_all_does_not_stop_the_search() {
    let s = suspects(vec![
        ("app.jar", a_mod("app", &["nowhere"])),
        ("b.jar", a_mod("b", &[])),
        ("c.jar", a_mod("c", &[])),
    ]);
    let (v, _) = play(&s, |mods| happens_if(mods.contains("app.jar")));
    assert_eq!(found(&v), [[set(&["app.jar"])]]);
}

#[test]
fn jars_without_a_mod_stay_in_with_every_mod() {
    let mut kotlin = a_mod("app", &[]);
    kotlin.metadata_file = Some(crate::scan::NEOFORGE_MODS_TOML);
    kotlin.language = Some(LanguageLoader {
        name: "kotlinforforge".into(),
        range: VersionRange::Any,
    });
    let mut kff = a_mod("kotlinforforge", &[]);
    kff.metadata_file = Some(crate::scan::NEOFORGE_MODS_TOML);
    let s = Suspects::new(
        &index(vec![
            ("app.jar", kotlin),
            ("kff.jar", kff),
            ("library.jar", ScannedJar::default()),
        ]),
        &["broken.jar".to_owned()],
        &env(ModLoader::NeoForge),
        &Overrides::default(),
        &Rules::default(),
    );
    assert_eq!(
        s.files(),
        set(&["app.jar", "broken.jar", "kff.jar", "library.jar"])
    );
    let (v, trials) = play(&s, |mods| happens_if(mods.contains("app.jar")));
    for t in &trials {
        if t.mods.contains("app.jar") {
            assert!(t.mods.contains("kff.jar"));
            assert!(t.mods.contains("library.jar") && t.mods.contains("broken.jar"));
        }
    }
    assert_eq!(found(&v), [[set(&["app.jar"])]]);
    // One of them can be the cause too, and takes no mod along.
    let (v, _) = play(&s, |mods| happens_if(mods.contains("library.jar")));
    let Verdict::Found { leave_out, .. } = &v else {
        panic!()
    };
    assert_eq!(*leave_out, set(&["library.jar"]));
}

#[test]
fn a_jar_that_cannot_be_read_still_counts_as_what_it_seems_to_be() {
    let mut index = index(vec![
        ("app.jar", a_mod("app", &["library"])),
        ("other.jar", a_mod("other", &[])),
    ]);
    let error = crate::scan::ScanError::Jar(ferrite_jar::JarError::NoMainClass("x".into()));
    index.insert_unread("library-1.0.jar", &error);
    let s = Suspects::new(
        &index,
        &["library-1.0.jar".to_owned()],
        &env(ModLoader::Fabric),
        &Overrides::default(),
        &Rules::default(),
    );
    let app = s.units.iter().position(|u| u.files.contains("app.jar"));
    assert!(s.starts(&s.with_needs(&BTreeSet::from([app.unwrap()]))));
    let (v, _) = play(&s, |mods| happens_if(mods.contains("app.jar")));
    assert_eq!(found(&v), [[set(&["app.jar"])]]);
}

#[test]
fn a_requirement_nobody_declared_is_worked_around() {
    // m010 does not start without m025 and does not say so.
    let s = of(&plain(40));
    let game = |bad: &'static str| {
        move |mods: &BTreeSet<String>| {
            if mods.contains("m010") && !mods.contains("m025") {
                Outcome::Unclear
            } else {
                happens_if(mods.contains(bad))
            }
        }
    };
    for bad in ["m005", "m015", "m025", "m030"] {
        let (v, trials) = play(&s, game(bad));
        assert_eq!(found(&v), [[set(&[bad])]], "{bad}");
        assert!(trials.len() <= 14, "{bad}: {}", trials.len());
    }
    // It does not start alone, so the mod it misses is named with it.
    let (v, _) = play(&s, game("m010"));
    assert_eq!(found(&v), [[set(&["m010"]), set(&["m025"])]]);
}

#[test]
fn mods_that_no_clear_start_tells_apart_are_named_together() {
    // Nothing starts with only some of m010 to m013.
    let s = of(&plain(40));
    let block = set(&["m010", "m011", "m012", "m013"]);
    let (v, _) = play(&s, |mods| match block.intersection(mods).count() {
        0 => Outcome::Gone,
        4 => Outcome::Happens,
        _ => Outcome::Unclear,
    });
    assert_eq!(found(&v), [[block]]);
}

#[test]
fn taking_back_an_answer_asks_it_again() {
    let s = of(&plain(16));
    let game = |mods: &BTreeSet<String>| happens_if(mods.contains("m006"));
    let (_, trials) = play(&s, game);
    for n in 0..trials.len() {
        let Next::Try(a) = s.next(&trials[..n]) else {
            panic!("ended after {n}")
        };
        assert_eq!(a.mods, trials[n].mods);
    }
    // A later answer about the same mods counts.
    let mut changed = trials.clone();
    changed.push(Trial {
        mods: s.files(),
        outcome: Outcome::Gone,
    });
    assert_eq!(s.next(&changed), Next::Done(Verdict::NotReproduced));
}

/// Many made-up folders: whatever they require, every start is complete
/// and the mods found are the ones to blame.
#[test]
fn random_folders() {
    // A small generator, so that the test needs no crate.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    for _ in 0..60 {
        let n = 2 + random(30);
        let jars: Vec<(String, ScannedJar)> = (0..n)
            .map(|i| {
                let needs: Vec<String> = (0..random(3))
                    .map(|_| format!("m{:03}", random(n)))
                    .collect();
                let needs: Vec<&str> = needs.iter().map(String::as_str).collect();
                let id = format!("m{i:03}");
                let jar = a_mod(&id, &needs);
                (id, jar)
            })
            .collect();
        let s = of(&jars);
        let causes: Vec<BTreeSet<String>> = (0..1 + random(2))
            .map(|_| {
                (0..1 + random(2))
                    .map(|_| format!("m{:03}", random(n)))
                    .collect()
            })
            .collect();
        let there = |mods: &BTreeSet<String>| causes.iter().any(|c| c.is_subset(mods));
        let (v, trials) = play(&s, |mods| happens_if(there(mods)));
        assert_complete(&s, &trials);
        let Verdict::Found {
            culprits,
            leave_out,
            confirmed,
        } = v
        else {
            panic!("{v:?}")
        };
        assert!(confirmed);
        let rest: BTreeSet<String> = s.files().difference(&leave_out).cloned().collect();
        assert!(!there(&rest), "{causes:?} left in {rest:?}");
        // Each culprit is needed: with all its parts and what they
        // require the problem is there.
        for c in &culprits {
            let files: BTreeSet<String> = c.parts.iter().flat_map(|p| p.files.clone()).collect();
            let units = (0..s.units.len())
                .filter(|u| !s.units[*u].files.is_disjoint(&files))
                .collect();
            assert!(there(&s.names(&s.with_needs(&units))));
        }
    }
}

#[test]
fn kept_mods_stay_in_with_what_they_require() {
    let jars = index(vec![
        ("a.jar", a_mod("a", &[])),
        ("b.jar", a_mod("b", &["lib"])),
        ("lib.jar", a_mod("lib", &[])),
        ("x.jar", a_mod("x", &[])),
        ("y.jar", a_mod("y", &["b"])),
        ("z.jar", a_mod("z", &[])),
    ]);
    let rules = Rules {
        keep: set(&["b.jar"]),
        ..Rules::default()
    };
    let e = env(ModLoader::Fabric);
    let s = Suspects::new(&jars, &[], &e, &Overrides::default(), &rules);
    // The problem is only seen with `b`.
    for bad in ["a.jar", "x.jar", "y.jar", "z.jar"] {
        let (v, trials) = play(&s, |mods| {
            assert!(mods.contains("b.jar") && mods.contains("lib.jar"));
            happens_if(mods.contains(bad))
        });
        assert_complete(&s, &trials);
        assert_eq!(found(&v), [[set(&[bad])]], "{bad}");
    }
    let (v, _) = play(&s, |mods| happens_if(mods.contains("lib.jar")));
    assert_eq!(
        v,
        Verdict::NotMods {
            kept: set(&["b.jar", "lib.jar"])
        }
    );
    // Keeping every mod leaves nothing to search.
    let rules = Rules {
        keep: s.files(),
        ..Rules::default()
    };
    let s = Suspects::new(&jars, &[], &e, &Overrides::default(), &rules);
    let (v, trials) = play(&s, |_| Outcome::Happens);
    assert_eq!((v, trials.len()), (Verdict::NotMods { kept: s.files() }, 1));
}

#[test]
fn requirements_told_by_the_player_count() {
    let mut jars = plain(12);
    jars.push(("library.jar".into(), ScannedJar::default()));
    let index = index(jars.iter().map(|(f, j)| (f.as_str(), j.clone())).collect());
    let rules = Rules {
        needs: BTreeMap::from([
            ("m001".to_owned(), set(&["m009", "library.jar"])),
            ("library.jar".to_owned(), set(&["m003", "not there"])),
        ]),
        ..Rules::default()
    };
    let e = env(ModLoader::Fabric);
    let s = Suspects::new(&index, &[], &e, &Overrides::default(), &rules);
    for bad in ["m001", "m002", "m003", "m009", "library.jar"] {
        let (v, trials) = play(&s, |mods| happens_if(mods.contains(bad)));
        for t in &trials {
            assert!(!t.mods.contains("m001") || t.mods.is_superset(&set(&["m009", "library.jar"])));
            assert!(!t.mods.contains("library.jar") || t.mods.contains("m003"));
        }
        assert_eq!(found(&v), [[set(&[bad])]], "{bad}");
    }
}
