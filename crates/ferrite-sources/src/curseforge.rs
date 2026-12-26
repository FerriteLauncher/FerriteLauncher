//! CurseForge as a [`ModProvider`] and a [`PackProvider`] (resource packs
//! and shaders), through the CurseForge Core API
//! (<https://docs.curseforge.com/rest-api/>).
//!
//! Every request needs an API key in the `x-api-key` header. Keys are
//! issued to an application by CurseForge; this module never ships one, it
//! takes the key from its caller. Without a key every call fails with
//! [`ProviderError::NotConfigured`].
//!
//! Mod authors can forbid downloads through third-party applications.
//! The API then gives a file no download URL, and this module reports the
//! file with `url: None` rather than guessing a CDN address.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;

use ferrite_mods::model::{
    Channel, Dependency, DependencyKind, InstalledMod, Latest, ModFile, ModProvider, ModSource,
    ModVersion, Project, ProviderError, SearchPage, SearchQuery, ShownVersions, Target, latest_of,
};
use ferrite_net::url::UrlBuilder;
use ferrite_net::{Body, Client, Request};
use ferrite_packs::model::{PackKind, PackProvider, PackQuery};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::ModpackQuery;
use crate::details::{self, Description, LinkKind, ProjectDetails};

/// Core API base URL.
pub const API_URL: &str = "https://api.curseforge.com";
/// Website base URL, for links without a host.
pub const SITE_URL: &str = "https://www.curseforge.com";
/// Where CurseForge keeps logos, screenshots and the pictures of
/// descriptions.
pub(crate) const PICTURE_HOSTS: &[&str] = &["media.forgecdn.net"];
/// Game id of Minecraft.
pub const MINECRAFT_GAME_ID: u32 = 432;
/// Class (section) id of Minecraft Java Edition mods.
pub const MODS_CLASS_ID: u32 = 6;
/// Class id of resource packs.
pub const RESOURCE_PACKS_CLASS_ID: u32 = 12;
/// Class id of shader packs.
pub const SHADERS_CLASS_ID: u32 = 6552;
/// Class id of modpacks.
pub const MODPACKS_CLASS_ID: u32 = 4471;
/// Most ids sent in one request.
const BATCH: usize = 100;
/// Largest page size the API accepts.
pub const MAX_PAGE_SIZE: u32 = 50;
/// `index + pageSize` may not exceed this.
pub const MAX_RESULT_WINDOW: u32 = 10_000;
/// Most files read from one mod's file list.
const MAX_FILES: u32 = 500;

/// `ModLoaderType` values of the API.
fn loader_type(loader: ferrite_mods::model::ModLoader) -> u32 {
    match loader {
        ferrite_mods::model::ModLoader::Fabric => 4,
        ferrite_mods::model::ModLoader::NeoForge => 6,
    }
}

/// The key of a loader by its `ModLoaderType`.
fn loader_key(kind: u32) -> Option<&'static str> {
    Some(match kind {
        1 => "forge",
        4 => "fabric",
        5 => "quilt",
        6 => "neoforge",
        _ => return None,
    })
}

/// Loader names as they appear in a file's `gameVersions`.
const LOADER_NAMES: &[&str] = &[
    "forge",
    "fabric",
    "quilt",
    "neoforge",
    "liteloader",
    "cauldron",
];

pub struct CurseForge {
    client: Client,
    api_url: String,
    api_key: Option<String>,
}

impl CurseForge {
    /// `api_key` is the application's CurseForge API key; `None` makes
    /// every call fail with [`ProviderError::NotConfigured`].
    pub fn new(client: Client, api_key: Option<String>) -> Self {
        Self::with_url(client, API_URL, api_key)
    }

    /// Use another API base URL (a proxy or a test server).
    pub fn with_url(client: Client, api_url: impl Into<String>, api_key: Option<String>) -> Self {
        Self {
            client,
            api_url: api_url.into(),
            api_key: api_key.filter(|k| !k.trim().is_empty()),
        }
    }

    pub fn has_api_key(&self) -> bool {
        self.api_key.is_some()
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
        let key = self.api_key.as_deref().ok_or_else(|| ProviderError::NotConfigured {
            source_name: "CurseForge",
            message: "no API key was given, and the CurseForge API answers only requests that carry one".into(),
        })?;
        let response = self
            .client
            .send_json(
                request
                    .header("Accept", "application/json")
                    .header("x-api-key", key),
            )
            .map_err(|e| ProviderError::Request {
                what: what.to_owned(),
                message: e.to_string(),
                cause: Some(Box::new(e)),
            })?;
        match response.status {
            200..=299 => {}
            404 => return Err(ProviderError::NotFound(what.to_owned())),
            401 | 403 => {
                return Err(ProviderError::Request {
                    what: what.to_owned(),
                    message: format!(
                        "HTTP {} (CurseForge refused the API key; check that it is valid)",
                        response.status
                    ),
                    cause: None,
                });
            }
            status => {
                return Err(ProviderError::Request {
                    what: what.to_owned(),
                    message: format!("HTTP {status}"),
                    cause: None,
                });
            }
        }
        serde_json::from_value(response.value).map_err(|e| ProviderError::BadResponse {
            what: what.to_owned(),
            message: e.to_string(),
        })
    }

    fn search_url(&self) -> UrlBuilder {
        self.class_search_url(MODS_CLASS_ID)
    }

    fn class_search_url(&self, class_id: u32) -> UrlBuilder {
        self.url(&["v1", "mods", "search"])
            .query("gameId", MINECRAFT_GAME_ID.to_string())
            .query("classId", class_id.to_string())
    }

    fn mod_by_id(&self, id: &str) -> Result<RawMod, ProviderError> {
        let url = self.url(&["v1", "mods", id]).build();
        let raw: Data<RawMod> = self.get(url, &format!("CurseForge mod {id}"))?;
        Ok(raw.data)
    }

    fn mod_by_slug(&self, slug: &str) -> Result<RawMod, ProviderError> {
        self.by_slug(slug, MODS_CLASS_ID)
    }

    fn by_slug(&self, slug: &str, class_id: u32) -> Result<RawMod, ProviderError> {
        let url = self.class_search_url(class_id).query("slug", slug).build();
        let what = format!("CurseForge {} {slug:?}", class_name(class_id));
        let raw: Data<Vec<RawMod>> = self.get(url, &what)?;
        raw.data
            .into_iter()
            .find(|m| m.slug.eq_ignore_ascii_case(slug))
            .ok_or(ProviderError::NotFound(what))
    }
}

