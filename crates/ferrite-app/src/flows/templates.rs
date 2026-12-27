//! Profile templates: making one from a profile, and making a profile
//! from one for a Minecraft version.
//!
//! A profile is made from a template in two steps, so a front end can
//! show what fits before anything is written:
//!
//! 1. [`plan`] checks the Minecraft and loader versions and, for every
//!    mod and pack of the template, picks the newest version that fits
//!    the chosen Minecraft version ([`Fit`]). The mods that fit are
//!    planned together with the mods they require, as when mods are added
//!    by hand; the packs that fit are planned as one pack plan.
//! 2. [`create`] saves the profile, and [`install`] downloads the planned
//!    mods and packs into it and switches on the packs the template has
//!    on.
//!
//! A mod or pack without a version for the Minecraft version is left out
//! and named in the plan, so the profile can still be made.

use std::collections::HashSet;

use ferrite_launcher::{
    BlockedFile, Channel, GameDir, ImportEvent, InstallPlan, InstallRequest, InstalledPack,
    Launcher, LauncherError, LocalPack, ModSource, ModVersion, ModsError, PackAddRequest, PackKind,
    PackPath, PackPlan, PackRuns, PackSource, Profile, ProfileEdit, Project, Template,
    TemplateItem, TemplateItemKind, TemplateSettings, VersionCheck, modpacks,
};
use ferrite_net::download::{CancelToken, Progress};

use super::modpack;
use super::profile::{SaveError, check_versions};

/// The pack kind of a template list (`None` for mods and modpacks).
pub fn pack_kind(kind: TemplateItemKind) -> Option<PackKind> {
    match kind {
        TemplateItemKind::Modpack | TemplateItemKind::Mod => None,
        TemplateItemKind::ResourcePack => Some(PackKind::ResourcePack),
        TemplateItemKind::Shader => Some(PackKind::Shader),
    }
}

fn item_kind(kind: PackKind) -> TemplateItemKind {
    match kind {
        PackKind::ResourcePack => TemplateItemKind::ResourcePack,
        PackKind::Shader => TemplateItemKind::Shader,
    }
}

// ---- making a template ---------------------------------------------------

/// Something of a profile a template cannot hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub kind: TemplateItemKind,
    /// The file or folder name.
    pub name: String,
}

/// A template made from a profile (not saved yet).
#[derive(Debug, Clone)]
pub struct FromProfile {
    pub template: Template,
    /// Files added by hand: a template names projects at a source, so
    /// these cannot go into it.
    pub left_out: Vec<LeftOut>,
    /// Titles of the mods only installed because others require them;
    /// they are found again for each new profile.
    pub dependencies: Vec<String>,
    /// Names of the mods that are switched off, which the template goes
    /// without.
    pub switched_off: Vec<String>,
}

fn item(
    source: ModSource,
    project_id: &str,
    slug: Option<&str>,
    title: &str,
    channel: Channel,
    icon_url: Option<&str>,
) -> TemplateItem {
    let mut i = TemplateItem::new(source, project_id, title);
    i.slug = slug.map(str::to_owned);
    i.channel = channel;
    i.icon_url = icon_url.map(str::to_owned);
    i
}

fn pack_item(p: &InstalledPack) -> TemplateItem {
    let mut i = item(
        p.source,
        &p.project_id,
        p.slug.as_deref(),
        &p.title,
        p.channel,
        p.icon_url.as_deref(),
    );
    i.any_version = p.game_version.is_none();
    i
}

