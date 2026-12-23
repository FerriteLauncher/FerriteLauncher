//! Parser for `maven-metadata.xml`, the file a maven repository keeps next
//! to each artifact to list its published versions. Mod loaders that are
//! not described by a JSON API (NeoForge) are discovered through it.
//!
//! This module is pure data: it does no I/O.

use quick_xml::Reader;
use quick_xml::events::Event;

#[derive(Debug, thiserror::Error)]
pub enum MetadataError {
    #[error("invalid maven-metadata.xml: {0}")]
    Xml(String),
}

/// The parts of `maven-metadata.xml` the launcher uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MavenMetadata {
    pub group_id: Option<String>,
    pub artifact_id: Option<String>,
    pub latest: Option<String>,
    pub release: Option<String>,
    /// Versions in the order the file lists them (usually oldest first).
    pub versions: Vec<String>,
}

impl MavenMetadata {
    pub fn parse(xml: &[u8]) -> Result<Self, MetadataError> {
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut out = MavenMetadata::default();
        // Element names from the root down to the current element.
        let mut path: Vec<String> = Vec::new();
        let mut buf = Vec::new();
        let mut saw_root = false;
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => {
                    let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                    if path.is_empty() {
                        if name != "metadata" {
                            return Err(MetadataError::Xml(format!(
                                "root element is <{name}>, expected <metadata>"
                            )));
                        }
                        saw_root = true;
                    }
                    path.push(name);
                }
                Ok(Event::End(_)) => {
                    path.pop();
                }
                Ok(Event::Text(t)) => {
                    let text = t
                        .decode()
                        .map_err(|e| MetadataError::Xml(e.to_string()))?
                        .trim()
                        .to_owned();
                    if text.is_empty() {
                        continue;
                    }
                    let p: Vec<&str> = path.iter().map(String::as_str).collect();
                    match p.as_slice() {
                        ["metadata", "groupId"] => out.group_id = Some(text),
                        ["metadata", "artifactId"] => out.artifact_id = Some(text),
                        ["metadata", "versioning", "latest"] => out.latest = Some(text),
                        ["metadata", "versioning", "release"] => out.release = Some(text),
                        ["metadata", "versioning", "versions", "version"] => {
                            out.versions.push(text)
                        }
                        _ => {}
                    }
                }
                Ok(Event::Eof) if path.is_empty() => break,
                Ok(Event::Eof) => {
                    return Err(MetadataError::Xml(format!(
                        "document ends inside <{}>",
                        path.join("> <")
                    )));
                }
                Ok(_) => {}
                Err(e) => return Err(MetadataError::Xml(e.to_string())),
            }
            buf.clear();
        }
        if !saw_root {
            return Err(MetadataError::Xml("no <metadata> element".into()));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<metadata>
  <groupId>net.neoforged</groupId>
  <artifactId>neoforge</artifactId>
  <versioning>
    <latest>21.1.77</latest>
    <release>21.1.77</release>
    <versions>
      <version>20.4.237</version>
      <version>21.0.0-beta</version>
      <version>21.1.77</version>
    </versions>
    <lastUpdated>20241201000000</lastUpdated>
  </versioning>
</metadata>"#;
        let m = MavenMetadata::parse(xml).unwrap();
        assert_eq!(m.artifact_id.as_deref(), Some("neoforge"));
        assert_eq!(m.release.as_deref(), Some("21.1.77"));
        assert_eq!(m.versions, ["20.4.237", "21.0.0-beta", "21.1.77"]);
    }

    #[test]
    fn rejects_other_documents() {
        assert!(MavenMetadata::parse(b"<html><body>404</body></html>").is_err());
        assert!(MavenMetadata::parse(b"").is_err());
        assert!(MavenMetadata::parse(b"<metadata><versioning>").is_err());
    }
}