impl CurseForge {
    /// The available files of a project, filtered on the server by
    /// Minecraft version and loader when given, up to [`MAX_FILES`].
    fn available_files(
        &self,
        project_id: &str,
        game_version: Option<&str>,
        loader: Option<u32>,
        what: &str,
    ) -> Result<Vec<ModVersion>, ProviderError> {
        let mut out = Vec::new();
        let mut index = 0;
        loop {
            let mut url = self.url(&["v1", "mods", project_id, "files"]);
            if let Some(game) = game_version {
                url = url.query("gameVersion", game);
            }
            if let Some(loader) = loader {
                url = url.query("modLoaderType", loader.to_string());
            }
            let url = url
                .query("index", index.to_string())
                .query("pageSize", MAX_PAGE_SIZE.to_string())
                .build();
            let raw: Paged<RawFile> =
                self.get(url, &format!("CurseForge files of {what} {project_id}"))?;
            let count = raw.data.len() as u32;
            out.extend(
                raw.data
                    .into_iter()
                    .filter(|f| f.is_available != Some(false))
                    .map(convert),
            );
            index += count;
            let total = raw.pagination.and_then(|p| p.total_count).unwrap_or(0);
            if count == 0 || u64::from(index) >= total || index >= MAX_FILES {
                break;
            }
        }
        Ok(out)
    }
}

/// CurseForge's class id for a pack kind.
pub fn pack_class_id(kind: PackKind) -> u32 {
    match kind {
        PackKind::ResourcePack => RESOURCE_PACKS_CLASS_ID,
        PackKind::Shader => SHADERS_CLASS_ID,
    }
}

impl PackProvider for CurseForge {
    fn source(&self) -> ModSource {
        ModSource::CurseForge
    }

    fn search_packs(&self, query: &PackQuery) -> Result<SearchPage, ProviderError> {
        let index = query.offset.min(MAX_RESULT_WINDOW - 1);
        let size = query
            .limit
            .clamp(1, MAX_PAGE_SIZE)
            .min(MAX_RESULT_WINDOW - index);
        let mut url = self
            .class_search_url(pack_class_id(query.kind))
            .query("searchFilter", &query.text);
        if let Some(game) = &query.game_version {
            url = url.query("gameVersion", game);
        }
        let url = url
            // 2 = popularity.
            .query("sortField", "2")
            .query("sortOrder", "desc")
            .query("index", index.to_string())
            .query("pageSize", size.to_string())
            .build();
        let raw: Paged<RawMod> = self.get(url, &format!("CurseForge {} search", query.kind))?;
        Ok(SearchPage {
            total: raw.pagination.and_then(|p| p.total_count),
            hits: raw.data.into_iter().map(project).collect(),
        })
    }

    fn pack_project(&self, kind: PackKind, id_or_slug: &str) -> Result<Project, ProviderError> {
        let class = pack_class_id(kind);
        let raw = if numeric_id(id_or_slug, kind.key()).is_ok() {
            self.mod_by_id(id_or_slug)?
        } else {
            self.by_slug(id_or_slug, class)?
        };
        if raw.class_id.is_some_and(|c| c != class) {
            return Err(ProviderError::NotFound(format!(
                "CurseForge {kind} {id_or_slug:?} (the project is not a {kind})"
            )));
        }
        Ok(project(raw))
    }

    fn pack_versions(
        &self,
        kind: PackKind,
        project_id: &str,
        game_version: Option<&str>,
    ) -> Result<Vec<ModVersion>, ProviderError> {
        numeric_id(project_id, kind.key())?;
        let files = self.available_files(project_id, game_version, None, kind.key())?;
        Ok(files
            .into_iter()
            .map(|mut v| {
                // Loader tags on CurseForge describe mods, not pack
                // formats; they say nothing about whether a pack fits.
                v.loaders.clear();
                v
            })
            .filter(|v| kind.accepts(v, game_version))
            .collect())
    }

    fn pack_version(
        &self,
        project_id: &str,
        version_id: &str,
    ) -> Result<ModVersion, ProviderError> {
        let mut v = ModProvider::version(self, project_id, version_id)?;
        v.loaders.clear();
        Ok(v)
    }
}

/// What a project of a class is called in messages.
fn class_name(class_id: u32) -> &'static str {
    match class_id {
        MODS_CLASS_ID => "mod",
        RESOURCE_PACKS_CLASS_ID => "resource pack",
        SHADERS_CLASS_ID => "shader pack",
        MODPACKS_CLASS_ID => "modpack",
        _ => "project",
    }
}

/// A CurseForge project with its class (mods, resource packs, shaders
/// and so on; see the `*_CLASS_ID` constants).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassifiedProject {
    pub project: Project,
    pub class_id: Option<u32>,
}

/// Modpacks and batch lookups, used to import modpacks.
impl CurseForge {
    /// Modpacks that match `query`, the most popular first.
    pub fn search_modpacks(&self, query: &ModpackQuery) -> Result<SearchPage, ProviderError> {
        let index = query.offset.min(MAX_RESULT_WINDOW - 1);
        let size = query
            .limit
            .clamp(1, MAX_PAGE_SIZE)
            .min(MAX_RESULT_WINDOW - index);
        let mut url = self
            .class_search_url(MODPACKS_CLASS_ID)
            .query("searchFilter", &query.text);
        if let Some(game) = &query.game_version {
            url = url.query("gameVersion", game);
            // The API takes a loader only together with a version.
            if let Some(loader) = query.loader {
                url = url.query("modLoaderType", loader_type(loader).to_string());
            }
        }
        let url = url
            // 2 = popularity.
            .query("sortField", "2")
            .query("sortOrder", "desc")
            .query("index", index.to_string())
            .query("pageSize", size.to_string())
            .build();
        let raw: Paged<RawMod> = self.get(url, "CurseForge modpack search")?;
        Ok(SearchPage {
            total: raw.pagination.and_then(|p| p.total_count),
            hits: raw.data.into_iter().map(project).collect(),
        })
    }

    /// A modpack project by id or slug.
    pub fn modpack(&self, id_or_slug: &str) -> Result<Project, ProviderError> {
        let raw = if numeric_id(id_or_slug, "modpack").is_ok() {
            self.mod_by_id(id_or_slug)?
        } else {
            self.by_slug(id_or_slug, MODPACKS_CLASS_ID)?
        };
        if raw.class_id.is_some_and(|c| c != MODPACKS_CLASS_ID) {
            return Err(ProviderError::NotFound(format!(
                "CurseForge modpack {id_or_slug:?} (the project is not a modpack)"
            )));
        }
        Ok(project(raw))
    }

    /// The files of a modpack (by project id) that can be imported, in any
    /// order: server packs and files CurseForge marks as unavailable are
    /// left out.
    pub fn modpack_files(&self, project_id: &str) -> Result<Vec<ModVersion>, ProviderError> {
        numeric_id(project_id, "modpack")?;
        let mut out = Vec::new();
        let mut index = 0;
        loop {
            let url = self
                .url(&["v1", "mods", project_id, "files"])
                .query("index", index.to_string())
                .query("pageSize", MAX_PAGE_SIZE.to_string())
                .build();
            let raw: Paged<RawFile> =
                self.get(url, &format!("CurseForge files of modpack {project_id}"))?;
            let count = raw.data.len() as u32;
            out.extend(
                raw.data
                    .into_iter()
                    .filter(|f| f.is_available != Some(false) && f.is_server_pack != Some(true))
                    .map(convert),
            );
            index += count;
            let total = raw.pagination.and_then(|p| p.total_count).unwrap_or(0);
            if count == 0 || u64::from(index) >= total || index >= MAX_FILES {
                break;
            }
        }
        Ok(out)
    }