/// Make a template named `name` from `profile`: its mod loader, its
/// modpacks, the mods added on purpose besides those, the recorded resource and shader packs (with which
/// are on), and its memory, arguments, sandbox and mods check.
pub fn from_profile(
    launcher: &Launcher,
    profile: &Profile,
    name: &str,
) -> Result<FromProfile, LauncherError> {
    let loader = profile.loader.as_ref().map(|l| l.kind);
    let mut template = Template::new(String::new(), name.trim(), loader);
    template.settings = TemplateSettings::of_profile(profile);
    template.made_for = launcher.minecraft_version(profile).ok();
    let mut left_out = Vec::new();
    let mut dependencies = Vec::new();
    let mut switched_off = Vec::new();

    // The jars and other files that come with the modpacks.
    let mut of_packs: HashSet<String> = HashSet::new();
    if loader.is_some() {
        let mods = launcher.mods(profile)?;
        for pack in modpacks::modpacks(&mods)? {
            let off = pack.is_off();
            let file = |m: &modpacks::Member| format!("mods/{}", m.file).to_ascii_lowercase();
            let record = &pack.record;
            let source = record.format.source();
            match &record.project_id {
                _ if off => switched_off.push(record.name.clone()),
                Some(id) => {
                    let icon = record.icon_url.as_deref();
                    let slug = record
                        .page_url
                        .as_deref()
                        .and_then(|p| p.rsplit('/').next());
                    let channel = Channel::Release;
                    let mut i = item(source, id, slug, &record.name, channel, icon);
                    let alone = pack.members.iter().filter(|m| m.off);
                    i.off = alone.map(|m| m.key.clone()).collect();
                    template.add(TemplateItemKind::Modpack, i);
                    let files = record.files.iter().map(PackPath::key);
                    of_packs.extend(files.chain(record.written.iter().map(|w| w.path.key())));
                }
                // Its mods are kept one by one.
                None => {
                    left_out.push(LeftOut {
                        kind: TemplateItemKind::Modpack,
                        name: record.name.clone(),
                    });
                    continue;
                }
            }
            of_packs.extend(pack.members.iter().map(file));
        }
        let with_pack =
            |file: &str| of_packs.contains(&format!("mods/{file}").to_ascii_lowercase());
        for m in mods.manifest()?.mods {
            if with_pack(&m.file_name) {
                continue;
            }
            if m.off {
                switched_off.push(m.title);
                continue;
            }
            if !m.explicit {
                dependencies.push(m.title);
                continue;
            }
            template.add(
                TemplateItemKind::Mod,
                item(
                    m.source,
                    &m.project_id,
                    m.slug.as_deref(),
                    &m.title,
                    m.channel,
                    m.icon_url.as_deref(),
                ),
            );
        }
        let own = |file: &String| !with_pack(file);
        let by_hand = mods.untracked_files()?.into_iter().filter(own);
        left_out.extend(by_hand.map(|name| LeftOut {
            kind: TemplateItemKind::Mod,
            name,
        }));
        switched_off.extend(mods.untracked_off_files()?.into_iter().filter(own));
    }

    let packs = launcher.packs(profile)?;
    let manifest = packs.manifest()?;
    // Resource packs that are on first, highest priority first.
    let enabled = launcher.enabled_resource_packs(profile)?;
    let own = |p: &&InstalledPack| {
        let path = format!("{}/{}", p.kind.folder(), p.file_name);
        !of_packs.contains(&path.to_ascii_lowercase())
    };
    let resource = manifest.of_kind(PackKind::ResourcePack);
    let mut resource: Vec<&InstalledPack> = resource.filter(own).collect();
    resource.sort_by_key(|p| {
        enabled
            .iter()
            .position(|e| e == &p.file_name)
            .unwrap_or(usize::MAX)
    });
    for p in resource {
        let mut i = pack_item(p);
        i.on = enabled.contains(&p.file_name);
        template.add(TemplateItemKind::ResourcePack, i);
    }
    let shader = launcher.shader_selection(profile)?;
    let picked = shader.pack.filter(|_| shader.enabled);
    for p in manifest.of_kind(PackKind::Shader).filter(own) {
        let mut i = pack_item(p);
        i.on = picked.as_deref() == Some(p.file_name.as_str());
        template.add(TemplateItemKind::Shader, i);
    }
    for kind in [PackKind::ResourcePack, PackKind::Shader] {
        let own = |l: &LocalPack| {
            let path = format!("{}/{}", kind.folder(), l.name);
            !of_packs.contains(&path.to_ascii_lowercase())
        };
        let local = packs.local_packs(kind)?.into_iter().filter(own);
        left_out.extend(local.map(|l| LeftOut {
            kind: item_kind(kind),
            name: l.name,
        }));
    }
    Ok(FromProfile {
        template,
        left_out,
        dependencies,
        switched_off,
    })
}

