use ferrite_paths::Layout;

use super::*;

fn sodium() -> Item {
    let mut i = Item::new(ModSource::Modrinth, "AANobbMI", "Sodium");
    i.slug = Some("sodium".into());
    i
}

#[test]
fn a_file_round_trips_and_keeps_unknown_fields() {
    let mut t = Template::new("fabric-qol", "Fabric QoL", Some(ModLoader::Fabric));
    t.add(ItemKind::Mod, sodium());
    let mut pack = Item::new(ModSource::Modrinth, "fresh", "Fresh Animations");
    pack.on = true;
    t.add(ItemKind::ResourcePack, pack);
    t.settings.max_memory_mb = Some(4096);
    let mut json = serde_json::to_value(&t).unwrap();
    json["from_the_future"] = serde_json::json!(1);
    json["mods"][0]["pinned"] = serde_json::json!(true);
    let back: Template = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(back.mods[0].title, "Sodium");
    assert!(back.resource_packs[0].on);
    assert_eq!(back.settings.max_memory_mb, Some(4096));
    let again = serde_json::to_value(&back).unwrap();
    assert_eq!(again["from_the_future"], 1);
    assert_eq!(again["mods"][0]["pinned"], true);
    // Defaults stay out of the file.
    assert!(again["mods"][0].get("channel").is_none());
    assert!(again["mods"][0].get("on").is_none());
    assert!(again.get("shaders").is_none());
}

#[test]
fn mods_need_a_loader_and_items_are_unique() {
    let mut t = Template::new("t", "T", None);
    assert!(t.validate().is_ok());
    t.mods.push(sodium());
    assert_eq!(t.validate(), Err(TemplateError::ModsWithoutLoader));
    t.loader = Some(ModLoader::Fabric);
    assert!(t.validate().is_ok());
    assert!(!t.add(ItemKind::Mod, sodium()));
    t.mods.push(sodium());
    assert!(matches!(t.validate(), Err(TemplateError::Duplicate { .. })));
    t.mods.pop();
    let dropped = t.set_loader(None);
    assert_eq!(dropped.len(), 1);
    assert!(t.mods.is_empty());
}

#[test]
fn bad_values_are_refused() {
    let mut t = Template::new("t", "T", Some(ModLoader::NeoForge));
    t.settings.max_memory_mb = Some(1);
    assert!(matches!(t.validate(), Err(TemplateError::Profile(_))));
    t.settings.max_memory_mb = None;
    t.mods.push(Item::new(ModSource::CurseForge, "", "Nothing"));
    assert!(matches!(t.validate(), Err(TemplateError::BadItem("mods"))));
    t.mods.clear();
    let mut a = Item::new(ModSource::Modrinth, "a", "A");
    a.on = true;
    let mut b = Item::new(ModSource::Modrinth, "b", "B");
    b.on = true;
    t.shaders = vec![a, b];
    assert_eq!(t.validate(), Err(TemplateError::SeveralShadersOn));
    t.set_shader_on(Some((ModSource::Modrinth, "b")));
    assert!(!t.shaders[0].on && t.shaders[1].on);
    assert!(t.validate().is_ok());
    t.id = "Not An Id".into();
    assert!(matches!(t.validate(), Err(TemplateError::InvalidId(_))));
}

#[test]
fn items_are_found_by_title_slug_or_id() {
    let mut t = Template::new("t", "T", Some(ModLoader::Fabric));
    t.add(ItemKind::Mod, sodium());
    assert_eq!(t.find(ItemKind::Mod, "sodium").len(), 1);
    assert_eq!(t.find(ItemKind::Mod, "SODIUM").len(), 1);
    assert_eq!(t.find(ItemKind::Mod, "modrinth:AANobbMI").len(), 1);
    assert!(t.find(ItemKind::Mod, "curseforge:sodium").is_empty());
    assert!(t.find(ItemKind::Shader, "sodium").is_empty());
    assert!(t.mods[0].is(ModSource::Modrinth, "sodium"));
    assert!(
        t.remove(ItemKind::Mod, ModSource::Modrinth, "AANobbMI")
            .is_some()
    );
    assert!(t.mods.is_empty());
}