    /// Files by id, of any project. Ids CurseForge does not know are left
    /// out. A file whose author does not allow downloads through other
    /// applications has no URL.
    pub fn files(&self, ids: &[u64]) -> Result<Vec<ModVersion>, ProviderError> {
        let mut out = Vec::new();
        for chunk in ids.chunks(BATCH) {
            let url = self.url(&["v1", "mods", "files"]).build();
            let body = serde_json::json!({ "fileIds": chunk });
            let raw: Data<Vec<RawFile>> = self.post(url, &body, "CurseForge files")?;
            out.extend(raw.data.into_iter().map(convert));
        }
        Ok(out)
    }

    /// The files CurseForge knows by their [`fingerprint`], keyed by
    /// fingerprint. Fingerprints it does not know are left out.
    pub fn files_by_fingerprint(
        &self,
        fingerprints: &[u32],
    ) -> Result<HashMap<u32, ModVersion>, ProviderError> {
        let mut out = HashMap::new();
        for chunk in fingerprints.chunks(BATCH) {
            let url = self
                .url(&["v1", "fingerprints", &MINECRAFT_GAME_ID.to_string()])
                .build();
            let body = serde_json::json!({ "fingerprints": chunk });
            let raw: Data<RawMatches> = self.post(url, &body, "CurseForge files by fingerprint")?;
            for m in raw.data.exact_matches {
                let Some(fp) = m.file.get("fileFingerprint").and_then(|v| v.as_u64()) else {
                    continue;
                };
                let Ok(fp) = u32::try_from(fp) else { continue };
                if !chunk.contains(&fp) {
                    continue;
                }
                if let Ok(file) = serde_json::from_value::<RawFile>(m.file) {
                    out.insert(fp, convert(file));
                }
            }
        }
        Ok(out)
    }

    /// The projects and files that CurseForge knows by their
    /// [`fingerprint`], by fingerprint. Those it does not know are left out.
    pub fn published_by_fingerprint(
        &self,
        fingerprints: &[u32],
    ) -> Result<HashMap<u32, (Project, ModVersion)>, ProviderError> {
        let versions = self.files_by_fingerprint(fingerprints)?;
        let ids: BTreeSet<u64> = versions
            .values()
            .filter_map(|v| v.project_id.parse().ok())
            .collect();
        let projects = self.projects(&ids.into_iter().collect::<Vec<_>>())?;
        let with_project = |(print, version): (u32, ModVersion)| {
            let mut projects = projects.iter().map(|p| &p.project);
            let project = projects.find(|p| p.id == version.project_id)?;
            Some((print, (project.clone(), version)))
        };
        Ok(versions.into_iter().filter_map(with_project).collect())
    }

    /// The long description, links and pictures of a project of any class.
    pub fn details(&self, id: &str) -> Result<ProjectDetails, ProviderError> {
        numeric_id(id, "project")?;
        let what = format!("CurseForge project {id}");
        let url = self.url(&["v1", "mods", id]).build();
        let raw: Data<RawDetails> = self.get(url, &what)?;
        let url = self.url(&["v1", "mods", id, "description"]).build();
        let description: Data<String> = self.get(url, &format!("the description of {what}"))?;
        let raw = raw.data;
        let links = raw.links;
        let links = vec![
            (LinkKind::Source, links.source_url),
            (LinkKind::Issues, links.issues_url),
            (LinkKind::Wiki, links.wiki_url),
        ];
        let (mut loaders, mut game_versions) = (Vec::new(), Vec::new());
        // The newest file of each version and loader, the newest first.
        for file in raw.latest_files_indexes {
            let loader = file.mod_loader.and_then(loader_key).map(str::to_owned);
            loaders.extend(loader.filter(|l| !loaders.contains(l)));
            if !game_versions.contains(&file.game_version) {
                game_versions.push(file.game_version);
            }
        }
        let pictures = raw.screenshots.into_iter().map(|p| (p.url, p.title));
        Ok(ProjectDetails {
            source: ModSource::CurseForge,
            id: raw.id.to_string(),
            description: Description::Html(description.data),
            links: details::links(ModSource::CurseForge, links),
            license: None,
            published: raw.date_created,
            updated: raw.date_released.or(raw.date_modified),
            categories: raw.categories.into_iter().map(|c| c.name).collect(),
            loaders,
            game_versions,
            pictures: details::pictures(pictures),
        })
    }

    /// Projects by id, with their class. Ids CurseForge does not know are
    /// left out.
    pub fn projects(&self, ids: &[u64]) -> Result<Vec<ClassifiedProject>, ProviderError> {
        let mut out = Vec::new();
        for chunk in ids.chunks(BATCH) {
            let url = self.url(&["v1", "mods"]).build();
            let body = serde_json::json!({ "modIds": chunk });
            let raw: Data<Vec<RawMod>> = self.post(url, &body, "CurseForge projects")?;
            out.extend(raw.data.into_iter().map(|m| ClassifiedProject {
                class_id: m.class_id,
                project: project(m),
            }));
        }
        Ok(out)
    }
}

impl CurseForge {
    /// What there is for the mods of which CurseForge lists the newest file
    /// for each game, in two requests for a hundred of them. `None` for the
    /// others.
    fn latest_by_index(
        &self,
        mods: &[&InstalledMod],
        target: &Target,
        shown: ShownVersions,
    ) -> Result<Vec<Option<Latest>>, ProviderError> {
        let ids: Vec<u64> = mods
            .iter()
            .filter_map(|m| m.project_id.parse().ok())
            .collect();
        let mut newest: HashMap<String, u64> = HashMap::new();
        let mut listed = Vec::new();
        for chunk in ids.chunks(BATCH) {
            let url = self.url(&["v1", "mods"]).build();
            let body = serde_json::json!({ "modIds": chunk });
            let raw: Data<Vec<RawMod>> = self.post(url, &body, "CurseForge projects")?;
            for m in raw.data {
                if m.latest_files_indexes.is_empty() {
                    continue;
                }
                let id = m.id.to_string();
                let shows = |f: &&RawIndex| {
                    let fits = f.game_version == target.game_version
                        && f.mod_loader == Some(loader_type(target.loader));
                    channel(f.release_type) <= shown.channel && (shown.unfit || fits)
                };
                // A later file has a higher number. See also
                // `ShownVersions::newest`.
                let runs =
                    |f: &RawIndex| f.mod_loader.is_none_or(|l| l == loader_type(target.loader));
                let files = m.latest_files_indexes.iter().filter(shows);
                if let Some((_, file)) = files.map(|f| (runs(f), f.file_id)).max() {
                    newest.insert(id.clone(), file);
                }
                listed.push(id);
            }
        }
        let installed = mods.iter().filter_map(|m| m.version_id.parse().ok());
        let mut wanted: Vec<u64> = newest.values().copied().chain(installed).collect();
        wanted.sort_unstable();
        wanted.dedup();
        let files = self.files(&wanted)?.into_iter();
        let files: HashMap<String, ModVersion> = files.map(|v| (v.id.clone(), v)).collect();
        let one = |m: &&InstalledMod| {
            if !listed.contains(&m.project_id) {
                return None;
            }
            let newest = match newest.get(&m.project_id) {
                Some(id) => Some(files.get(&id.to_string())?.clone()),
                None => None,
            };
            Some(Latest {
                newest: newest.filter(|v| shown.shows(v, target)),
                installed: files.get(&m.version_id).map(|v| v.published.clone()),
            })
        };
        Ok(mods.iter().map(one).collect())
    }
}