/// A template item for `project`, as found at its source.
pub fn item_of(project: &Project) -> TemplateItem {
    item(
        project.source,
        &project.id,
        project.slug.as_deref(),
        &project.title,
        Channel::Release,
        project.icon_url.as_deref(),
    )
}

/// Look up the project `id` (an id or slug) of `kind` at `source`, to add
/// it to a template.
pub fn look_up(
    launcher: &Launcher,
    kind: TemplateItemKind,
    source: ModSource,
    id: &str,
) -> Result<Project, LauncherError> {
    if kind == TemplateItemKind::Modpack {
        return launcher.modpack_project(source, id);
    }
    let found = match pack_kind(kind) {
        None => launcher
            .mod_providers()
            .into_iter()
            .find(|p| p.source() == source)
            .map(|p| p.project(id)),
        Some(pack) => launcher
            .pack_providers()
            .into_iter()
            .find(|p| p.source() == source)
            .map(|p| p.pack_project(pack, id)),
    };
    match found {
        None => Err(ModsError::NoProvider(source).into()),
        Some(result) => result.map_err(|error| {
            ModsError::Provider {
                source_name: source.name(),
                error,
            }
            .into()
        }),
    }
}

// ---- making a profile from a template -----------------------------------

/// How a template's mod or pack fits the chosen Minecraft version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fit {
    /// This version is installed.
    Version(String),
    /// No version of it fits the Minecraft version and loader.
    NoVersion,
    /// The fitting version may only be downloaded on its source's site.
    Manual {
        file_name: String,
        page_url: Option<String>,
    },
    /// Its source could not tell (offline, no CurseForge key, gone).
    Failed(String),
}

/// One mod or pack of the template and how it fits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemFit {
    pub kind: TemplateItemKind,
    pub source: ModSource,
    pub project_id: String,
    pub title: String,
    pub icon_url: Option<String>,
    pub fit: Fit,
}

impl ItemFit {
    /// It goes into the new profile.
    pub fn fits(&self) -> bool {
        matches!(self.fit, Fit::Version(_))
    }
}

/// What making a profile from a template does.
#[derive(Debug, Clone)]
pub struct TemplatePlan {
    /// The profile it makes (not saved), with the id it would get.
    pub profile: Profile,
    pub check: VersionCheck,
    /// The Minecraft version mods and packs were picked for.
    pub minecraft: Option<String>,
    /// The modpacks that fit, each with its place in the template.
    pub modpacks: Vec<(usize, PackSource)>,
    /// The mods that fit, with the mods they require.
    pub mods: InstallPlan,
    /// The resource and shader packs that fit.
    pub packs: PackPlan,
    /// Every mod and pack of the template, in the template's order.
    pub fits: Vec<ItemFit>,
    /// Mods and packs were not looked at, because the versions cannot
    /// work (see `check`).
    pub items_unchecked: bool,
    pub notes: Vec<String>,
}

impl TemplatePlan {
    /// The mods and packs left out of the new profile.
    pub fn left_out(&self) -> impl Iterator<Item = &ItemFit> {
        self.fits.iter().filter(|f| !f.fits())
    }

    /// Mods only added because a mod of the template requires them.
    pub fn dependencies(&self) -> usize {
        self.mods.mods.iter().filter(|m| !m.explicit).count()
    }
}

/// The settings of a new profile made from `template`.
pub fn profile_edit(template: &Template, game_dir: GameDir) -> ProfileEdit {
    ProfileEdit {
        game_dir: Some(game_dir),
        ..template.profile_edit()
    }
}

/// Plan making a profile named `name` for Minecraft `version` from
/// `template`. Nothing is written; mods and packs are only looked up.
/// When the versions cannot work, mods and packs are not looked up
/// unless `force` (the profile is to be made anyway).
pub fn plan(
    launcher: &Launcher,
    template: &Template,
    name: &str,
    version: &str,
    game_dir: GameDir,
    force: bool,
    cancel: &CancelToken,
) -> Result<TemplatePlan, LauncherError> {
    let name = name.trim();
    let name = if name.is_empty() {
        template.name.as_str()
    } else {
        name
    };
    let id = launcher.profiles().free_id(name);
    let mut profile = Profile::new(id, name, version);
    profile_edit(template, game_dir)
        .apply(&mut profile)
        .map_err(|e| LauncherError::Profiles(e.into()))?;
    let check = launcher.check_versions(&profile);
    plan_for(launcher, template, profile, check, force, cancel)
}

