//! Modrinth as a [`ModProvider`] and a [`PackProvider`] (resource packs
//! and shaders), through the public API v2
//! (<https://docs.modrinth.com/api/>).
//!
//! Only read endpoints are used, and none needs a token: search, project,
//! the version list of a project (filtered by loader and Minecraft version
//! on the server) and a single version. Modrinth asks clients to send a
//! User-Agent that names the application; the launcher's `Client` sets it.

use ferrite_mods::model::{
    Channel, Dependency, DependencyKind, InstalledMod, Latest, ModFile, ModProvider, ModSource,
    ModVersion, Project, ProviderError, SearchPage, SearchQuery, ServerSupport, ShownVersions,
    Target, latest_of,
};
use ferrite_packs::model::{PackKind, PackProvider, PackQuery};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ferrite_net::download::file_sha1;
use ferrite_net::url::UrlBuilder;
use ferrite_net::{Body, Client, Request};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::ModpackQuery;
use crate::details::{self, Description, License, LinkKind, ProjectDetails};

/// Public API base URL.
pub const API_URL: &str = "https://api.modrinth.com/v2";
/// Website base URL, for project pages.
pub const SITE_URL: &str = "https://modrinth.com";
/// Where Modrinth keeps icons, galleries and the pictures it copied from
/// descriptions.
pub(crate) const PICTURE_HOSTS: &[&str] = &["cdn.modrinth.com", "cdn-raw.modrinth.com"];
/// Largest page size the search endpoint accepts.
pub const MAX_LIMIT: u32 = 100;

pub struct Modrinth {
    client: Client,
    api_url: String,
}

impl Modrinth {
    pub fn new(client: Client) -> Self {
        Self::with_url(client, API_URL)
    }

    /// Use another API base URL (a mirror or a test server).
    pub fn with_url(client: Client, api_url: impl Into<String>) -> Self {
        Self {
            client,
            api_url: api_url.into(),
        }
    }

    fn url(&self, segments: &[&str]) -> UrlBuilder {
        UrlBuilder::new(&self.api_url, segments)
    }

    fn get<T: DeserializeOwned>(&self, url: String, what: &str) -> Result<T, ProviderError> {
        self.send(Request::get(url), what)
    }

    fn post<T: DeserializeOwned>(
        &self,
        url: String,
        body: &serde_json::Value,
        what: &str,
    ) -> Result<T, ProviderError> {
        let body = serde_json::to_vec(body).expect("JSON serializes");
        self.send(Request::post(url, Body::Json(body)), what)
    }

    fn send<T: DeserializeOwned>(&self, request: Request, what: &str) -> Result<T, ProviderError> {
        let response = self
            .client
            .send_json(request.header("Accept", "application/json"))
            .map_err(|e| ProviderError::Request {
                what: what.to_owned(),
                message: e.to_string(),
                cause: Some(Box::new(e)),
            })?;
        match response.status {
            200..=299 => {}
            404 => return Err(ProviderError::NotFound(what.to_owned())),
            status => {
                return Err(ProviderError::Request {
                    what: what.to_owned(),
                    message: format!("HTTP {status}{}", error_detail(&response.value)),
                    cause: None,
                });
            }
        }
        serde_json::from_value(response.value).map_err(|e| ProviderError::BadResponse {
            what: what.to_owned(),
            message: e.to_string(),
        })
    }

    /// Fill in the project of dependencies that name only a version.
    /// Dependencies that name neither (an external file) are dropped.
    fn resolve_dependencies(
        &self,
        deps: Vec<RawDependency>,
    ) -> Result<Vec<Dependency>, ProviderError> {
        let mut out = Vec::new();
        for d in deps {
            let Some(kind) = d.kind() else { continue };
            let project_id = match (d.project_id, &d.version_id) {
                (Some(p), _) => p,
                (None, Some(v)) if kind == DependencyKind::Required => {
                    let url = self.url(&["version", v]).build();
                    let version: RawVersion = self.get(url, &format!("Modrinth version {v}"))?;
                    version.project_id
                }
                _ => continue,
            };
            out.push(Dependency {
                project_id,
                version_id: d.version_id,
                kind,
            });
        }
        Ok(out)
    }

    fn convert(&self, raw: RawVersion) -> Result<ModVersion, ProviderError> {
        let file = raw
            .files
            .iter()
            .find(|f| f.primary)
            .or_else(|| raw.files.first())
            .ok_or_else(|| ProviderError::BadResponse {
                what: format!("Modrinth version {}", raw.id),
                message: "the version has no files".into(),
            })?;
        let file = ModFile {
            file_name: file.filename.clone(),
            url: Some(file.url.clone()),
            sha1: file.hashes.sha1.as_ref().map(|h| h.to_ascii_lowercase()),
            size: file.size,
        };
        Ok(ModVersion {
            source: ModSource::Modrinth,
            dependencies: self.resolve_dependencies(raw.dependencies)?,
            project_id: raw.project_id,
            id: raw.id,
            name: raw.name,
            version_number: raw.version_number,
            channel: match raw.version_type.as_str() {
                "beta" => Channel::Beta,
                "alpha" => Channel::Alpha,
                _ => Channel::Release,
            },
            game_versions: raw.game_versions,
            loaders: raw
                .loaders
                .into_iter()
                .map(|l| l.to_ascii_lowercase())
                .collect(),
            published: raw.date_published,
            file,
        })
    }
}

/// Most ids or hashes sent in one request.
const BATCH: usize = 100;

/// Modpacks and lookups by file hash, used to import modpacks.
impl Modrinth {
    fn raw_project(&self, id_or_slug: &str) -> Result<RawProject, ProviderError> {
        let url = self.url(&["project", id_or_slug]).build();
        self.get(url, &format!("Modrinth project {id_or_slug:?}"))
    }