fn channel(release_type: u32) -> Channel {
    match release_type {
        2 => Channel::Beta,
        3 => Channel::Alpha,
        _ => Channel::Release,
    }
}

/// CurseForge's fingerprint of a file, by which it finds files it knows:
/// 32-bit MurmurHash2 with seed 1 over the file's bytes with every tab,
/// line feed, carriage return and space left out.
pub fn fingerprint(bytes: &[u8]) -> u32 {
    let data: Vec<u8> = bytes
        .iter()
        .copied()
        .filter(|b| !matches!(b, 9 | 10 | 13 | 32))
        .collect();
    murmur2(&data, 1)
}

/// MurmurHash2, 32-bit, as published by Austin Appleby.
fn murmur2(data: &[u8], seed: u32) -> u32 {
    const M: u32 = 0x5bd1_e995;
    const R: u32 = 24;
    let mut h = seed ^ (data.len() as u32);
    let mut chunks = data.chunks_exact(4);
    for c in &mut chunks {
        let mut k = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        k = k.wrapping_mul(M);
        k ^= k >> R;
        k = k.wrapping_mul(M);
        h = h.wrapping_mul(M);
        h ^= k;
    }
    let rest = chunks.remainder();
    if !rest.is_empty() {
        if rest.len() >= 3 {
            h ^= u32::from(rest[2]) << 16;
        }
        if rest.len() >= 2 {
            h ^= u32::from(rest[1]) << 8;
        }
        h ^= u32::from(rest[0]);
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^= h >> 15;
    h
}

fn project(raw: RawMod) -> Project {
    Project {
        source: ModSource::CurseForge,
        id: raw.id.to_string(),
        slug: Some(raw.slug),
        title: raw.name,
        summary: raw.summary,
        author: raw.authors.into_iter().next().map(|a| a.name),
        downloads: raw.download_count.max(0.0) as u64,
        page_url: raw.links.and_then(|l| l.website_url),
        // The thumbnail is the small version of the logo, enough for a
        // list; the full logo can be a large picture.
        icon_url: raw
            .logo
            .and_then(|l| l.thumbnail_url.or(l.url))
            .filter(|u| !u.trim().is_empty()),
        server: None,
    }
}

fn convert(raw: RawFile) -> ModVersion {
    let mut loaders = Vec::new();
    let mut game_versions = Vec::new();
    for v in &raw.game_versions {
        let lower = v.to_ascii_lowercase();
        if LOADER_NAMES.contains(&lower.as_str()) {
            loaders.push(lower);
        } else if v.starts_with(|c: char| c.is_ascii_digit()) {
            game_versions.push(v.clone());
        }
    }
    let dependencies = raw
        .dependencies
        .iter()
        .filter_map(|d| {
            let kind = match d.relation_type {
                1 => DependencyKind::Embedded,
                2 => DependencyKind::Optional,
                3 => DependencyKind::Required,
                5 => DependencyKind::Incompatible,
                _ => return None,
            };
            Some(Dependency {
                project_id: d.mod_id.to_string(),
                version_id: None,
                kind,
            })
        })
        .collect();
    ModVersion {
        source: ModSource::CurseForge,
        project_id: raw.mod_id.to_string(),
        id: raw.id.to_string(),
        name: raw.display_name.clone(),
        version_number: raw.display_name,
        channel: channel(raw.release_type),
        game_versions,
        loaders,
        published: raw.file_date,
        file: ModFile {
            sha1: raw
                .hashes
                .iter()
                .find(|h| h.algo == 1)
                .map(|h| h.value.to_ascii_lowercase()),
            file_name: raw.file_name,
            url: raw.download_url.filter(|u| !u.is_empty()),
            size: raw.file_length,
        },
        dependencies,
    }
}

fn numeric_id(id: &str, what: &str) -> Result<(), ProviderError> {
    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
        Ok(())
    } else {
        Err(ProviderError::NotFound(format!("CurseForge {what} {id:?}")))
    }
}

impl ModProvider for CurseForge {
    fn source(&self) -> ModSource {
        ModSource::CurseForge
    }

    fn search(&self, query: &SearchQuery) -> Result<SearchPage, ProviderError> {
        let index = query.offset.min(MAX_RESULT_WINDOW - 1);
        let size = query
            .limit
            .clamp(1, MAX_PAGE_SIZE)
            .min(MAX_RESULT_WINDOW - index);
        let mut url = self.search_url().query("searchFilter", &query.text);
        if !query.unfit {
            let loader = loader_type(query.target.loader).to_string();
            url = url
                .query("gameVersion", &query.target.game_version)
                .query("modLoaderType", loader);
        }
        let url = url
            // 2 = popularity.
            .query("sortField", "2")
            .query("sortOrder", "desc")
            .query("index", index.to_string())
            .query("pageSize", size.to_string())
            .build();
        let raw: Paged<RawMod> = self.get(url, "CurseForge search")?;
        Ok(SearchPage {
            total: raw.pagination.and_then(|p| p.total_count),
            hits: raw.data.into_iter().map(project).collect(),
        })
    }

    fn project(&self, id_or_slug: &str) -> Result<Project, ProviderError> {
        let raw = if numeric_id(id_or_slug, "mod").is_ok() {
            self.mod_by_id(id_or_slug)?
        } else {
            self.mod_by_slug(id_or_slug)?
        };
        if raw.class_id.is_some_and(|c| c != MODS_CLASS_ID) {
            return Err(ProviderError::NotFound(format!(
                "CurseForge mod {id_or_slug:?} (the project is not a mod)"
            )));
        }
        Ok(project(raw))
    }