#[test]
fn the_profile_edit_carries_loader_and_settings() {
    let mut t = Template::new("t", "T", Some(ModLoader::Fabric));
    t.settings = Settings {
        max_memory_mb: Some(6144),
        jvm_args: vec!["-XX:+UseZGC".into()],
        sandbox: SandboxChoice {
            files: Some(true),
            network: Some(NetworkAccess::Blocked),
            real_token: Some(false),
        },
        ..Settings::default()
    };
    let mut p = Profile::new("p", "P", "1.21.1");
    t.profile_edit().apply(&mut p).unwrap();
    assert_eq!(p.loader.as_ref().map(|l| l.kind), Some(ModLoader::Fabric));
    assert_eq!(p.loader.as_ref().unwrap().version, None);
    assert_eq!(p.max_memory_mb, Some(6144));
    assert_eq!(p.jvm_args, ["-XX:+UseZGC"]);
    assert!(p.sandbox.files && p.sandbox.blocks_network() && !p.sandbox.real_token);
    assert_eq!(Settings::of_profile(&p), t.settings);
    let mut open = Profile::new("p", "P", "1.21.1");
    assert!(Settings::of_profile(&open).is_empty());
    // The rules stay with the profile, so a new one has none to follow.
    open.sandbox.files = true;
    open.sandbox.network.access = NetworkAccess::Rules;
    let access = Settings::of_profile(&open).sandbox.network;
    assert_eq!(access, Some(NetworkAccess::Allowed));
    assert_eq!(t.summary(), "Fabric");
    t.add(ItemKind::Mod, sodium());
    t.add(ItemKind::Shader, Item::new(ModSource::Modrinth, "c", "C"));
    t.add(ItemKind::Shader, Item::new(ModSource::Modrinth, "d", "D"));
    assert_eq!(t.summary(), "Fabric · 1 mod · 2 shader packs");
}

#[test]
fn the_store_creates_finds_renames_and_deletes() {
    let dir = tempfile::tempdir().unwrap();
    let store = TemplateStore::new(Layout::new(dir.path()));
    assert!(store.list().unwrap().templates.is_empty());
    let a = store.create("Fabric QoL", Some(ModLoader::Fabric)).unwrap();
    assert_eq!(a.id, "fabric-qol");
    assert!(a.created_at > 0);
    let b = store.create(" FABRIC QOL ", None);
    assert!(matches!(b, Err(TemplatesError::NameTaken(_))));
    let b = store.create("Vanilla packs", None).unwrap();
    let list = store.list().unwrap();
    assert_eq!(
        list.templates.iter().map(|t| &t.id).collect::<Vec<_>>(),
        [&a.id, &b.id]
    );
    assert_eq!(store.find("FABRIC QOL").unwrap().id, "fabric-qol");
    assert!(matches!(
        store.find("../profiles"),
        Err(TemplatesError::NotFound(_))
    ));

    let mut renamed = store.get("fabric-qol").unwrap();
    renamed.name = "Vanilla packs".into();
    assert!(matches!(
        store.save(&renamed),
        Err(TemplatesError::NameTaken(_))
    ));
    renamed.name = "Fast Fabric".into();
    store.save(&renamed).unwrap();
    assert_eq!(store.find("Fast Fabric").unwrap().id, "fabric-qol");

    std::fs::write(dir.path().join("templates/broken.json"), b"{").unwrap();
    let list = store.list().unwrap();
    assert_eq!(list.templates.len(), 2);
    assert_eq!(list.problems.len(), 1);

    assert_eq!(store.delete("fast fabric").unwrap().id, "fabric-qol");
    assert!(matches!(
        store.get("fabric-qol"),
        Err(TemplatesError::NotFound(_))
    ));
}
