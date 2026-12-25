//! What a source tells about one project beyond a search result: the long
//! description, links, license, dates and pictures.
//!
//! All of it is written by the project's author. The description is kept as
//! the source gives it, and whoever shows it runs nothing in it, opens only
//! what [`web_address`] returns and loads only the pictures that
//! [`ProjectDetails::is_own_picture`] allows, unless the user asks for more.

use std::collections::HashMap;

use ferrite_mods::model::ModSource;

use crate::{curseforge, modrinth};

mod nesting;

/// The long description of a project, as its author wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Description {
    /// Markdown that can have HTML in it (Modrinth).
    Markdown(String),
    /// HTML (CurseForge).
    Html(String),
}

impl Description {
    pub fn text(&self) -> &str {
        match self {
            Description::Markdown(text) | Description::Html(text) => text,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text().trim().is_empty()
    }

    /// Whether so much in it is nested that showing it could overflow the
    /// stack, which would end Ferrite. No description that is meant to be
    /// read comes near that.
    pub fn is_too_deep(&self) -> bool {
        nesting::cost(self) > nesting::MAX_COST
    }

    /// The addresses that Markdown defines apart from its text, as in
    /// `[label]: https://example.com`, by [`reference_label`].
    pub fn references(&self) -> HashMap<String, String> {
        let Description::Markdown(text) = self else {
            return HashMap::new();
        };
        let mut references = HashMap::new();
        for line in text.lines() {
            let Some((label, rest)) = line
                .trim_start()
                .strip_prefix('[')
                .and_then(|l| l.split_once("]:"))
            else {
                continue;
            };
            if let Some(url) = rest.split_whitespace().next() {
                let url = url.trim_start_matches('<').trim_end_matches('>');
                // The first one counts.
                let label = reference_label(label);
                references.entry(label).or_insert_with(|| url.to_owned());
            }
        }
        references
    }
}

/// The label of a Markdown reference as it is compared: without regard to
/// case and to how it is spaced.
pub fn reference_label(label: &str) -> String {
    let words: Vec<&str> = label.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// What a link of a project leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkKind {
    Source,
    Issues,
    Wiki,
    Discord,
    /// A page for giving money to the author, with the name of its site.
    Donate(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub kind: LinkKind,
    /// Always `http` or `https`.
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct License {
    pub name: String,
    /// Always `http` or `https`.
    pub url: Option<String>,
}

/// A picture of the project's gallery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub url: String,
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDetails {
    pub source: ModSource,
    /// The project's id at the source.
    pub id: String,
    pub description: Description,
    pub links: Vec<Link>,
    /// CurseForge does not say.
    pub license: Option<License>,
    /// Times as the source gives them (RFC 3339).
    pub published: Option<String>,
    /// When its newest version came out.
    pub updated: Option<String>,
    pub categories: Vec<String>,
    /// Lowercase loader keys (`fabric`, `neoforge`, ...).
    pub loaders: Vec<String>,
    /// Minecraft versions it has a file for, the newest first.
    pub game_versions: Vec<String>,
    pub pictures: Vec<Picture>,
}

impl ProjectDetails {
    /// Whether the picture at `url`, which the description names, is on the
    /// source's own servers, where Ferrite gets icons and galleries from
    /// anyway. Any other server would learn who looks at the project.
    pub fn is_own_picture(&self, url: &str) -> bool {
        let hosts = match self.source {
            ModSource::Modrinth => modrinth::PICTURE_HOSTS,
            ModSource::CurseForge => curseforge::PICTURE_HOSTS,
        };
        let Some((scheme, host)) = origin(url) else {
            return false;
        };
        let is_source = scheme.eq_ignore_ascii_case("https")
            && hosts.iter().any(|h| h.eq_ignore_ascii_case(host));
        is_source
            || self
                .pictures
                .iter()
                .any(|p| origin(&p.url) == Some((scheme, host)))
    }

    /// The web address that a link in the description leads to (see
    /// [`web_address`]).
    pub fn link_target(&self, href: &str) -> Option<String> {
        web_address(self.source, href)
    }
}

/// Scheme and host (with the port) of an address with `://`.
fn origin(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let host = rest.split(['/', '\\', '?', '#']).next()?;
    (!host.is_empty()).then_some((scheme, host))
}

/// The address to open for `href`, a link that a project at `source` has:
/// only ever an `http` or `https` one. Links without a host are the
/// source's own pages. CurseForge leads links to other sites through a page
/// that warns about them; the site behind it is returned, so that the user
/// sees where the link goes.
pub fn web_address(source: ModSource, href: &str) -> Option<String> {
    let href = href.trim();
    if href.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let site = match source {
        ModSource::Modrinth => modrinth::SITE_URL,
        ModSource::CurseForge => curseforge::SITE_URL,
    };
    let url = if href.starts_with("//") {
        format!("https:{href}")
    } else if href.starts_with('/') {
        format!("{site}{href}")
    } else {
        href.to_owned()
    };
    match behind_linkout(&url) {
        Some(behind) if source == ModSource::CurseForge => behind,
        _ => is_web(&url).then_some(url),
    }
}

fn is_web(url: &str) -> bool {
    origin(url).is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
    })
}

/// Where a CurseForge `/linkout?remoteUrl=` address leads; the inner `None`
/// when that is not a web page. The address in it is encoded twice.
fn behind_linkout(url: &str) -> Option<Option<String>> {
    let rest = ["https://www.curseforge.com", "https://curseforge.com"]
        .iter()
        .find_map(|site| url.strip_prefix(site))?;
    let query = rest.strip_prefix("/linkout?")?;
    let remote = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("remoteUrl="))?;
    let decoded = decode(&decode(remote)?)?;
    let is_plain = !decoded.chars().any(|c| c.is_control() || c.is_whitespace());
    Some((is_plain && is_web(&decoded)).then_some(decoded))
}