/// Plan the mods and packs of `template` for `profile`.
fn plan_for(
    launcher: &Launcher,
    template: &Template,
    profile: Profile,
    check: VersionCheck,
    force: bool,
    cancel: &CancelToken,
) -> Result<TemplatePlan, LauncherError> {
    let mut out = TemplatePlan {
        minecraft: check.minecraft.clone(),
        profile,
        check,
        modpacks: Vec::new(),
        mods: InstallPlan::default(),
        packs: PackPlan::default(),
        fits: Vec::new(),
        items_unchecked: false,
        notes: Vec::new(),
    };
    let has_items = TemplateItemKind::ALL
        .iter()
        .any(|k| !template.items(*k).is_empty());
    if !out.check.is_ok() && !force {
        out.items_unchecked = has_items;
        return Ok(out);
    }
    if !template.modpacks.is_empty() {
        let target = launcher.mod_target(&out.profile)?;
        for (n, i) in template.modpacks.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(LauncherError::Cancelled);
            }
            let fit = match launcher.modpack_version_for(i.source, &i.project_id, &target) {
                Err(e) => Fit::Failed(e.to_string()),
                Ok(None) => Fit::NoVersion,
                Ok(Some(v)) => {
                    let fit = version_fit(&v, None);
                    if matches!(fit, Fit::Version(_)) {
                        let source = PackSource::version(i.source, &i.project_id, v.id);
                        out.modpacks.push((n, source));
                    }
                    fit
                }
            };
            out.fits.push(fit_of(TemplateItemKind::Modpack, i, fit));
        }
    }
    if !template.mods.is_empty() {
        let mods = launcher.mods(&out.profile)?;
        let target = mods.target().clone();
        let mut requests = Vec::new();
        // What the template asks for, or what is taken for every mod.
        let least = |channel: Channel| channel.max(mods.shown().channel);
        for i in &template.mods {
            if cancel.is_cancelled() {
                return Err(LauncherError::Cancelled);
            }
            let fit = match mods.versions(i.source, &i.project_id) {
                Err(e) => Fit::Failed(e.to_string()),
                Ok((project, versions)) => {
                    match ferrite_launcher::pick_version(&versions, &target, least(i.channel)) {
                        None => Fit::NoVersion,
                        Some(v) => match version_fit(v, project.page_url.as_deref()) {
                            fit @ Fit::Version(_) => {
                                requests.push(InstallRequest {
                                    source: i.source,
                                    project: project.id.clone(),
                                    version: Some(v.id.clone()),
                                    unfit: false,
                                    channel: least(i.channel),
                                    dependencies: true,
                                });
                                fit
                            }
                            other => other,
                        },
                    }
                }
            };
            out.fits.push(fit_of(TemplateItemKind::Mod, i, fit));
        }
        if !requests.is_empty() {
            out.mods = mods.plan_install_many(&requests)?;
        }
    }
    let pack_items: Vec<(PackKind, &TemplateItem)> = [PackKind::ResourcePack, PackKind::Shader]
        .into_iter()
        .flat_map(|k| template.items(item_kind(k)).iter().map(move |i| (k, i)))
        .collect();
    if !pack_items.is_empty() {
        let packs = launcher.packs(&out.profile)?;
        let game = out.minecraft.clone();
        let mut requests = Vec::new();
        for (kind, i) in pack_items {
            if cancel.is_cancelled() {
                return Err(LauncherError::Cancelled);
            }
            let fit = match packs.versions(kind, i.source, &i.project_id, i.any_version) {
                Err(e) => Fit::Failed(e.to_string()),
                Ok((project, versions)) => {
                    let game = game.as_deref().filter(|_| !i.any_version);
                    match ferrite_launcher::pick_pack_version(&versions, kind, game, i.channel) {
                        None => Fit::NoVersion,
                        Some(v) => match version_fit(v, project.page_url.as_deref()) {
                            fit @ Fit::Version(_) => {
                                requests.push(PackAddRequest {
                                    kind,
                                    source: i.source,
                                    project: project.id.clone(),
                                    version: Some(v.id.clone()),
                                    channel: i.channel,
                                    any_version: i.any_version,
                                });
                                fit
                            }
                            other => other,
                        },
                    }
                }
            };
            out.fits.push(fit_of(item_kind(kind), i, fit));
        }
        if !requests.is_empty() {
            out.packs = packs.plan_add_many(&requests)?;
        }
    }
    let shaders_fit = out
        .fits
        .iter()
        .any(|f| f.kind == TemplateItemKind::Shader && f.fits());
    if shaders_fit && out.modpacks.is_empty() && !plans_shader_mod(&out.mods) {
        out.notes.push(
            "shader packs only load with a shader mod (Iris or Oculus), and the template has none"
                .to_owned(),
        );
    }
    Ok(out)
}