    fn versions(
        &self,
        project_id: &str,
        target: &Target,
    ) -> Result<Vec<ModVersion>, ProviderError> {
        numeric_id(project_id, "mod")?;
        let files = self.available_files(
            project_id,
            Some(&target.game_version),
            Some(loader_type(target.loader)),
            "mod",
        )?;
        Ok(files.into_iter().filter(|v| v.supports(target)).collect())
    }

    fn all_versions(&self, project_id: &str) -> Result<Vec<ModVersion>, ProviderError> {
        numeric_id(project_id, "mod")?;
        self.available_files(project_id, None, None, "mod")
    }

    fn latest(
        &self,
        mods: &[&InstalledMod],
        target: &Target,
        shown: ShownVersions,
    ) -> Result<Vec<Latest>, ProviderError> {
        let found = self.latest_by_index(mods, target, shown)?;
        let each = mods.iter().zip(found);
        each.map(|(m, found)| match found {
            Some(latest) => Ok(latest),
            None => latest_of(self, m, target, shown),
        })
        .collect()
    }

    fn version(&self, project_id: &str, version_id: &str) -> Result<ModVersion, ProviderError> {
        numeric_id(project_id, "mod")?;
        numeric_id(version_id, "file")?;
        let url = self
            .url(&["v1", "mods", project_id, "files", version_id])
            .build();
        let raw: Data<RawFile> = self.get(
            url,
            &format!("CurseForge file {version_id} of mod {project_id}"),
        )?;
        Ok(convert(raw.data))
    }

    fn published(
        &self,
        files: &[&Path],
    ) -> Result<Vec<Option<(Project, ModVersion)>>, ProviderError> {
        let print = |f: &&Path| Some(fingerprint(&fs::read(f).ok()?));
        let prints: Vec<Option<u32>> = files.iter().map(print).collect();
        let known: Vec<u32> = prints.iter().flatten().copied().collect();
        let found = self.published_by_fingerprint(&known)?;
        let of = |print: Option<u32>| found.get(&print?).cloned();
        Ok(prints.into_iter().map(of).collect())
    }
}

#[derive(Deserialize)]
struct Data<T> {
    data: T,
}