/// Undo percent-encoding; `None` when that gives no text.
fn decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .filter(|h| bytes[i] == b'%' && h.iter().all(u8::is_ascii_hexdigit));
        let byte = hex
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(byte.unwrap_or(bytes[i]));
        i += if byte.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).ok()
}

/// A field that can be missing, or `null`.
pub(crate) fn or_default<'de, D, T>(from: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de> + Default,
{
    Ok(<Option<T> as serde::Deserialize>::deserialize(from)?.unwrap_or_default())
}

/// The links among `raw` that lead to a web page.
pub(crate) fn links(source: ModSource, raw: Vec<(LinkKind, Option<String>)>) -> Vec<Link> {
    raw.into_iter()
        .filter_map(|(kind, url)| {
            let url = web_address(source, &url?)?;
            Some(Link { kind, url })
        })
        .collect()
}

/// The pictures among `raw` (address and title) that can be fetched.
pub(crate) fn pictures(raw: impl Iterator<Item = (String, Option<String>)>) -> Vec<Picture> {
    raw.filter(|(url, _)| is_web(url))
        .map(|(url, title)| Picture {
            url,
            title: title.filter(|t| !t.trim().is_empty()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_pages_are_opened() {
        let modrinth = |href: &str| web_address(ModSource::Modrinth, href);
        assert_eq!(
            modrinth("https://a.example/x?y#z").as_deref(),
            Some("https://a.example/x?y#z")
        );
        assert_eq!(
            modrinth(" HTTP://a.example ").as_deref(),
            Some("HTTP://a.example")
        );
        assert_eq!(
            modrinth("//a.example/x").as_deref(),
            Some("https://a.example/x")
        );
        assert_eq!(
            modrinth("/mod/iris").as_deref(),
            Some("https://modrinth.com/mod/iris")
        );
        for href in [
            "",
            "#top",
            "x.html",
            "https://",
            "https:///x",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "steam://run/1",
            "mailto:a@b.example",
            "java\nscript://x",
            "https://a.example/\u{1b}[31m",
        ] {
            assert_eq!(modrinth(href), None, "{href:?}");
        }
    }

    #[test]
    fn curseforge_links_show_the_site_behind_the_warning() {
        let curseforge = |href: &str| web_address(ModSource::CurseForge, href);
        let twice = "remoteUrl=https%253a%252f%252fgithub.com%252fa%252fb%253fx%253d1";
        for href in [
            format!("/linkout?{twice}"),
            format!("https://www.curseforge.com/linkout?{twice}"),
        ] {
            assert_eq!(
                curseforge(&href).as_deref(),
                Some("https://github.com/a/b?x=1")
            );
        }
        assert_eq!(
            curseforge("/minecraft/mc-mods/jei").as_deref(),
            Some("https://www.curseforge.com/minecraft/mc-mods/jei")
        );
        assert_eq!(
            curseforge("/linkout?remoteUrl=file%253a%252f%252f%252fetc%252fpasswd"),
            None
        );
        // Modrinth has no such page.
        assert_eq!(
            web_address(ModSource::Modrinth, "/linkout?remoteUrl=x").as_deref(),
            Some("https://modrinth.com/linkout?remoteUrl=x")
        );
    }

    #[test]
    fn references_of_markdown() {
        let text = "See [the wiki][Wiki  Page] or [1].\n\n[wiki page]: https://a.example/w \"Wiki\"\n\
                    [1]: <https://a.example/1>\n[1]: https://a.example/2\n[2]:\n- [x] done: yes\n";
        let references = Description::Markdown(text.into()).references();
        assert_eq!(references.len(), 2, "{references:?}");
        assert_eq!(
            references[&reference_label("Wiki  Page")],
            "https://a.example/w"
        );
        assert_eq!(references["1"], "https://a.example/1");
        assert!(Description::Html(text.into()).references().is_empty());
    }

    #[test]
    fn decodes_what_is_text() {
        assert_eq!(decode("a%20b%2Fc").as_deref(), Some("a b/c"));
        assert_eq!(decode("100%").as_deref(), Some("100%"));
        assert_eq!(decode("%zz%4").as_deref(), Some("%zz%4"));
        assert_eq!(decode("%e3%81%82").as_deref(), Some("あ"));
        assert_eq!(decode("%ff"), None);
        assert_eq!(decode("%+1").as_deref(), Some("%+1"));
    }

    #[test]
    fn pictures_of_other_sites_are_not_the_sources_own() {
        let details = |source, picture: &str| ProjectDetails {
            source,
            id: "x".into(),
            description: Description::Markdown(String::new()),
            links: Vec::new(),
            license: None,
            published: None,
            updated: None,
            categories: Vec::new(),
            loaders: Vec::new(),
            game_versions: Vec::new(),
            pictures: vec![Picture {
                url: picture.into(),
                title: None,
            }],
        };
        let d = details(ModSource::Modrinth, "http://127.0.0.1:81/a.png");
        assert!(d.is_own_picture("https://cdn.modrinth.com/data/x.png"));
        assert!(d.is_own_picture("http://127.0.0.1:81/b.png"));
        for other in [
            "http://cdn.modrinth.com/data/x.png",
            "https://cdn.modrinth.com.evil.example/x.png",
            "https://cdn.modrinth.com@evil.example/x.png",
            "https://evil.example/https://cdn.modrinth.com/x.png",
            "https://evil.example\\cdn.modrinth.com/x.png",
            "http://127.0.0.1:82/b.png",
            "https://media.forgecdn.net/x.png",
            "data:image/png;base64,AAAA",
            "x.png",
        ] {
            assert!(!d.is_own_picture(other), "{other}");
        }
        let d = details(ModSource::CurseForge, "https://media.forgecdn.net/a.png");
        assert!(d.is_own_picture("https://media.forgecdn.net/attachments/x.png"));
        assert!(!d.is_own_picture("https://cdn.modrinth.com/data/x.png"));
    }
}
