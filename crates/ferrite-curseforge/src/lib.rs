//! CurseForge as a [`ModProvider`], through the CurseForge Core API
//! (<https://docs.curseforge.com/rest-api/>).
//!
//! Every request needs an API key in the `x-api-key` header. Keys are
//! issued to an application by CurseForge; this crate never ships one, it
//! takes the key from its caller. Without a key every call fails with
//! [`ProviderError::NotConfigured`].
//!
//! Mod authors can forbid downloads through third-party applications.
//! The API then gives a file no download URL, and this crate reports the
//! file with `url: None` rather than guessing a CDN address.

use ferrite_mod::{
    Channel, Dependency, DependencyKind, ModFile, ModProvider, ModSource, ModVersion, Project,
    ProviderError, SearchPage, SearchQuery, Target,
};
use ferrite_net::{Body, Client, Request};
use ferrite_url::UrlBuilder;
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// Core API base URL.
pub const API_URL: &str = "https://api.curseforge.com";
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
fn loader_type(loader: ferrite_mod::ModLoader) -> u32 {
    match loader {
        ferrite_mod::ModLoader::Fabric => 4,
        ferrite_mod::ModLoader::NeoForge => 6,
    }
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
        let raw: Data<Vec<RawMod>> = self.get(url, &format!("CurseForge mod {slug:?}"))?;
        raw.data
            .into_iter()
            .find(|m| m.slug.eq_ignore_ascii_case(slug))
            .ok_or_else(|| ProviderError::NotFound(format!("CurseForge mod {slug:?}")))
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
        channel: match raw.release_type {
            2 => Channel::Beta,
            3 => Channel::Alpha,
            _ => Channel::Release,
        },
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
        let url = self
            .search_url()
            .query("searchFilter", &query.text)
            .query("gameVersion", &query.target.game_version)
            .query(
                "modLoaderType",
                loader_type(query.target.loader).to_string(),
            )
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
        let mut out = Vec::new();
        let mut index = 0;
        loop {
            let url = self
                .url(&["v1", "mods", project_id, "files"])
                .query("gameVersion", &target.game_version)
                .query("modLoaderType", loader_type(target.loader).to_string())
                .query("index", index.to_string())
                .query("pageSize", MAX_PAGE_SIZE.to_string())
                .build();
            let raw: Paged<RawFile> =
                self.get(url, &format!("CurseForge files of mod {project_id}"))?;
            let count = raw.data.len() as u32;
            out.extend(
                raw.data
                    .into_iter()
                    .filter(|f| f.is_available != Some(false))
                    .map(convert)
                    .filter(|v| v.supports(target)),
            );
            index += count;
            let total = raw.pagination.and_then(|p| p.total_count).unwrap_or(0);
            if count == 0 || u64::from(index) >= total || index >= MAX_FILES {
                break;
            }
        }
        Ok(out)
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

    use ferrite_mod::{ModLoader, pick_version};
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
    fn needs_an_api_key() {
        let (t, c) = provider(Some("  "));
        assert!(!c.has_api_key());
        let err = c.project("10").unwrap_err();
        assert!(matches!(err, ProviderError::NotConfigured { .. }), "{err}");
        assert!(t.requests().is_empty(), "nothing is sent without a key");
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
        let req = &t.requests()[0];
        assert!(req.headers.contains(&("x-api-key".into(), "secret".into())));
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