fn version_fit(v: &ModVersion, page_url: Option<&str>) -> Fit {
    if v.file.url.is_none() {
        Fit::Manual {
            file_name: v.file.file_name.clone(),
            page_url: page_url.map(str::to_owned),
        }
    } else {
        Fit::Version(v.version_number.clone())
    }
}

fn fit_of(kind: TemplateItemKind, i: &TemplateItem, fit: Fit) -> ItemFit {
    ItemFit {
        kind,
        source: i.source,
        project_id: i.project_id.clone(),
        title: i.title.clone(),
        icon_url: i.icon_url.clone(),
        fit,
    }
}

/// Whether the plan installs Iris or Oculus (by their Modrinth slugs or
/// titles; the jar check before a launch tells for sure).
fn plans_shader_mod(plan: &InstallPlan) -> bool {
    plan.mods.iter().any(|m| {
        let p = &m.project;
        ["iris", "oculus"].iter().any(|s| {
            p.slug
                .as_deref()
                .is_some_and(|slug| slug.eq_ignore_ascii_case(s))
                || p.title.to_ascii_lowercase().starts_with(s)
        })
    })
}

/// Save the planned profile. Fails with [`SaveError::VersionCheckFailed`]
/// when the versions cannot work, unless `force`. The mods and packs are
/// planned again when the plan did not look them up (the versions failed
/// the check) or the saved profile got another game directory than the
/// planned one (another profile took the id meanwhile).
pub fn create(
    launcher: &Launcher,
    template: &Template,
    plan: TemplatePlan,
    force: bool,
    cancel: &CancelToken,
) -> Result<(Profile, TemplatePlan), CreateError> {
    if !plan.check.is_ok() && !force {
        return Err(SaveError::VersionCheckFailed(plan.check).into());
    }
    let planned = &plan.profile;
    let edit = ProfileEdit {
        group: Some(planned.group.clone()),
        ..profile_edit(template, planned.game_dir.clone())
    };
    let profile = launcher
        .profiles()
        .create(&planned.name, &planned.version, &edit)
        .map_err(SaveError::from)?;
    let layout = launcher.layout();
    if profile.game_dir_path(layout) == planned.game_dir_path(layout) && !plan.items_unchecked {
        let mut plan = plan;
        plan.profile = profile.clone();
        return Ok((profile, plan));
    }
    let check = check_versions(launcher, &profile, true)?;
    let plan = plan_for(launcher, template, profile.clone(), check, true, cancel)?;
    Ok((profile, plan))
}

#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error(transparent)]
    Save(#[from] SaveError),
    #[error(transparent)]
    Launcher(#[from] LauncherError),
}

/// What [`install`] put into the profile.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installed {
    pub modpacks: usize,
    /// Files of the modpacks that have to be downloaded by hand.
    pub missing: Vec<BlockedFile>,
    /// Mods downloaded, dependencies included.
    pub mods: usize,
    pub packs: usize,
    /// Packs switched on.
    pub switched_on: usize,
}

