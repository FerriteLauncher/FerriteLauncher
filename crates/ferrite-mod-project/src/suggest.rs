//! How a project is most likely built, told by the files in its folder.

use std::path::Path;

use ferrite_mods::ModLoader;

/// What to fill in for a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub command: String,
    pub jar: String,
}

/// What is usual for the project in `folder`, whose mod is for `loader`.
/// `None` when it is built with something that is not known here.
pub fn suggest(folder: &Path, loader: ModLoader) -> Option<Suggestion> {
    let has = |file: &str| folder.join(file).is_file();
    let is_gradle = |dir: &str| {
        ["build.gradle", "build.gradle.kts"]
            .iter()
            .any(|f| has(&format!("{dir}{f}")))
    };
    let wrapper = |name: &str| has(name).then(|| start_of(folder, name));
    if is_gradle("") || has("settings.gradle") || has("settings.gradle.kts") {
        let gradle = wrapper("gradlew").unwrap_or_else(|| "gradle".to_owned());
        // A mod for several loaders has a part for each.
        let part = loader.key();
        return Some(match is_gradle(&format!("{part}/")) {
            true => Suggestion {
                command: format!("{gradle} :{part}:build"),
                jar: format!("{part}/build/libs/*.jar"),
            },
            false => Suggestion {
                command: format!("{gradle} build"),
                jar: "build/libs/*.jar".to_owned(),
            },
        });
    }
    has("pom.xml").then(|| Suggestion {
        command: format!(
            "{} package",
            wrapper("mvnw").unwrap_or_else(|| "mvn".to_owned())
        ),
        jar: "target/*.jar".to_owned(),
    })
}

/// How to start the script `name` in `folder`. One that came in a zip file is
/// often not allowed to be run as a program.
fn start_of(folder: &Path, name: &str) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let meta = std::fs::metadata(folder.join(name));
        if meta.is_ok_and(|m| m.permissions().mode() & 0o111 == 0) {
            return format!("sh ./{name}");
        }
    }
    let _ = folder;
    format!("./{name}")
}
