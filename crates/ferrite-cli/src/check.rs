//! Printing the result of a mods check (`ferrite mod check` and the check
//! before a launch).

use anyhow::{Result, bail};
use ferrite_app::flows::play::{self, PlayError, PlayEvent};
use ferrite_launcher::{
    Launcher, ModCheck, ModCheckReport, ModEnvironment, ModLoader, OverrideEffect, Prepared,
    Severity,
};

fn environment_line(env: &ModEnvironment) -> String {
    let unknown = |v: &Option<String>| v.clone().unwrap_or_else(|| "unknown".to_owned());
    let loader = match env.loader {
        ModLoader::Fabric => "Fabric Loader",
        ModLoader::NeoForge => "NeoForge",
    };
    let mut line = format!(
        "Minecraft {}, {loader} {}",
        unknown(&env.minecraft),
        unknown(&env.loader_version)
    );
    if env.loader == ModLoader::NeoForge {
        line.push_str(&format!(", FancyModLoader {}", unknown(&env.fml_version)));
    }
    if let Some(version) = &env.mixin_extras {
        line.push_str(&format!(", MixinExtras {version}"));
    }
    line.push_str(&format!(
        ", Java {}",
        env.java
            .map_or_else(|| "unknown".to_owned(), |j| j.to_string())
    ));
    line
}

/// Print `report` grouped by jar. Notes and jars without problems are
/// shown only with `verbose`.
pub fn print(report: &ModCheckReport, verbose: bool) {
    let shown = if verbose {
        Severity::Info
    } else {
        Severity::Warning
    };
    eprintln!("{}", environment_line(&report.environment));
    // What is about the game and not about a jar.
    let of_jar = |p: &ferrite_launcher::ModProblem| report.jars.iter().any(|j| j.file == p.file);
    for p in report.at_least(shown).filter(|p| !of_jar(p)) {
        println!("{}", p.file);
        println!("  {:<8} {}", p.severity.name(), p.message());
    }
    for jar in &report.jars {
        let problems: Vec<_> = report
            .for_file(&jar.file)
            .filter(|p| p.severity <= shown)
            .collect();
        if problems.is_empty() && !verbose {
            continue;
        }
        let own: Vec<String> = jar
            .mods
            .iter()
            .filter(|m| !m.bundled)
            .map(|m| format!("{} {}", m.id, m.version.as_deref().unwrap_or("?")))
            .collect();
        let label = if own.is_empty() {
            jar.file.clone()
        } else {
            format!("{} ({})", jar.file, own.join(", "))
        };
        if problems.is_empty() {
            println!("{label}: ok");
            continue;
        }
        println!("{label}");
        let single = match jar.mods.iter().filter(|m| !m.bundled).count() {
            1 => jar.mods.iter().find(|m| !m.bundled).map(|m| m.id.as_str()),
            _ => None,
        };
        for p in problems {
            let by = match p.mod_id.as_deref() {
                Some(id) if Some(id) != single => format!("[{id}] "),
                _ => String::new(),
            };
            let also = match p.also.as_slice() {
                [] => String::new(),
                [other] => format!(" (also {other})"),
                more => format!(" (also {} other mods in this jar)", more.len()),
            };
            println!("  {:<8} {by}{}{also}", p.severity.name(), p.message());
        }
    }
    let hidden = if verbose {
        0
    } else {
        report.count(Severity::Info)
    };
    if !report.overrides.is_empty() {
        println!("Dependency overrides");
        for u in &report.overrides {
            let mut files: Vec<&str> = u.dropped.iter().map(|d| d.file.as_str()).collect();
            files.dedup();
            let n = |k: usize| {
                if k == 1 {
                    "1 relation".to_owned()
                } else {
                    format!("{k} relations")
                }
            };
            let dropped = u.dropped.len();
            let kept = u
                .dropped
                .iter()
                .filter(|d| d.effect == OverrideEffect::OrderKept)
                .count();
            let mut parts = Vec::new();
            if dropped > 0 {
                parts.push(format!("dropped {}", n(dropped)));
            }
            if kept > 0 {
                parts.push(format!("kept the load order of {kept}"));
            }
            let what = if parts.is_empty() {
                "nothing to change".to_owned()
            } else {
                format!("{} ({})", parts.join(", "), files.join(", "))
            };
            println!("  {:<32} {what}", u.what.to_string());
            if let Some(note) = u.note(report.environment.loader) {
                println!("    {note}");
            }
        }
    }
    let mut summary = format!("{} jar(s) checked: {}", report.jars.len(), report.summary());
    if hidden > 0 {
        summary.push_str(&format!(
            " ({hidden} note(s) about optional mods hidden; --verbose shows them)"
        ));
    }
    eprintln!("{summary}");
}

/// The check before a launch: print what it found, and stop in strict
/// mode when there are errors. `profile_id` is the profile that is started.
pub fn before_launch(
    launcher: &Launcher,
    prepared: &Prepared,
    mode: ModCheck,
    profile_id: Option<&str>,
) -> Result<()> {
    let on_event = |e: PlayEvent| {
        if let PlayEvent::ModCheck(report) = e {
            eprintln!("Mods check:");
            print(&report, false);
        }
    };
    match play::check(launcher, prepared, mode, &on_event) {
        Ok(()) => Ok(()),
        Err(PlayError::ModCheckFailed(report)) => {
            eprintln!("Mods check:");
            print(&report, false);
            play::failed(launcher, profile_id, &|e| match e {
                PlayEvent::FailedAfterUpdate(plan) => crate::undo::offer(&plan),
                PlayEvent::FailedAfterPackUpdate(plan) => crate::modpack_update::offer(&plan),
                _ => {}
            });
            bail!(
                "the mods check found {}; the game was not started (fix the mods, pass \
                 --skip-mod-check for this launch, or set `--mod-check warn` on the profile)",
                report.summary()
            )
        }
        Err(PlayError::Launcher(e)) => Err(e.into()),
    }
}