/// Download the planned mods and packs into `profile` (the one
/// [`create`] saved) and switch on the packs the template has on. The
/// mods go first, so a shader pack is picked for the shader mod the
/// profile then has.
pub fn install(
    launcher: &Launcher,
    template: &Template,
    profile: &Profile,
    plan: &TemplatePlan,
    cancel: &CancelToken,
    on_progress: &(dyn Fn(&Progress) + Sync),
) -> Result<Installed, LauncherError> {
    let mut out = Installed::default();
    if !plan.mods.is_empty() {
        out.mods = launcher
            .mods(profile)?
            .apply(&plan.mods, cancel, on_progress)?
            .len();
    }
    let installed = match plan.packs.is_empty() {
        true => Vec::new(),
        false => launcher
            .packs(profile)?
            .apply(&plan.packs, cancel, on_progress)?,
    };
    out.packs = installed.len();
    // After the mods and packs, so that these stay the user's own when a
    // modpack has them too, and before anything is switched on, so that the
    // options of the modpack are what that changes.
    for (n, source) in &plan.modpacks {
        let runs = PackRuns::Client;
        let mut prepared =
            modpack::prepare_add(launcher, source, profile, runs, false, cancel, on_progress)?;
        let on_event = |e| {
            if let ImportEvent::Download(p) = e {
                on_progress(&p);
            }
        };
        let (added, _) = modpack::add(launcher, &mut prepared, profile, &[], cancel, &on_event)?;
        out.modpacks += 1;
        out.missing.extend(added.record.blocked.iter().cloned());
        let off = template.modpacks.get(*n).map(|i| i.off.as_slice());
        let off = off.unwrap_or_default();
        if !off.is_empty() {
            let mods = launcher.mods(profile)?;
            let packs = modpacks::modpacks(&mods)?;
            let members = packs.iter().filter(|p| p.key == added.record.key());
            let members = members.flat_map(|p| &p.members);
            let files: Vec<String> = members
                .filter(|m| off.contains(&m.key))
                .map(|m| m.file.clone())
                .collect();
            modpacks::switch_mods(&mods, &files, false)?;
        }
    }
    let file_of = |kind: TemplateItemKind, i: &TemplateItem| {
        let kind = pack_kind(kind)?;
        installed
            .iter()
            .find(|p| p.kind == kind && p.source == i.source && p.project_id == i.project_id)
            .map(|p| p.file_name.clone())
    };
    // Switching a resource pack on puts it at the highest priority, so the
    // lowest goes first.
    let on: Vec<String> = template
        .resource_packs
        .iter()
        .filter(|i| i.on)
        .filter_map(|i| file_of(TemplateItemKind::ResourcePack, i))
        .collect();
    for file in on.iter().rev() {
        launcher.enable_pack(profile, PackKind::ResourcePack, file)?;
        out.switched_on += 1;
    }
    if let Some(file) = template
        .shaders
        .iter()
        .find(|i| i.on)
        .and_then(|i| file_of(TemplateItemKind::Shader, i))
    {
        launcher.enable_pack(profile, PackKind::Shader, &file)?;
        out.switched_on += 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_launcher::{LauncherConfig, LoaderSetting, ModLoader, SandboxLevel};

    fn entry(id: &str, explicit: bool) -> serde_json::Value {
        serde_json::json!({
            "source": "modrinth",
            "project_id": id,
            "slug": id,
            "title": id.to_uppercase(),
            "version_id": format!("{id}-v1"),
            "version_number": "1.0",
            "channel": "beta",
            "file_name": format!("{id}.jar"),
            "target": {"game_version": "1.21.1", "loader": "fabric"},
            "explicit": explicit,
        })
    }

    fn pack(kind: &str, id: &str, file: &str, game: Option<&str>) -> serde_json::Value {
        let mut v = serde_json::json!({
            "kind": kind,
            "source": "modrinth",
            "project_id": id,
            "title": id.to_uppercase(),
            "version_id": format!("{id}-v1"),
            "version_number": "1.0",
            "channel": "release",
            "file_name": file,
        });
        if let Some(g) = game {
            v["game_version"] = g.into();
        }
        v
    }

    #[test]
    fn a_template_from_a_profile_keeps_what_was_added_on_purpose() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        let mut profile = Profile::new("p", "P", "1.21.1");
        profile.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: Some("0.16.9".into()),
        });
        profile.max_memory_mb = Some(4096);
        profile.sandbox = SandboxLevel::Strict;
        let game = profile.game_dir_path(launcher.layout());
        let mods = game.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::create_dir_all(game.join(".ferrite")).unwrap();
        std::fs::write(
            game.join(".ferrite/mods.json"),
            serde_json::json!({
                "schema": 1,
                "mods": [entry("iris", true), entry("sodium", false)],
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(mods.join("own.jar"), b"").unwrap();
        std::fs::write(
            game.join(".ferrite/packs.json"),
            serde_json::json!({
                "schema": 1,
                "packs": [
                    pack("resourcepack", "low", "low.zip", Some("1.21.1")),
                    pack("resourcepack", "high", "high.zip", None),
                    pack("resourcepack", "off", "off.zip", Some("1.21.1")),
                    pack("shader", "comp", "comp.zip", None),
                ],
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            game.join("options.txt"),
            "resourcePacks:[\"vanilla\",\"file/low.zip\",\"file/high.zip\"]\n",
        )
        .unwrap();
        std::fs::create_dir_all(game.join("config")).unwrap();
        std::fs::write(
            game.join("config/iris.properties"),
            "shaderPack=comp.zip\nenableShaders=true\n",
        )
        .unwrap();
        std::fs::create_dir_all(game.join("resourcepacks")).unwrap();
        std::fs::write(game.join("resourcepacks/mine.zip"), b"").unwrap();

        let made = from_profile(&launcher, &profile, " My mods ").unwrap();
        let t = &made.template;
        assert_eq!(t.name, "My mods");
        assert_eq!(t.loader, Some(ModLoader::Fabric));
        assert_eq!(t.made_for.as_deref(), Some("1.21.1"));
        assert_eq!(t.mods.len(), 1);
        assert_eq!(t.mods[0].project_id, "iris");
        assert_eq!(t.mods[0].channel, Channel::Beta);
        assert_eq!(made.dependencies, ["SODIUM"]);
        let rp: Vec<(&str, bool, bool)> = t
            .resource_packs
            .iter()
            .map(|i| (i.project_id.as_str(), i.on, i.any_version))
            .collect();
        assert_eq!(
            rp,
            [
                ("high", true, true),
                ("low", true, false),
                ("off", false, false)
            ]
        );
        assert!(t.shaders[0].on);
        assert_eq!(t.settings.max_memory_mb, Some(4096));
        assert_eq!(t.settings.sandbox, Some(SandboxLevel::Strict));
        assert_eq!(
            made.left_out,
            [
                LeftOut {
                    kind: TemplateItemKind::Mod,
                    name: "own.jar".into()
                },
                LeftOut {
                    kind: TemplateItemKind::ResourcePack,
                    name: "mine.zip".into()
                },
            ]
        );
        let saved = launcher.templates().insert(made.template).unwrap();
        assert_eq!(saved.id, "my-mods");
    }

    #[test]
    fn versions_that_cannot_work_leave_the_items_unchecked() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = LauncherConfig::new(dir.path());
        config.endpoints.manifest_url = "http://127.0.0.1:9/manifest.json".into();
        let launcher = Launcher::new(config);
        let mut t = Template::new("t", "Base", Some(ModLoader::Fabric));
        t.add(
            TemplateItemKind::Mod,
            TemplateItem::new(ModSource::Modrinth, "x", "X"),
        );
        let cancel = CancelToken::default();
        let p = plan(
            &launcher,
            &t,
            "",
            "1.21.1",
            GameDir::Instance,
            false,
            &cancel,
        );
        // Nothing answers, so either the check could not confirm the
        // version (a warning; the mod lookup then fails too) or it failed.
        match p {
            Ok(p) => {
                assert_eq!(p.profile.name, "Base");
                assert_eq!(p.profile.id, "base");
                assert!(p.items_unchecked || p.fits.len() == 1);
                if let Some(f) = p.fits.first() {
                    assert!(matches!(f.fit, Fit::Failed(_)));
                }
            }
            Err(e) => panic!("{e}"),
        }
    }
}