    /// Search for projects whose type is `kind`, as Modrinth's pages name it.
    /// `page` is the size of the page and what comes before it.
    fn search_projects(
        &self,
        kind: &str,
        text: &str,
        facets: &[Vec<String>],
        (limit, offset): (u32, u32),
        what: &str,
    ) -> Result<SearchPage, ProviderError> {
        let facets = serde_json::to_string(facets).expect("strings serialize");
        let url = self
            .url(&["search"])
            .query("query", text)
            .query("facets", facets)
            .query("index", "relevance")
            .query("limit", limit.clamp(1, MAX_LIMIT).to_string())
            .query("offset", offset.to_string())
            .build();
        let raw: RawSearch = self.get(url, what)?;
        let project = |h: RawHit| Project {
            source: ModSource::Modrinth,
            page_url: Some(format!(
                "{SITE_URL}/{kind}/{}",
                ferrite_net::url::encode_component(&h.slug)
            )),
            id: h.project_id,
            slug: Some(h.slug),
            title: h.title,
            summary: h.description,
            author: h.author,
            downloads: h.downloads,
            icon_url: icon_url(h.icon_url),
            server: h
                .server_side
                .as_deref()
                .and_then(ServerSupport::from_modrinth),
        };
        Ok(SearchPage {
            total: raw.total_hits,
            hits: raw.hits.into_iter().map(project).collect(),
        })
    }

    /// Modpacks that match `query`.
    pub fn search_modpacks(&self, query: &ModpackQuery) -> Result<SearchPage, ProviderError> {
        let mut facets = vec![vec!["project_type:modpack".to_owned()]];
        if let Some(loader) = query.loader {
            facets.push(vec![format!("categories:{}", loader.key())]);
        }
        if let Some(game) = &query.game_version {
            facets.push(vec![format!("versions:{game}")]);
        }
        let page = (query.limit, query.offset);
        let what = "Modrinth modpack search";
        self.search_projects("modpack", &query.text, &facets, page, what)
    }

    /// A modpack project by id or slug.
    pub fn modpack(&self, id_or_slug: &str) -> Result<Project, ProviderError> {
        let raw = self.raw_project(id_or_slug)?;
        if raw.project_type.as_deref().is_some_and(|t| t != "modpack") {
            return Err(ProviderError::NotFound(format!(
                "Modrinth modpack {id_or_slug:?} (it is a {})",
                raw.project_type.unwrap_or_default()
            )));
        }
        Ok(project_from(raw, "modpack"))
    }

    /// Every version of a modpack (by project id), in any order. The
    /// file of each is its `.mrpack`.
    pub fn modpack_versions(&self, project_id: &str) -> Result<Vec<ModVersion>, ProviderError> {
        self.every_version(project_id)
    }

    fn every_version(&self, project_id: &str) -> Result<Vec<ModVersion>, ProviderError> {
        let url = self.url(&["project", project_id, "version"]).build();
        let raw: Vec<RawVersion> = self.get(url, &format!("Modrinth versions of {project_id}"))?;
        raw.into_iter().map(|v| self.convert(v)).collect()
    }

    /// For the files with these SHA-1 hashes, the newest version of their
    /// projects that `shown` shows, by hash. Hashes without one are left out.
    fn newest_by_sha1(
        &self,
        hashes: &[String],
        target: &Target,
        shown: ShownVersions,
    ) -> Result<BTreeMap<String, ModVersion>, ProviderError> {
        let mut out = BTreeMap::new();
        for chunk in hashes.chunks(BATCH) {
            let url = self.url(&["version_files", "update"]).build();
            let mut body = serde_json::json!({"hashes": chunk, "algorithm": "sha1"});
            // A version for another loader could not run; see
            // `ShownVersions::newest`.
            body["loaders"] = serde_json::json!([target.loader.key()]);
            if !shown.unfit {
                body["game_versions"] = serde_json::json!([target.game_version]);
            }
            let channels = Channel::ALL.into_iter().filter(|c| *c <= shown.channel);
            body["version_types"] = channels.map(Channel::key).collect();
            let raw: BTreeMap<String, RawVersion> =
                self.post(url, &body, "Modrinth's newest versions of files")?;
            for (hash, version) in raw {
                let version = self.convert(version)?;
                if shown.shows(&version, target) {
                    out.insert(hash.to_ascii_lowercase(), version);
                }
            }
        }
        Ok(out)
    }

    /// What there is for the mods that Modrinth knows by their files, in two
    /// requests for a hundred of them. `None` for the others.
    fn latest_by_file(
        &self,
        mods: &[&InstalledMod],
        target: &Target,
        shown: ShownVersions,
    ) -> Result<Vec<Option<Latest>>, ProviderError> {
        let hash = |m: &InstalledMod| m.sha1.as_ref().map(|h| h.to_ascii_lowercase());
        let hashes: Vec<String> = mods.iter().filter_map(|m| hash(m)).collect();
        if hashes.is_empty() {
            return Ok(vec![None; mods.len()]);
        }
        let known = self.versions_by_sha1(&hashes)?;
        let mut newest = self.newest_by_sha1(&hashes, target, shown)?;
        let one = |m: &&InstalledMod| {
            let hash = hash(m)?;
            // The same file can be in more than one project.
            let of_project = |v: &ModVersion| v.project_id == m.project_id;
            let installed = known.get(&hash).filter(|v| of_project(v))?;
            let newest = newest.remove(&hash);
            if newest.as_ref().is_some_and(|v| !of_project(v)) {
                return None;
            }
            Some(Latest {
                newest,
                installed: Some(installed.published.clone()),
            })
        };
        Ok(mods.iter().map(one).collect())
    }

