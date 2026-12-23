//! Maven coordinates (`group:artifact:version[:classifier][@extension]`)
//! and the repository-relative paths they map to.

use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Coordinate {
    pub group: String,
    pub artifact: String,
    pub version: String,
    pub classifier: Option<String>,
    pub extension: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("invalid maven coordinate: {0:?}")]
pub struct ParseError(pub String);

impl FromStr for Coordinate {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (main, extension) = match s.split_once('@') {
            Some((m, e)) if !e.is_empty() => (m, e.to_owned()),
            Some(_) => return Err(ParseError(s.to_owned())),
            None => (s, "jar".to_owned()),
        };
        let parts: Vec<&str> = main.split(':').collect();
        if parts.len() < 3 || parts.len() > 4 || parts.iter().any(|p| p.is_empty()) {
            return Err(ParseError(s.to_owned()));
        }
        Ok(Coordinate {
            group: parts[0].to_owned(),
            artifact: parts[1].to_owned(),
            version: parts[2].to_owned(),
            classifier: parts.get(3).map(|c| (*c).to_owned()),
            extension,
        })
    }
}

impl fmt::Display for Coordinate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.group, self.artifact, self.version)?;
        if let Some(c) = &self.classifier {
            write!(f, ":{c}")?;
        }
        if self.extension != "jar" {
            write!(f, "@{}", self.extension)?;
        }
        Ok(())
    }
}

impl Coordinate {
    /// Same coordinate with a different classifier.
    pub fn with_classifier(&self, classifier: &str) -> Self {
        Self {
            classifier: Some(classifier.to_owned()),
            ..self.clone()
        }
    }

    /// File name, e.g. `lwjgl-3.3.3-natives-linux.jar`.
    pub fn file_name(&self) -> String {
        match &self.classifier {
            Some(c) => format!(
                "{}-{}-{}.{}",
                self.artifact, self.version, c, self.extension
            ),
            None => format!("{}-{}.{}", self.artifact, self.version, self.extension),
        }
    }

    /// Repository-relative path using `/` separators,
    /// e.g. `org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar`.
    pub fn path(&self) -> String {
        format!(
            "{}/{}/{}/{}",
            self.group.replace('.', "/"),
            self.artifact,
            self.version,
            self.file_name()
        )
    }

    /// Identity used to detect the same library across versions
    /// (group, artifact and classifier, ignoring the version).
    pub fn key(&self) -> String {
        match &self.classifier {
            Some(c) => format!("{}:{}:{}", self.group, self.artifact, c),
            None => format!("{}:{}", self.group, self.artifact),
        }
    }
}

/// Join a repository base URL and a relative path.
pub fn url(repository: &str, path: &str) -> String {
    if repository.ends_with('/') {
        format!("{repository}{path}")
    } else {
        format!("{repository}/{path}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple() {
        let c: Coordinate = "org.lwjgl:lwjgl:3.3.3".parse().unwrap();
        assert_eq!(c.path(), "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar");
        assert_eq!(c.to_string(), "org.lwjgl:lwjgl:3.3.3");
    }

    #[test]
    fn classifier_and_extension() {
        let c: Coordinate = "net.minecraftforge:forge:1.0:universal@zip"
            .parse()
            .unwrap();
        assert_eq!(
            c.path(),
            "net/minecraftforge/forge/1.0/forge-1.0-universal.zip"
        );
        assert_eq!(c.to_string(), "net.minecraftforge:forge:1.0:universal@zip");
        assert_eq!(c.key(), "net.minecraftforge:forge:universal");
    }

    #[test]
    fn invalid() {
        assert!("a:b".parse::<Coordinate>().is_err());
        assert!("a::c".parse::<Coordinate>().is_err());
        assert!("a:b:c@".parse::<Coordinate>().is_err());
    }

    #[test]
    fn url_join() {
        assert_eq!(url("https://x/", "a/b"), "https://x/a/b");
        assert_eq!(url("https://x", "a/b"), "https://x/a/b");
    }
}
