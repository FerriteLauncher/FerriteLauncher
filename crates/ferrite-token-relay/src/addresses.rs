//! How a version of the game is told other addresses for Mojang's servers.
//!
//! Mojang's own library (authlib) reads them from Java properties, from
//! Minecraft 1.16 on.

use std::path::Path;

use ferrite_jar::Jar;

/// The properties that a version of authlib reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Addresses {
    /// One property per server (Minecraft 1.16 to 26.2). Where one that the
    /// version knows is missing, it ignores them all.
    PerServer,
    /// One property for the list of all addresses (from 26.3).
    List,
}

const PARSER: &str = "com/mojang/authlib/EnvironmentParser.class";
/// The class has a few kilobytes.
const PARSER_LIMIT: u64 = 1 << 20;

impl Addresses {
    /// What the authlib in the file `jar` reads; `None` when its addresses
    /// cannot be changed, as before Minecraft 1.16.
    pub fn of(jar: &Path) -> Option<Self> {
        let class = Jar::open(jar)
            .ok()?
            .read_limited(PARSER, PARSER_LIMIT)
            .ok()?;
        let names = |property: &str| {
            class
                .windows(property.len())
                .any(|w| w == property.as_bytes())
        };
        if names("minecraft.api.discovery.host") {
            Some(Self::List)
        } else if names("minecraft.api.session.host") {
            Some(Self::PerServer)
        } else {
            None
        }
    }

    /// The Java arguments that send the game to the relay on `port`.
    pub(crate) fn jvm_args(self, port: u16) -> Vec<String> {
        let relay = format!("http://127.0.0.1:{port}");
        match self {
            Self::PerServer => vec![
                format!("-Dminecraft.api.session.host={relay}/session"),
                format!("-Dminecraft.api.services.host={relay}/services"),
                // These get no token.
                "-Dminecraft.api.auth.host=https://authserver.mojang.com".into(),
                "-Dminecraft.api.account.host=https://api.mojang.com".into(),
                "-Dminecraft.api.profiles.host=https://api.mojang.com".into(),
            ],
            Self::List => vec![format!("-Dminecraft.api.discovery.host={relay}/list")],
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn jar(dir: &Path, class: &str, text: &str) -> std::path::PathBuf {
        let path = dir.join("authlib.jar");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file(class, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
        zip.finish().unwrap();
        path
    }

    #[test]
    fn the_library_says_what_it_reads() {
        let dir = tempfile::tempdir().unwrap();
        for (class, text, expected) in [
            (
                PARSER,
                "..minecraft.api.session.host..",
                Some(Addresses::PerServer),
            ),
            (
                PARSER,
                "..minecraft.api.discovery.host..",
                Some(Addresses::List),
            ),
            (PARSER, "..minecraft.api.env..", None),
            ("com/mojang/authlib/Agent.class", "", None),
        ] {
            let jar = jar(dir.path(), class, text);
            assert_eq!(Addresses::of(&jar), expected, "{text}");
        }
        assert_eq!(Addresses::of(&dir.path().join("none.jar")), None);
    }
}