    /// The versions that published files with these SHA-1 hashes, by
    /// hash. Hashes Modrinth does not know are left out. The version's
    /// `file` is the one with the hash.
    pub fn versions_by_sha1(
        &self,
        hashes: &[String],
    ) -> Result<BTreeMap<String, ModVersion>, ProviderError> {
        let mut out = BTreeMap::new();
        for chunk in hashes.chunks(BATCH) {
            let url = self.url(&["version_files"]).build();
            let body = serde_json::json!({"hashes": chunk, "algorithm": "sha1"});
            let raw: BTreeMap<String, RawVersion> =
                self.post(url, &body, "Modrinth versions by file hash")?;
            for (hash, mut version) in raw {
                let hash = hash.to_ascii_lowercase();
                // Make the file with this hash the one the version names.
                for f in &mut version.files {
                    f.primary = f
                        .hashes
                        .sha1
                        .as_deref()
                        .is_some_and(|h| h.eq_ignore_ascii_case(&hash));
                }
                out.insert(hash, self.convert(version)?);
            }
        }
        Ok(out)
    }

    /// The projects and versions that published files with these SHA-1
    /// hashes, by hash. Those that Modrinth does not know are left out.
    pub fn published_by_sha1(
        &self,
        hashes: &[String],
    ) -> Result<BTreeMap<String, (Project, ModVersion)>, ProviderError> {
        let versions = self.versions_by_sha1(hashes)?;
        let ids: BTreeSet<String> = versions.values().map(|v| v.project_id.clone()).collect();
        let projects = self.projects(&ids.into_iter().collect::<Vec<_>>())?;
        let with_project = |(hash, version): (String, ModVersion)| {
            let project = projects.iter().find(|p| p.id == version.project_id)?;
            Some((hash, (project.clone(), version)))
        };
        Ok(versions.into_iter().filter_map(with_project).collect())
    }

    /// The long description, links and pictures of a project of any type.
    pub fn details(&self, id: &str) -> Result<ProjectDetails, ProviderError> {
        let url = self.url(&["project", id]).build();
        let raw: RawDetails = self.get(url, &format!("Modrinth project {id:?}"))?;
        let mut links = vec![
            (LinkKind::Source, raw.source_url),
            (LinkKind::Issues, raw.issues_url),
            (LinkKind::Wiki, raw.wiki_url),
            (LinkKind::Discord, raw.discord_url),
        ];
        let donate = |d: RawDonation| (LinkKind::Donate(d.platform), Some(d.url));
        links.extend(raw.donation_urls.into_iter().map(donate));
        let mut gallery = raw.gallery;
        // The author's own order, after the picture for the project's card.
        gallery.sort_by_key(|p| (!p.featured, p.ordering));
        Ok(ProjectDetails {
            source: ModSource::Modrinth,
            id: raw.id,
            description: Description::Markdown(raw.body.unwrap_or_default()),
            links: details::links(ModSource::Modrinth, links),
            license: raw.license.and_then(license),
            published: raw.published,
            updated: raw.updated,
            categories: raw.categories,
            loaders: raw.loaders,
            // Modrinth lists them the oldest first.
            game_versions: raw.game_versions.into_iter().rev().collect(),
            pictures: details::pictures(gallery.into_iter().map(|p| (p.url, p.title))),
        })
    }

    /// Projects by id; ids Modrinth does not know are left out.
    pub fn projects(&self, ids: &[String]) -> Result<Vec<Project>, ProviderError> {
        let mut out = Vec::new();
        for chunk in ids.chunks(BATCH) {
            let list: Vec<&str> = chunk.iter().map(String::as_str).collect();
            let url = self
                .url(&["projects"])
                .query("ids", json_list(&list))
                .build();
            let raw: Vec<RawProject> = self.get(url, "Modrinth projects")?;
            out.extend(raw.into_iter().map(|p| {
                let kind = p.project_type.clone().unwrap_or_else(|| "mod".into());
                project_from(p, &kind)
            }));
        }
        Ok(out)
    }
}

fn project_from(raw: RawProject, kind: &str) -> Project {
    Project {
        source: ModSource::Modrinth,
        page_url: Some(format!(
            "{SITE_URL}/{}/{}",
            ferrite_net::url::encode_component(kind),
            ferrite_net::url::encode_component(&raw.slug)
        )),
        id: raw.id,
        slug: Some(raw.slug),
        title: raw.title,
        summary: raw.description,
        author: None,
        downloads: raw.downloads,
        icon_url: icon_url(raw.icon_url),
        server: raw
            .server_side
            .as_deref()
            .and_then(ServerSupport::from_modrinth),
    }
}

/// Modrinth's name for the license, or without one its id: an SPDX id, or
/// the author's own words after `LicenseRef-`.
fn license(raw: RawLicense) -> Option<License> {
    let name = match raw.id.strip_prefix("LicenseRef-") {
        _ if !raw.name.trim().is_empty() => raw.name,
        Some(own) => own.replace('-', " "),
        None => raw.id,
    };
    let url = raw.url.as_deref();
    (!name.is_empty()).then(|| License {
        name,
        url: url.and_then(|u| details::web_address(ModSource::Modrinth, u)),
    })
}

/// An icon address as the API gives it: Modrinth sends an empty string
/// for a project without an icon.
fn icon_url(raw: Option<String>) -> Option<String> {
    raw.filter(|u| !u.trim().is_empty())
}