#[derive(Deserialize)]
struct Paged<T> {
    data: Vec<T>,
    #[serde(default)]
    pagination: Option<Pagination>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    #[serde(default)]
    total_count: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMod {
    id: u64,
    #[serde(default)]
    class_id: Option<u32>,
    name: String,
    slug: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    download_count: f64,
    #[serde(default)]
    authors: Vec<RawAuthor>,
    #[serde(default)]
    links: Option<RawLinks>,
    #[serde(default)]
    logo: Option<RawLogo>,
    #[serde(default)]
    latest_files_indexes: Vec<RawIndex>,
}

/// The newest file for a Minecraft version, a loader and a release type.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIndex {
    file_id: u64,
    #[serde(default)]
    game_version: String,
    #[serde(default)]
    release_type: u32,
    #[serde(default)]
    mod_loader: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDetails {
    id: u64,
    #[serde(default, deserialize_with = "details::or_default")]
    links: RawDetailsLinks,
    #[serde(default, deserialize_with = "details::or_default")]
    categories: Vec<RawCategory>,
    #[serde(default, deserialize_with = "details::or_default")]
    screenshots: Vec<RawScreenshot>,
    #[serde(default, deserialize_with = "details::or_default")]
    latest_files_indexes: Vec<RawFileIndex>,
    #[serde(default)]
    date_created: Option<String>,
    #[serde(default)]
    date_modified: Option<String>,
    #[serde(default)]
    date_released: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawDetailsLinks {
    #[serde(default)]
    wiki_url: Option<String>,
    #[serde(default)]
    issues_url: Option<String>,
    #[serde(default)]
    source_url: Option<String>,
}

#[derive(Deserialize)]
struct RawCategory {
    name: String,
}

#[derive(Deserialize)]
struct RawScreenshot {
    #[serde(default)]
    title: Option<String>,
    #[serde(default, deserialize_with = "details::or_default")]
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFileIndex {
    game_version: String,
    #[serde(default)]
    mod_loader: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLogo {
    #[serde(default)]
    thumbnail_url: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct RawAuthor {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLinks {
    #[serde(default)]
    website_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFile {
    id: u64,
    mod_id: u64,
    #[serde(default)]
    is_available: Option<bool>,
    #[serde(default)]
    is_server_pack: Option<bool>,
    display_name: String,
    file_name: String,
    #[serde(default)]
    release_type: u32,
    #[serde(default)]
    file_date: String,
    #[serde(default)]
    file_length: Option<u64>,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default)]
    hashes: Vec<RawHash>,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    dependencies: Vec<RawDependency>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMatches {
    #[serde(default)]
    exact_matches: Vec<RawMatch>,
}

#[derive(Deserialize)]
struct RawMatch {
    file: serde_json::Value,
}

#[derive(Deserialize)]
struct RawHash {
    value: String,
    algo: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDependency {
    mod_id: u64,
    relation_type: u32,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_mods::model::{ModLoader, pick_version};
    use ferrite_net::memory::MemoryTransport;
    use serde_json::json;

    use super::*;

    const API: &str = "https://cf.test";

    fn provider(key: Option<&str>) -> (Arc<MemoryTransport>, CurseForge) {
        let t = Arc::new(MemoryTransport::new());
        let c = CurseForge::with_url(Client::new(t.clone()), API, key.map(str::to_owned));
        (t, c)
    }

    fn mod_json(id: u64, slug: &str) -> serde_json::Value {
        json!({"id": id, "gameId": 432, "classId": 6, "name": format!("Mod {slug}"), "slug": slug,
            "summary": "s", "downloadCount": 1234.0, "authors": [{"id": 1, "name": "alice", "url": "u"}],
            "links": {"websiteUrl": format!("https://www.curseforge.com/minecraft/mc-mods/{slug}")},
            "logo": {"id": 5, "url": format!("https://media/{slug}.png"),
                "thumbnailUrl": format!("https://media/{slug}-thumb.png")},
            "allowModDistribution": true})
    }

    fn file_json(id: u64, release: u32, date: &str, url: Option<&str>) -> serde_json::Value {
        json!({"id": id, "gameId": 432, "modId": 10, "isAvailable": true,
            "displayName": format!("Mod {id}"), "fileName": format!("mod-{id}.jar"),
            "releaseType": release, "fileStatus": 4,
            "hashes": [{"value": "D41D8CD9", "algo": 2}, {"value": "ABC123", "algo": 1}],
            "fileDate": date, "fileLength": 42, "downloadUrl": url,
            "gameVersions": ["1.21.1", "Fabric", "Client", "Java 21"],
            "dependencies": [{"modId": 20, "relationType": 3}, {"modId": 21, "relationType": 2},
                {"modId": 22, "relationType": 6}, {"modId": 23, "relationType": 5}]})
    }

    #[test]
    fn fingerprints_skip_whitespace() {
        // Seed 1, no data: only the final mix runs.
        assert_eq!(fingerprint(b""), 1_540_447_798);
        assert_eq!(fingerprint(b" \t\r\n"), fingerprint(b""));
        assert_eq!(fingerprint(b"a b\nc d"), fingerprint(b"abcd"));
        assert_ne!(fingerprint(b"abcd"), fingerprint(b"abce"));
        // Tails of one to three bytes count.
        assert_ne!(fingerprint(b"abcde"), fingerprint(b"abcd"));
        assert_ne!(fingerprint(b"abcdef"), fingerprint(b"abcde"));
    }

    #[test]
    fn files_by_fingerprint() {
        let (t, c) = provider(Some("k"));
        let mut file = file_json(7, 1, "d", Some("https://edge/mod-7.jar"));
        file["fileFingerprint"] = json!(123_456_789u32);
        let mut other = file_json(8, 1, "d", None);
        other["fileFingerprint"] = json!(5u32);
        t.route(
            &format!("{API}/v1/fingerprints/432"),
            200,
            json!({"data": {"isCacheBuilt": true, "exactMatches": [
                {"id": 10, "file": file, "latestFiles": []},
                {"id": 10, "file": other, "latestFiles": []}],
                "exactFingerprints": [123_456_789u32, 5], "partialMatches": [],
                "installedFingerprints": [], "unmatchedFingerprints": [9]}})
            .to_string(),
        );
        let found = c.files_by_fingerprint(&[123_456_789, 9]).unwrap();
        assert_eq!(found.len(), 1, "only fingerprints that were asked for");
        assert_eq!(found[&123_456_789].id, "7");
        assert_eq!(found[&123_456_789].project_id, "10");
        let requests = t.requests();
        let Body::Json(b) = &requests[0].body else {
            panic!("JSON body expected")
        };
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(b).unwrap(),
            json!({"fingerprints": [123_456_789u32, 9]})
        );
    }

    #[test]
    fn knows_a_file_by_its_contents() {
        let (t, c) = provider(Some("k"));
        let dir = tempfile::tempdir().unwrap();
        let (jar, other) = (dir.path().join("a.jar"), dir.path().join("b.jar"));
        fs::write(&jar, "jar").unwrap();
        fs::write(&other, "other").unwrap();
        let mut file = file_json(7, 1, "d", None);
        file["fileFingerprint"] = json!(fingerprint(b"jar"));
        let matches = json!({"data": {"exactMatches": [{"id": 10, "file": file}]}});
        let url = format!("{API}/v1/fingerprints/432");
        t.route(&url, 200, matches.to_string());
        let projects = json!({"data": [mod_json(10, "ten")]}).to_string();
        t.route(&format!("{API}/v1/mods"), 200, projects);
        let found = c.published(&[&other, &jar]).unwrap();
        assert!(found[0].is_none());
        let (project, version) = found[1].as_ref().unwrap();
        assert_eq!((&*project.id, &*version.id), ("10", "7"));
        assert_eq!(
            version.file.url, None,
            "its author wants no other downloads"
        );
    }

    #[test]
    fn needs_an_api_key() {
        let (t, c) = provider(Some("  "));
        assert!(!c.has_api_key());
        let err = c.project("10").unwrap_err();
        assert!(matches!(err, ProviderError::NotConfigured { .. }), "{err}");
        assert!(t.requests().is_empty(), "nothing is sent without a key");
    }

    #[test]
    fn details_of_a_project() {
        let (t, c) = provider(Some("secret"));
        let project = json!({"data": {
            "id": 10, "name": "JEI", "slug": "jei",
            "links": {"websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/jei",
                "wikiUrl": "", "issuesUrl": "https://github.com/a/jei/issues", "sourceUrl": null},
            "categories": [{"id": 1, "name": "API and Library"}],
            "screenshots": [{"id": 1, "title": "Items", "description": "",
                "thumbnailUrl": "https://media.forgecdn.net/t.png",
                "url": "https://media.forgecdn.net/s.png"}],
            "latestFilesIndexes": [
                {"gameVersion": "1.21.1", "fileId": 3, "filename": "a.jar", "modLoader": 6},
                {"gameVersion": "1.21.1", "fileId": 2, "filename": "b.jar", "modLoader": 4},
                {"gameVersion": "1.20.1", "fileId": 1, "filename": "c.jar", "modLoader": null}],
            "dateCreated": "2015-11-23T22:56:59Z", "dateModified": "2026-12-20T00:00:00Z",
            "dateReleased": "2026-12-19T00:00:00Z"
        }});
        t.route(&format!("{API}/v1/mods/10"), 200, project.to_string());
        let html = json!({"data": "<p>Shows <b>recipes</b></p>"}).to_string();
        t.route(&format!("{API}/v1/mods/10/description"), 200, html);
        let d = c.details("10").unwrap();
        assert_eq!(
            d.description,
            Description::Html("<p>Shows <b>recipes</b></p>".into())
        );
        assert_eq!(d.links.len(), 1);
        assert_eq!(d.links[0].kind, LinkKind::Issues);
        assert_eq!(d.categories, ["API and Library"]);
        assert_eq!(d.loaders, ["neoforge", "fabric"]);
        assert_eq!(d.game_versions, ["1.21.1", "1.20.1"]);
        assert_eq!(d.updated.as_deref(), Some("2026-12-19T00:00:00Z"));
        assert_eq!(d.pictures[0].title.as_deref(), Some("Items"));
        assert!(t.requests().iter().all(|r| {
            let key = r.headers.iter().find(|(name, _)| name == "x-api-key");
            key.is_some_and(|(_, value)| value == "secret")
        }));

        // An empty project: every list is missing or null.
        let bare = json!({"data": {"id": 11, "links": null, "screenshots": null}});
        t.route(&format!("{API}/v1/mods/11"), 200, bare.to_string());
        let none = json!({"data": ""}).to_string();
        t.route(&format!("{API}/v1/mods/11/description"), 200, none);
        assert!(c.details("11").unwrap().description.is_empty());

        assert!(matches!(c.details("../1"), Err(ProviderError::NotFound(_))));
        let (_, c) = provider(None);
        assert!(matches!(
            c.details("10"),
            Err(ProviderError::NotConfigured { .. })
        ));
    }

    #[test]
    fn searches_modpacks() {
        let (t, c) = provider(Some("secret"));
        let url = |filter: &str| {
            format!(
                "{API}/v1/mods/search?gameId=432&classId=4471&searchFilter=all%20mods{filter}\
                 &sortField=2&sortOrder=desc&index=0&pageSize=20"
            )
        };
        let found = json!({"data": [mod_json(10, "atm")], "pagination": {"index": 0,
            "pageSize": 20, "resultCount": 1, "totalCount": 1}});
        t.route(&url(""), 200, found.to_string());
        let mut q = ModpackQuery::new("all mods");
        // Without a version there is no filtering by loader.
        q.loader = Some(ModLoader::NeoForge);
        assert_eq!(c.search_modpacks(&q).unwrap().hits[0].id, "10");

        let none = json!({"data": []});
        let filtered = url("&gameVersion=1.21.1&modLoaderType=6");
        t.route(&filtered, 200, none.to_string());
        q.game_version = Some("1.21.1".into());
        assert!(c.search_modpacks(&q).unwrap().hits.is_empty());
    }

    #[test]
    fn search_sends_key_and_filters() {
        let (t, c) = provider(Some("secret"));
        let url = format!(
            "{API}/v1/mods/search?gameId=432&classId=6&searchFilter=jei%20mod&gameVersion=1.21.1\
             &modLoaderType=6&sortField=2&sortOrder=desc&index=9990&pageSize=10"
        );
        t.route(
            &url,
            200,
            json!({"data": [mod_json(10, "jei")], "pagination": {"index": 0, "pageSize": 10,
                "resultCount": 1, "totalCount": 77}})
            .to_string(),
        );
        let mut q = SearchQuery::new("jei mod", Target::new("1.21.1", ModLoader::NeoForge));
        q.limit = 50;
        q.offset = 9990;
        let page = c.search(&q).unwrap();
        assert_eq!(page.total, Some(77));
        assert_eq!(page.hits[0].id, "10");
        assert_eq!(page.hits[0].downloads, 1234);
        assert_eq!(page.hits[0].author.as_deref(), Some("alice"));
        assert_eq!(
            page.hits[0].icon_url.as_deref(),
            Some("https://media/jei-thumb.png"),
            "the thumbnail, not the full logo"
        );
        let req = &t.requests()[0];
        assert!(req.headers.contains(&("x-api-key".into(), "secret".into())));
    }

    #[test]
    fn packs_by_class() {
        let (t, c) = provider(Some("k"));
        let url = format!(
            "{API}/v1/mods/search?gameId=432&classId=6552&searchFilter=bsl&gameVersion=1.21.1\
             &sortField=2&sortOrder=desc&index=0&pageSize=20"
        );
        let mut shader = mod_json(30, "bsl");
        shader["classId"] = json!(6552);
        t.route(
            &url,
            200,
            json!({"data": [shader.clone()], "pagination": {"totalCount": 1}}).to_string(),
        );
        let q = PackQuery::new(PackKind::Shader, "bsl", Some("1.21.1".into()));
        assert_eq!(c.search_packs(&q).unwrap().hits[0].id, "30");

        t.route(
            &format!("{API}/v1/mods/30"),
            200,
            json!({ "data": shader }).to_string(),
        );
        assert_eq!(c.pack_project(PackKind::Shader, "30").unwrap().id, "30");
        assert!(matches!(
            c.pack_project(PackKind::ResourcePack, "30"),
            Err(ProviderError::NotFound(_))
        ));

        let files = format!("{API}/v1/mods/30/files?index=0&pageSize=50");
        let mut f = file_json(5, 1, "2024-01-01", Some("https://edge/bsl.zip"));
        f["modId"] = json!(30);
        f["fileName"] = json!("BSL_v10.zip");
        let mut old = file_json(6, 1, "2023-01-01", None);
        old["gameVersions"] = json!(["1.20.1"]);
        t.route(
            &files,
            200,
            json!({"data": [f, old], "pagination": {"totalCount": 2}}).to_string(),
        );
        let any = c.pack_versions(PackKind::Shader, "30", None).unwrap();
        assert_eq!(any.len(), 2);
        assert!(any[0].loaders.is_empty(), "mod loader tags are dropped");
        let files_121 = format!("{API}/v1/mods/30/files?gameVersion=1.21.1&index=0&pageSize=50");
        t.route(
            &files_121,
            200,
            json!({"data": [file_json(5, 1, "2024-01-01", None), {
                "id": 6, "modId": 30, "displayName": "x", "fileName": "x.zip",
                "gameVersions": ["1.20.1"]}], "pagination": {"totalCount": 2}})
            .to_string(),
        );
        let fit = c
            .pack_versions(PackKind::Shader, "30", Some("1.21.1"))
            .unwrap();
        assert_eq!(fit.len(), 1, "a file without the version is left out");
    }

    #[test]
    fn asks_for_the_newest_files_of_many_mods_at_once() {
        let (t, c) = provider(Some("k"));
        let index = |file: u64, game: &str, release: u32, loader: Option<u32>| {
            json!({"fileId": file, "gameVersion": game, "releaseType": release,
                "modLoader": loader, "filename": "x.jar"})
        };
        let mut listed = mod_json(10, "jei");
        listed["latestFilesIndexes"] = json!([
            index(14, "1.21.4", 1, Some(4)),
            index(13, "1.21.1", 2, Some(4)),
            index(12, "1.21.1", 1, Some(4)),
            index(15, "1.21.1", 1, Some(6)),
        ]);
        let mods = json!({"data": [listed, mod_json(30, "plain")]});
        t.route(&format!("{API}/v1/mods"), 200, mods.to_string());
        let file = |id: u64, release: u32, game: &str, date: &str| {
            let mut f = file_json(id, release, date, Some("https://edge/x.jar"));
            f["gameVersions"] = json!([game, "Fabric"]);
            f
        };
        let files = json!({"data": [file(11, 1, "1.21.1", "2024-01"), file(12, 1, "1.21.1", "2024-02"),
            file(13, 2, "1.21.1", "2024-03"), file(14, 1, "1.21.4", "2024-04")]});
        t.route(&format!("{API}/v1/mods/files"), 200, files.to_string());
        // The other one says nothing about its newest files.
        let url = format!(
            "{API}/v1/mods/30/files?gameVersion=1.21.1&modLoaderType=4&index=0&pageSize=50"
        );
        let own =
            json!({"data": [file(31, 1, "1.21.1", "2024-01")], "pagination": {"totalCount": 1}});
        t.route(&url, 200, own.to_string());
        let installed = |project: &str, version: &str| -> InstalledMod {
            let m = json!({"source": "curseforge", "project_id": project, "title": project,
                "version_id": version, "version_number": version, "channel": "release",
                "file_name": format!("{project}.jar"), "explicit": true,
                "target": {"game_version": "1.21.1", "loader": "fabric"}});
            serde_json::from_value(m).unwrap()
        };
        let mods = [installed("10", "11"), installed("30", "31")];
        let mods: Vec<&InstalledMod> = mods.iter().collect();
        let target = Target::new("1.21.1", ModLoader::Fabric);
        let newest = |mods: &[&InstalledMod], channel, unfit| {
            let shown = ShownVersions { channel, unfit };
            let latest = c.latest(mods, &target, shown).unwrap();
            let of = |l: Latest| (l.newest.unwrap().id, l.installed.unwrap());
            latest.into_iter().map(of).collect::<Vec<_>>()
        };
        let is = |id: &str| (id.to_owned(), "2024-01".to_owned());
        assert_eq!(newest(&mods, Channel::Release, false), [is("12"), is("31")]);
        assert_eq!(t.requests().len(), 3);
        assert_eq!(newest(&mods[..1], Channel::Beta, false), [is("13")]);
        // The highest number of all is one that CurseForge did not send.
        let url = format!("{API}/v1/mods/10/files?index=0&pageSize=50");
        t.route(&url, 200, files.to_string());
        assert_eq!(newest(&mods[..1], Channel::Release, true), [is("14")]);
    }

    #[test]
    fn lists_files_across_pages() {
        let (t, c) = provider(Some("k"));
        let page = |index: u32| {
            format!(
                "{API}/v1/mods/10/files?gameVersion=1.21.1&modLoaderType=4&index={index}&pageSize=50"
            )
        };
        let mut unavailable = file_json(3, 1, "2024-09-01T00:00:00Z", Some("https://edge/3.jar"));
        unavailable["isAvailable"] = json!(false);
        t.route(
            &page(0),
            200,
            json!({"data": [file_json(1, 1, "2024-01-01T00:00:00Z", Some("https://edge/1.jar"))],
                "pagination": {"totalCount": 3}})
            .to_string(),
        );
        t.route(
            &page(1),
            200,
            json!({"data": [file_json(2, 2, "2024-02-01T00:00:00Z", None), unavailable],
                "pagination": {"totalCount": 3}})
            .to_string(),
        );
        let target = Target::new("1.21.1", ModLoader::Fabric);
        let versions = c.versions("10", &target).unwrap();
        assert_eq!(versions.len(), 2);
        let release = pick_version(&versions, &target, Channel::Release).unwrap();
        assert_eq!(release.id, "1");
        assert_eq!(release.file.sha1.as_deref(), Some("abc123"));
        assert_eq!(release.file.url.as_deref(), Some("https://edge/1.jar"));
        assert_eq!(release.game_versions, ["1.21.1"]);
        assert_eq!(release.loaders, ["fabric"]);
        assert_eq!(
            release.dependencies,
            vec![
                Dependency {
                    project_id: "20".into(),
                    version_id: None,
                    kind: DependencyKind::Required
                },
                Dependency {
                    project_id: "21".into(),
                    version_id: None,
                    kind: DependencyKind::Optional
                },
                Dependency {
                    project_id: "23".into(),
                    version_id: None,
                    kind: DependencyKind::Incompatible
                },
            ]
        );
        let beta = pick_version(&versions, &target, Channel::Beta).unwrap();
        assert_eq!(beta.id, "2");
        assert_eq!(
            beta.file.url, None,
            "no download URL when distribution is not allowed"
        );
    }

    #[test]
    fn project_by_slug_and_class_check() {
        let (t, c) = provider(Some("k"));
        t.route(
            &format!("{API}/v1/mods/search?gameId=432&classId=6&slug=jei"),
            200,
            json!({"data": [mod_json(10, "jei")]}).to_string(),
        );
        let mut pack = mod_json(11, "pack");
        pack["classId"] = json!(4471);
        t.route(
            &format!("{API}/v1/mods/11"),
            200,
            json!({"data": pack}).to_string(),
        );
        t.route(&format!("{API}/v1/mods/12"), 403, "forbidden");
        assert_eq!(c.project("jei").unwrap().id, "10");
        assert!(matches!(c.project("11"), Err(ProviderError::NotFound(_))));
        assert!(matches!(
            c.project("nothing"),
            Err(ProviderError::NotFound(_))
        ));
        let err = c.project("12").unwrap_err().to_string();
        assert!(err.contains("refused the API key"), "{err}");
        assert!(matches!(
            c.versions("../x", &Target::new("1", ModLoader::Fabric)),
            Err(ProviderError::NotFound(_))
        ));
    }

    #[test]
    fn single_file() {
        let (t, c) = provider(Some("k"));
        t.route(
            &format!("{API}/v1/mods/10/files/1"),
            200,
            json!({"data": file_json(1, 3, "d", Some("https://edge/1.jar"))}).to_string(),
        );
        let v = c.version("10", "1").unwrap();
        assert_eq!(v.channel, Channel::Alpha);
        assert_eq!(v.project_id, "10");
    }

    #[test]
    fn modpacks_and_their_files() {
        let (t, c) = provider(Some("k"));
        let mut pack = mod_json(11, "pack");
        pack["classId"] = json!(4471);
        t.route(
            &format!("{API}/v1/mods/search?gameId=432&classId=4471&slug=pack"),
            200,
            json!({"data": [pack.clone()]}).to_string(),
        );
        t.route(
            &format!("{API}/v1/mods/10"),
            200,
            json!({"data": mod_json(10, "jei")}).to_string(),
        );
        assert_eq!(c.modpack("pack").unwrap().id, "11");
        assert!(matches!(c.modpack("10"), Err(ProviderError::NotFound(_))));
        let mut server = file_json(2, 1, "2024-02-01T00:00:00Z", Some("https://edge/2.zip"));
        server["isServerPack"] = json!(true);
        t.route(
            &format!("{API}/v1/mods/11/files?index=0&pageSize=50"),
            200,
            json!({"data": [file_json(1, 1, "2024-01-01T00:00:00Z", Some("https://edge/1.zip")), server],
                "pagination": {"totalCount": 2}})
            .to_string(),
        );
        let files = c.modpack_files("11").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].id, "1");
    }

    #[test]
    fn batch_lookups() {
        let (t, c) = provider(Some("k"));
        t.route(
            &format!("{API}/v1/mods/files"),
            200,
            json!({"data": [file_json(1, 1, "d", None)]}).to_string(),
        );
        let mut shader = mod_json(20, "shader");
        shader["classId"] = json!(6552);
        t.route(
            &format!("{API}/v1/mods"),
            200,
            json!({"data": [mod_json(10, "jei"), shader]}).to_string(),
        );
        let files = c.files(&[1, 9]).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].file.url, None);
        let projects = c.projects(&[10, 20]).unwrap();
        assert_eq!(projects[0].class_id, Some(MODS_CLASS_ID));
        assert_eq!(projects[1].class_id, Some(SHADERS_CLASS_ID));
        let requests = t.requests();
        let body = |i: usize| match &requests[i].body {
            Body::Json(b) => serde_json::from_slice::<serde_json::Value>(b).unwrap(),
            _ => panic!("JSON body expected"),
        };
        assert_eq!(body(0), json!({"fileIds": [1, 9]}));
        assert_eq!(body(1), json!({"modIds": [10, 20]}));
        assert!(
            requests
                .iter()
                .all(|r| r.headers.contains(&("x-api-key".into(), "k".into())))
        );
    }
}