/// The `description` or `error` field of an error body, if any.
fn error_detail(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(o) => o
            .get("description")
            .or_else(|| o.get("error"))
            .and_then(|v| v.as_str())
            .map(|s| format!(": {s}"))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn json_list(items: &[&str]) -> String {
    serde_json::to_string(items).expect("strings serialize")
}

impl ModProvider for Modrinth {
    fn source(&self) -> ModSource {
        ModSource::Modrinth
    }

    fn search(&self, query: &SearchQuery) -> Result<SearchPage, ProviderError> {
        // Facets: an outer list is AND, an inner list is OR.
        let mut facets = vec![vec!["project_type:mod".to_owned()]];
        if !query.unfit {
            facets.push(vec![format!("categories:{}", query.target.loader.key())]);
            facets.push(vec![format!("versions:{}", query.target.game_version)]);
        }
        let page = (query.limit, query.offset);
        self.search_projects("mod", &query.text, &facets, page, "Modrinth search")
    }

    fn project(&self, id_or_slug: &str) -> Result<Project, ProviderError> {
        let raw = self.raw_project(id_or_slug)?;
        if raw.project_type.as_deref().is_some_and(|t| t != "mod") {
            return Err(ProviderError::NotFound(format!(
                "Modrinth mod {id_or_slug:?} (it is a {})",
                raw.project_type.unwrap_or_default()
            )));
        }
        Ok(project_from(raw, "mod"))
    }

    fn versions(
        &self,
        project_id: &str,
        target: &Target,
    ) -> Result<Vec<ModVersion>, ProviderError> {
        let url = self
            .url(&["project", project_id, "version"])
            .query("loaders", json_list(&[target.loader.key()]))
            .query("game_versions", json_list(&[&target.game_version]))
            .build();
        let raw: Vec<RawVersion> = self.get(url, &format!("Modrinth versions of {project_id}"))?;
        raw.into_iter()
            .map(|v| self.convert(v))
            .filter(|v| v.as_ref().map_or(true, |v| v.supports(target)))
            .collect()
    }

    fn all_versions(&self, project_id: &str) -> Result<Vec<ModVersion>, ProviderError> {
        self.every_version(project_id)
    }

    fn latest(
        &self,
        mods: &[&InstalledMod],
        target: &Target,
        shown: ShownVersions,
    ) -> Result<Vec<Latest>, ProviderError> {
        // A mirror may not know these requests.
        let found = self
            .latest_by_file(mods, target, shown)
            .unwrap_or_else(|_| vec![None; mods.len()]);
        let each = mods.iter().zip(found);
        each.map(|(m, found)| match found {
            Some(latest) => Ok(latest),
            None => latest_of(self, m, target, shown),
        })
        .collect()
    }

    fn version(&self, project_id: &str, version_id: &str) -> Result<ModVersion, ProviderError> {
        let url = self.url(&["version", version_id]).build();
        let raw: RawVersion = self.get(url, &format!("Modrinth version {version_id}"))?;
        if raw.project_id != project_id {
            return Err(ProviderError::BadResponse {
                what: format!("Modrinth version {version_id}"),
                message: format!("it belongs to project {}, not {project_id}", raw.project_id),
            });
        }
        self.convert(raw)
    }

    fn published(
        &self,
        files: &[&Path],
    ) -> Result<Vec<Option<(Project, ModVersion)>>, ProviderError> {
        let hashes: Vec<Option<String>> = files.iter().map(|f| file_sha1(f).ok()).collect();
        let known: Vec<String> = hashes.iter().flatten().cloned().collect();
        let found = self.published_by_sha1(&known)?;
        let of = |hash: Option<String>| found.get(&hash?).cloned();
        Ok(hashes.into_iter().map(of).collect())
    }
}

/// Modrinth's project type for a pack kind.
fn project_type(kind: PackKind) -> &'static str {
    match kind {
        PackKind::ResourcePack => "resourcepack",
        PackKind::Shader => "shader",
    }
}

impl PackProvider for Modrinth {
    fn source(&self) -> ModSource {
        ModSource::Modrinth
    }

    fn search_packs(&self, query: &PackQuery) -> Result<SearchPage, ProviderError> {
        let kind = project_type(query.kind);
        // Facets: an outer list is AND, an inner list is OR. Loaders are
        // also categories; resource packs all share one, so only shaders
        // are narrowed to the formats Iris loads.
        let mut facets = vec![vec![format!("project_type:{kind}")]];
        if query.kind == PackKind::Shader {
            facets.push(
                query
                    .kind
                    .loaders()
                    .iter()
                    .map(|l| format!("categories:{l}"))
                    .collect(),
            );
        }
        if let Some(game) = &query.game_version {
            facets.push(vec![format!("versions:{game}")]);
        }
        let page = (query.limit, query.offset);
        let what = format!("Modrinth {} search", query.kind);
        self.search_projects(kind, &query.text, &facets, page, &what)
    }

    fn pack_project(&self, kind: PackKind, id_or_slug: &str) -> Result<Project, ProviderError> {
        let raw = self.raw_project(id_or_slug)?;
        let wanted = project_type(kind);
        if raw.project_type.as_deref().is_some_and(|t| t != wanted) {
            return Err(ProviderError::NotFound(format!(
                "Modrinth {kind} {id_or_slug:?} (it is a {})",
                raw.project_type.unwrap_or_default()
            )));
        }
        Ok(project_from(raw, wanted))
    }

    fn pack_versions(
        &self,
        kind: PackKind,
        project_id: &str,
        game_version: Option<&str>,
    ) -> Result<Vec<ModVersion>, ProviderError> {
        let mut url = self
            .url(&["project", project_id, "version"])
            .query("loaders", json_list(kind.loaders()));
        if let Some(game) = game_version {
            url = url.query("game_versions", json_list(&[game]));
        }
        let raw: Vec<RawVersion> =
            self.get(url.build(), &format!("Modrinth versions of {project_id}"))?;
        raw.into_iter()
            .map(|v| self.convert(v))
            .filter(|v| v.as_ref().map_or(true, |v| kind.accepts(v, game_version)))
            .collect()
    }

    fn pack_version(
        &self,
        project_id: &str,
        version_id: &str,
    ) -> Result<ModVersion, ProviderError> {
        ModProvider::version(self, project_id, version_id)
    }
}

#[derive(Deserialize)]
struct RawSearch {
    hits: Vec<RawHit>,
    #[serde(default)]
    total_hits: Option<u64>,
}

#[derive(Deserialize)]
struct RawHit {
    project_id: String,
    slug: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    server_side: Option<String>,
}

#[derive(Deserialize, Clone)]
struct RawProject {
    id: String,
    slug: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    project_type: Option<String>,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    server_side: Option<String>,
}

#[derive(Deserialize)]
struct RawDetails {
    id: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    issues_url: Option<String>,
    #[serde(default)]
    wiki_url: Option<String>,
    #[serde(default)]
    discord_url: Option<String>,
    #[serde(default, deserialize_with = "details::or_default")]
    donation_urls: Vec<RawDonation>,
    #[serde(default)]
    license: Option<RawLicense>,
    #[serde(default)]
    published: Option<String>,
    #[serde(default)]
    updated: Option<String>,
    #[serde(default, deserialize_with = "details::or_default")]
    categories: Vec<String>,
    #[serde(default, deserialize_with = "details::or_default")]
    loaders: Vec<String>,
    #[serde(default, deserialize_with = "details::or_default")]
    game_versions: Vec<String>,
    #[serde(default, deserialize_with = "details::or_default")]
    gallery: Vec<RawPicture>,
}

#[derive(Deserialize)]
struct RawDonation {
    #[serde(default, deserialize_with = "details::or_default")]
    platform: String,
    #[serde(default, deserialize_with = "details::or_default")]
    url: String,
}

#[derive(Deserialize)]
struct RawLicense {
    #[serde(default, deserialize_with = "details::or_default")]
    id: String,
    #[serde(default, deserialize_with = "details::or_default")]
    name: String,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct RawPicture {
    url: String,
    #[serde(default, deserialize_with = "details::or_default")]
    featured: bool,
    #[serde(default)]
    title: Option<String>,
    #[serde(default, deserialize_with = "details::or_default")]
    ordering: i64,
}

#[derive(Deserialize)]
struct RawVersion {
    id: String,
    project_id: String,
    #[serde(default)]
    name: String,
    version_number: String,
    #[serde(default)]
    version_type: String,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    #[serde(default)]
    date_published: String,
    #[serde(default)]
    files: Vec<RawFile>,
    #[serde(default)]
    dependencies: Vec<RawDependency>,
}

#[derive(Deserialize)]
struct RawFile {
    url: String,
    filename: String,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    hashes: RawHashes,
}

#[derive(Deserialize, Default)]
struct RawHashes {
    #[serde(default)]
    sha1: Option<String>,
}

#[derive(Deserialize)]
struct RawDependency {
    #[serde(default)]
    version_id: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    dependency_type: String,
}

impl RawDependency {
    fn kind(&self) -> Option<DependencyKind> {
        Some(match self.dependency_type.as_str() {
            "required" => DependencyKind::Required,
            "optional" => DependencyKind::Optional,
            "incompatible" => DependencyKind::Incompatible,
            "embedded" => DependencyKind::Embedded,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_mods::model::{ModLoader, pick_version};
    use ferrite_net::memory::MemoryTransport;
    use ferrite_packs::model::{PackKind, PackQuery};
    use serde_json::json;

    use super::*;

    const API: &str = "https://api.test/v2";

    fn provider() -> (Arc<MemoryTransport>, Modrinth) {
        let t = Arc::new(MemoryTransport::new());
        let m = Modrinth::with_url(Client::new(t.clone()), API);
        (t, m)
    }

    fn version_json(
        id: &str,
        project: &str,
        kind: &str,
        date: &str,
        deps: serde_json::Value,
    ) -> serde_json::Value {
        json!({
            "id": id, "project_id": project, "name": format!("Version {id}"),
            "version_number": format!("{id}.0"), "version_type": kind,
            "game_versions": ["1.21.1"], "loaders": ["fabric", "quilt"],
            "date_published": date,
            "files": [
                {"url": format!("https://cdn.test/{id}-sources.jar"), "filename": format!("{id}-sources.jar"),
                 "primary": false, "size": 1, "hashes": {"sha1": "aa"}},
                {"url": format!("https://cdn.test/{id}.jar"), "filename": format!("{id}.jar"),
                 "primary": true, "size": 3, "hashes": {"sha1": "ABCDEF", "sha512": "00"}}
            ],
            "dependencies": deps
        })
    }

    #[test]
    fn details_of_a_project() {
        let (t, m) = provider();
        t.route(
            &format!("{API}/project/P1"),
            200,
            json!({
                "id": "P1", "slug": "sodium", "title": "Sodium", "project_type": "mod",
                "body": "# Sodium\n\nFast.",
                "source_url": "https://github.com/a/sodium", "issues_url": null,
                "wiki_url": "javascript:alert(1)", "discord_url": "https://discord.gg/x",
                "donation_urls": [{"id": "ko-fi", "platform": "Ko-fi", "url": "https://ko-fi.com/a"}],
                "license": {"id": "LicenseRef-All-Rights-Reserved", "name": "", "url": null},
                "published": "2021-01-03T00:53:34Z", "updated": "2026-12-08T17:00:48Z",
                "categories": ["optimization"], "loaders": ["fabric", "neoforge"],
                "game_versions": ["1.20.1", "1.21.1"],
                "gallery": [
                    {"url": "https://cdn.modrinth.com/2.png", "featured": false, "title": "", "ordering": 2},
                    {"url": "https://cdn.modrinth.com/1.png", "featured": false, "title": "One", "ordering": 1},
                    {"url": "https://cdn.modrinth.com/9.png", "featured": true, "title": null, "ordering": 9}
                ]
            })
            .to_string(),
        );
        let d = m.details("P1").unwrap();
        assert_eq!(d.description.text(), "# Sodium\n\nFast.");
        let links: Vec<_> = d.links.iter().map(|l| (&l.kind, l.url.as_str())).collect();
        assert_eq!(
            links,
            [
                (&LinkKind::Source, "https://github.com/a/sodium"),
                (&LinkKind::Discord, "https://discord.gg/x"),
                (&LinkKind::Donate("Ko-fi".into()), "https://ko-fi.com/a"),
            ]
        );
        assert_eq!(d.license.unwrap().name, "All Rights Reserved");
        assert_eq!(d.game_versions, ["1.21.1", "1.20.1"]);
        assert_eq!(d.loaders, ["fabric", "neoforge"]);
        let pictures: Vec<_> = d
            .pictures
            .iter()
            .map(|p| (&p.url[p.url.len() - 5..], p.title.as_deref()))
            .collect();
        assert_eq!(
            pictures,
            [("9.png", None), ("1.png", Some("One")), ("2.png", None)]
        );
    }

    #[test]
    fn details_of_a_project_that_says_little() {
        let (t, m) = provider();
        let url = format!("{API}/project/P2");
        let little = json!({"id": "P2", "body": null, "license": {"id": "MIT", "name": "MIT License"},
            "gallery": null, "donation_urls": null, "categories": []});
        t.route(&url, 200, little.to_string());
        let d = m.details("P2").unwrap();
        assert!(d.description.is_empty());
        assert!(d.links.is_empty() && d.pictures.is_empty());
        assert_eq!(d.license.unwrap().name, "MIT License");
        assert_eq!(d.updated, None);
        t.route(&format!("{API}/project/P3"), 404, "{}");
        assert!(matches!(m.details("P3"), Err(ProviderError::NotFound(_))));
    }

    #[test]
    fn searches_with_facets() {
        let (t, m) = provider();
        let url = format!(
            "{API}/search?query=sodium%20x&facets={}&index=relevance&limit=5&offset=10",
            ferrite_net::url::encode_component(
                r#"[["project_type:mod"],["categories:fabric"],["versions:1.21.1"]]"#
            )
        );
        t.route(
            &url,
            200,
            json!({"hits": [{"project_id": "AANobbMI", "slug": "sodium", "title": "Sodium",
                "description": "fast", "author": "jellysquid3", "downloads": 9,
                "icon_url": "https://cdn.modrinth.com/data/AANobbMI/icon.png"},
                {"project_id": "P2", "slug": "plain", "title": "Plain", "icon_url": ""}],
                "total_hits": 2, "offset": 10, "limit": 5})
            .to_string(),
        );
        let mut q = SearchQuery::new("sodium x", Target::new("1.21.1", ModLoader::Fabric));
        q.limit = 5;
        q.offset = 10;
        let page = m.search(&q).unwrap();
        assert_eq!(page.total, Some(2));
        let hit = &page.hits[0];
        assert_eq!(hit.id, "AANobbMI");
        assert_eq!(
            hit.page_url.as_deref(),
            Some("https://modrinth.com/mod/sodium")
        );
        assert_eq!(hit.author.as_deref(), Some("jellysquid3"));
        assert_eq!(
            hit.icon_url.as_deref(),
            Some("https://cdn.modrinth.com/data/AANobbMI/icon.png")
        );
        assert_eq!(page.hits[1].icon_url, None, "an empty icon address is none");
    }

    #[test]
    fn lists_versions_and_resolves_version_only_dependencies() {
        let (t, m) = provider();
        let url = format!(
            "{API}/project/P1/version?loaders={}&game_versions={}",
            ferrite_net::url::encode_component(r#"["neoforge"]"#),
            ferrite_net::url::encode_component(r#"["1.21.1"]"#)
        );
        let mut v1 = version_json(
            "v1",
            "P1",
            "release",
            "2024-01-01T00:00:00Z",
            json!([
                {"version_id": "libv", "project_id": null, "dependency_type": "required"},
                {"project_id": "OPT", "dependency_type": "optional"},
                {"file_name": "external.jar", "dependency_type": "required"},
                {"project_id": "BAD", "dependency_type": "incompatible"}
            ]),
        );
        v1["loaders"] = json!(["NeoForge"]);
        let mut v2 = version_json("v2", "P1", "beta", "2024-02-01T00:00:00Z", json!([]));
        v2["loaders"] = json!(["neoforge"]);
        let mut wrong = version_json("v3", "P1", "release", "2024-03-01T00:00:00Z", json!([]));
        wrong["game_versions"] = json!(["1.20.1"]);
        t.route(&url, 200, json!([v1, v2, wrong]).to_string());
        t.route(
            &format!("{API}/version/libv"),
            200,
            version_json("libv", "LIB", "release", "2023-01-01T00:00:00Z", json!([])).to_string(),
        );

        let target = Target::new("1.21.1", ModLoader::NeoForge);
        let versions = m.versions("P1", &target).unwrap();
        assert_eq!(versions.len(), 2, "the 1.20.1 version is filtered out");
        let picked = pick_version(&versions, &target, Channel::Release).unwrap();
        assert_eq!(picked.id, "v1");
        assert_eq!(picked.file.file_name, "v1.jar");
        assert_eq!(picked.file.sha1.as_deref(), Some("abcdef"));
        assert_eq!(picked.file.size, Some(3));
        assert_eq!(
            picked.dependencies,
            vec![
                Dependency {
                    project_id: "LIB".into(),
                    version_id: Some("libv".into()),
                    kind: DependencyKind::Required
                },
                Dependency {
                    project_id: "OPT".into(),
                    version_id: None,
                    kind: DependencyKind::Optional
                },
                Dependency {
                    project_id: "BAD".into(),
                    version_id: None,
                    kind: DependencyKind::Incompatible
                },
            ]
        );
        assert_eq!(
            pick_version(&versions, &target, Channel::Beta).unwrap().id,
            "v2"
        );
    }

    #[test]
    fn project_lookup_by_slug_and_errors() {
        let (t, m) = provider();
        t.route(
            &format!("{API}/project/fabric-api"),
            200,
            json!({"id": "P7", "slug": "fabric-api", "title": "Fabric API", "description": "d",
                "downloads": 5, "project_type": "mod", "icon_url": "https://cdn/p7.webp"})
            .to_string(),
        );
        t.route(
            &format!("{API}/project/pack"),
            200,
            json!({"id": "P8", "slug": "pack", "title": "Pack", "project_type": "modpack"})
                .to_string(),
        );
        t.route(
            &format!("{API}/project/limited"),
            429,
            json!({"error": "ratelimit_error", "description": "slow down"}).to_string(),
        );
        let project = m.project("fabric-api").unwrap();
        assert_eq!(project.id, "P7");
        assert_eq!(project.icon_url.as_deref(), Some("https://cdn/p7.webp"));
        assert!(matches!(
            m.project("missing"),
            Err(ProviderError::NotFound(_))
        ));
        assert!(matches!(m.project("pack"), Err(ProviderError::NotFound(_))));
        let err = m.project("limited").unwrap_err().to_string();
        assert!(err.contains("HTTP 429: slow down"), "{err}");
    }

    #[test]
    fn path_segments_are_encoded() {
        let (t, m) = provider();
        let _ = m.project("../search?x=1");
        assert_eq!(
            t.requests()[0].url,
            format!("{API}/project/..%2Fsearch%3Fx%3D1")
        );
    }

    #[test]
    fn version_must_belong_to_project() {
        let (t, m) = provider();
        t.route(
            &format!("{API}/version/v9"),
            200,
            version_json("v9", "OTHER", "release", "x", json!([])).to_string(),
        );
        assert!(matches!(
            m.version("P1", "v9"),
            Err(ProviderError::BadResponse { .. })
        ));
        assert_eq!(m.version("OTHER", "v9").unwrap().channel, Channel::Release);
    }

    #[test]
    fn searches_packs_by_kind() {
        let (t, m) = provider();
        let shader_url = format!(
            "{API}/search?query=compl&facets={}&index=relevance&limit=20&offset=0",
            ferrite_net::url::encode_component(
                r#"[["project_type:shader"],["categories:iris","categories:optifine"],["versions:1.21.1"]]"#
            )
        );
        t.route(
            &shader_url,
            200,
            json!({"hits": [{"project_id": "HV", "slug": "complementary", "title": "Compl"}],
                "total_hits": 1})
            .to_string(),
        );
        let q = PackQuery::new(PackKind::Shader, "compl", Some("1.21.1".into()));
        let page = m.search_packs(&q).unwrap();
        assert_eq!(
            page.hits[0].page_url.as_deref(),
            Some("https://modrinth.com/shader/complementary")
        );

        let rp_url = format!(
            "{API}/search?query=&facets={}&index=relevance&limit=20&offset=0",
            ferrite_net::url::encode_component(r#"[["project_type:resourcepack"]]"#)
        );
        t.route(&rp_url, 200, json!({"hits": []}).to_string());
        let q = PackQuery::new(PackKind::ResourcePack, "", None);
        assert!(m.search_packs(&q).unwrap().hits.is_empty());
    }

    #[test]
    fn searches_modpacks() {
        let (t, m) = provider();
        let url = |text: &str, facets: &str| {
            format!(
                "{API}/search?query={text}&facets={}&index=relevance&limit=20&offset=0",
                ferrite_net::url::encode_component(facets)
            )
        };
        t.route(
            &url("fab", r#"[["project_type:modpack"]]"#),
            200,
            json!({"hits": [{"project_id": "PK", "slug": "fo", "title": "Fabulous"}],
                "total_hits": 1})
            .to_string(),
        );
        let mut q = ModpackQuery::new("fab");
        let page = m.search_modpacks(&q).unwrap();
        let page_url = page.hits[0].page_url.as_deref();
        assert_eq!(page_url, Some("https://modrinth.com/modpack/fo"));

        let facets = r#"[["project_type:modpack"],["categories:neoforge"],["versions:1.21.1"]]"#;
        t.route(&url("fab", facets), 200, json!({"hits": []}).to_string());
        q.loader = Some(ModLoader::NeoForge);
        q.game_version = Some("1.21.1".into());
        assert!(m.search_modpacks(&q).unwrap().hits.is_empty());
    }

    #[test]
    fn pack_projects_and_versions() {
        let (t, m) = provider();
        t.route(
            &format!("{API}/project/faithful"),
            200,
            json!({"id": "RP", "slug": "faithful", "title": "Faithful", "project_type": "resourcepack"})
                .to_string(),
        );
        let p = m.pack_project(PackKind::ResourcePack, "faithful").unwrap();
        assert_eq!(
            p.page_url.as_deref(),
            Some("https://modrinth.com/resourcepack/faithful")
        );
        assert!(matches!(
            m.pack_project(PackKind::Shader, "faithful"),
            Err(ProviderError::NotFound(_))
        ));

        let url = format!(
            "{API}/project/SH/version?loaders={}&game_versions={}",
            ferrite_net::url::encode_component(r#"["iris","optifine"]"#),
            ferrite_net::url::encode_component(r#"["1.21.1"]"#)
        );
        let mut a = version_json("a", "SH", "release", "2024-01-01T00:00:00Z", json!([]));
        a["loaders"] = json!(["iris", "optifine"]);
        a["files"][1]["filename"] = json!("Shader_a.zip");
        let mut b = version_json("b", "SH", "release", "2024-02-01T00:00:00Z", json!([]));
        b["loaders"] = json!(["canvas"]);
        t.route(&url, 200, json!([a, b]).to_string());
        let versions = m
            .pack_versions(PackKind::Shader, "SH", Some("1.21.1"))
            .unwrap();
        assert_eq!(versions.len(), 1, "the Canvas-only version does not fit");
        assert_eq!(versions[0].file.file_name, "Shader_a.zip");
    }

    #[test]
    fn modpacks_and_their_versions() {
        let (t, m) = provider();
        t.route(
            &format!("{API}/project/fo"),
            200,
            json!({"id": "P8", "slug": "fo", "title": "Fab Opt", "project_type": "modpack"})
                .to_string(),
        );
        t.route(
            &format!("{API}/project/sodium"),
            200,
            json!({"id": "P1", "slug": "sodium", "title": "Sodium", "project_type": "mod"})
                .to_string(),
        );
        let mut v = version_json("pv", "P8", "release", "2024-01-01T00:00:00Z", json!([]));
        v["files"][1]["filename"] = json!("Fab Opt 1.0.mrpack");
        t.route(
            &format!("{API}/project/P8/version"),
            200,
            json!([v]).to_string(),
        );
        let pack = m.modpack("fo").unwrap();
        assert_eq!(pack.id, "P8");
        assert_eq!(
            pack.page_url.as_deref(),
            Some("https://modrinth.com/modpack/fo")
        );
        assert!(matches!(
            m.modpack("sodium"),
            Err(ProviderError::NotFound(_))
        ));
        let versions = m.modpack_versions("P8").unwrap();
        assert_eq!(versions[0].file.file_name, "Fab Opt 1.0.mrpack");
    }

    fn installed(project: &str, version: &str, sha1: Option<&str>) -> InstalledMod {
        let m = json!({"source": "modrinth", "project_id": project, "title": project,
            "version_id": version, "version_number": version, "channel": "release",
            "file_name": format!("{project}.jar"), "sha1": sha1, "explicit": true,
            "target": {"game_version": "1.21.1", "loader": "fabric"}});
        serde_json::from_value(m).unwrap()
    }

    #[test]
    fn asks_for_the_newest_versions_of_many_mods_at_once() {
        let (t, m) = provider();
        let release = |id: &str, project: &str, date: &str| {
            version_json(id, project, "release", date, json!([]))
        };
        let known = json!({"aa": release("a1", "A", "2024-01"), "bb": release("b1", "B", "2024-01"),
            "cc": release("c1", "ELSE", "2024-01")});
        t.route(&format!("{API}/version_files"), 200, known.to_string());
        let newest =
            json!({"aa": release("a2", "A", "2024-02"), "cc": release("c2", "ELSE", "2024-02")});
        let url = format!("{API}/version_files/update");
        t.route(&url, 200, newest.to_string());
        // The file of `C` is known by another project, and `D` has no hash.
        for id in ["C", "D"] {
            let query = "loaders=%5B%22fabric%22%5D&game_versions=%5B%221.21.1%22%5D";
            let list = json!([release("x1", id, "2024-01"), release("x2", id, "2024-03")]);
            let url = format!("{API}/project/{id}/version?{query}");
            t.route(&url, 200, list.to_string());
        }
        let mods = [
            installed("A", "a1", Some("AA")),
            installed("B", "b1", Some("bb")),
            installed("C", "x1", Some("cc")),
            installed("D", "x1", None),
        ];
        let mods: Vec<&InstalledMod> = mods.iter().collect();
        let target = Target::new("1.21.1", ModLoader::Fabric);
        let latest = m.latest(&mods, &target, ShownVersions::default()).unwrap();
        let found = |l: &Latest| {
            let newest = l.newest.as_ref().map(|v| v.id.clone());
            (newest, l.installed.clone())
        };
        let found: Vec<_> = latest.iter().map(found).collect();
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(
            found,
            [
                (some("a2"), some("2024-01")),
                (None, some("2024-01")),
                (some("x2"), some("2024-01")),
                (some("x2"), some("2024-01")),
            ]
        );
        assert_eq!(t.requests().len(), 4);
        let body = |i: usize| {
            let Body::Json(body) = &t.requests()[i].body else {
                panic!("JSON body expected")
            };
            serde_json::from_slice::<serde_json::Value>(body).unwrap()
        };
        assert_eq!(
            body(1),
            json!({"hashes": ["aa", "bb", "cc"], "algorithm": "sha1", "loaders": ["fabric"],
                "game_versions": ["1.21.1"], "version_types": ["release"]})
        );
        let all = ShownVersions {
            channel: Channel::Alpha,
            unfit: true,
        };
        m.latest(&mods[..1], &target, all).unwrap();
        assert_eq!(
            body(5),
            json!({"hashes": ["aa"], "algorithm": "sha1", "loaders": ["fabric"],
            "version_types": ["release", "beta", "alpha"]})
        );
    }

    #[test]
    fn looks_up_versions_by_hash_and_projects_by_id() {
        let (t, m) = provider();
        t.route(
            &format!("{API}/version_files"),
            200,
            json!({"AA": version_json("v1", "P1", "release", "d", json!([]))}).to_string(),
        );
        let found = m
            .versions_by_sha1(&["aa".to_owned(), "bb".to_owned()])
            .unwrap();
        assert_eq!(found.len(), 1);
        let v = &found["aa"];
        assert_eq!(v.project_id, "P1");
        assert_eq!(
            v.file.file_name, "v1-sources.jar",
            "the file with the hash is the version's file"
        );
        let req = &t.requests()[0];
        assert_eq!(req.method, ferrite_net::Method::Post);
        let Body::Json(body) = &req.body else {
            panic!("JSON body expected")
        };
        let body: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(body, json!({"hashes": ["aa", "bb"], "algorithm": "sha1"}));

        let url = format!(
            "{API}/projects?ids={}",
            ferrite_net::url::encode_component(r#"["P1"]"#)
        );
        t.route(
            &url,
            200,
            json!([{"id": "P1", "slug": "sodium", "title": "Sodium", "project_type": "mod",
                "client_side": "required", "server_side": "unsupported"}])
            .to_string(),
        );
        let dir = tempfile::tempdir().unwrap();
        let (jar, other) = (dir.path().join("a.jar"), dir.path().join("b.jar"));
        std::fs::write(&jar, "jar").unwrap();
        std::fs::write(&other, "other").unwrap();
        let sha1 = ferrite_net::download::bytes_sha1(b"jar");
        let version = version_json("v1", "P1", "release", "d", json!([]));
        let known = json!({ sha1: version }).to_string();
        t.route(&format!("{API}/version_files"), 200, known);
        let found = m.published(&[&other, &jar]).unwrap();
        assert!(found[0].is_none());
        let (project, version) = found[1].as_ref().unwrap();
        assert_eq!((&*project.title, &*version.id), ("Sodium", "v1"));

        let projects = m.projects(&["P1".to_owned()]).unwrap();
        assert_eq!(projects[0].title, "Sodium");
        assert_eq!(projects[0].server, Some(ServerSupport::Unsupported));
        assert_eq!(
            projects[0].page_url.as_deref(),
            Some("https://modrinth.com/mod/sodium")
        );
    }
}
