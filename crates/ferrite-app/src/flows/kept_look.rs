//! Keeping a Microsoft account's skin and cape, and putting them back
//! before every launch.
//!
//! Minecraft services hold one skin and one cape per account, and any
//! launcher, website or console can change them. With the option on,
//! Ferrite remembers the skin picture, its arm model and the cape chosen
//! in Ferrite, and before the game starts it compares them with what
//! Minecraft services have: only what differs is sent, so most launches
//! cost one profile request and nothing else. A failure never stops the
//! launch; the front end shows it as a warning.
//!
//! What is kept follows every change saved in Ferrite while the option is
//! on (see [`follow`]), so the kept look is always the last one chosen
//! here. It is kept per account, next to the accounts file and outside
//! every game directory, under [`ferrite_paths::Layout::kept_looks_dir`].

use std::path::PathBuf;

use ferrite_accounts::Account;
use ferrite_accounts::auth::{Session, UserType};
use ferrite_launcher::Launcher;
use ferrite_paths::Layout;
use ferrite_skin::{ApiError, Profile, ProfileApi, SkinModel, SkinTexture};
use serde::{Deserialize, Serialize};

use crate::flows::appearance::Look;

/// The skin and cape an account keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptLook {
    pub skin: KeptSkin,
    /// The cape to show; `None` shows no cape.
    pub cape: Option<KeptCape>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeptSkin {
    /// The game's default skin.
    Default,
    /// A skin picture of the account's own.
    Own {
        png: Vec<u8>,
        model: SkinModel,
        /// Where Minecraft services serve this picture since it was last
        /// uploaded. Their addresses end in a hash of the picture, so the
        /// same address means the same skin.
        url: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptCape {
    pub id: String,
    /// The cape's name when it was kept, to name it in messages.
    pub name: String,
}

#[derive(Debug, thiserror::Error)]
pub enum KeepError {
    #[error("{0} is an offline account; only Microsoft accounts have a skin and cape to keep")]
    Offline(String),
    #[error("the skin picture could not be fetched, so there is nothing to keep")]
    NoPicture,
    #[error("the kept skin is not a usable picture")]
    BadPicture(#[source] ferrite_skin::TextureError),
    #[error("cannot read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} is not a kept look")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("{0:?} cannot name a file")]
    BadId(String),
}

/// The file format next to the picture.
#[derive(Serialize, Deserialize)]
struct Stored {
    skin: StoredSkin,
    #[serde(default)]
    cape: Option<KeptCape>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StoredSkin {
    Default,
    Own {
        model: String,
        #[serde(default)]
        url: Option<String>,
    },
}

impl KeptLook {
    /// What `look` shows now. `uploaded` is the picture just sent, used
    /// when the look's own picture could not be fetched.
    pub fn from_look(look: &Look, uploaded: Option<&[u8]>) -> Result<Self, KeepError> {
        let active = look.profile.active_skin();
        let skin = if look.default_name.is_some() {
            KeptSkin::Default
        } else {
            let png = look
                .skin_png
                .as_deref()
                .or(uploaded)
                .ok_or(KeepError::NoPicture)?;
            KeptSkin::Own {
                png: png.to_vec(),
                model: look.model,
                url: active.map(|s| s.url.clone()),
            }
        };
        let cape = look.profile.active_cape().map(|c| KeptCape {
            id: c.id.clone(),
            name: c.name().to_owned(),
        });
        Ok(Self { skin, cape })
    }

    /// The kept skin's picture, for showing it.
    pub fn texture(&self) -> Option<SkinTexture> {
        match &self.skin {
            KeptSkin::Own { png, .. } => SkinTexture::from_png(png).ok(),
            KeptSkin::Default => None,
        }
    }
}

/// Account ids are UUIDs, but they become file names, so anything else
/// is refused.
fn checked(id: &str) -> Result<&str, KeepError> {
    if !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        Ok(id)
    } else {
        Err(KeepError::BadId(id.to_owned()))
    }
}

fn layout(launcher: &Launcher) -> Layout {
    Layout::new(launcher.config().root.clone())
}

/// The look account `id` keeps, or `None` when the option is off.
pub fn kept(launcher: &Launcher, id: &str) -> Result<Option<KeptLook>, KeepError> {
    let layout = layout(launcher);
    let id = checked(id)?;
    let path = layout.kept_look(id);
    let text = match std::fs::read(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(KeepError::Read { path, source }),
    };
    let stored: Stored =
        serde_json::from_slice(&text).map_err(|source| KeepError::Parse { path, source })?;
    let skin = match stored.skin {
        StoredSkin::Default => KeptSkin::Default,
        StoredSkin::Own { model, url } => {
            let path = layout.kept_skin(id);
            let png = std::fs::read(&path).map_err(|source| KeepError::Read { path, source })?;
            KeptSkin::Own {
                png,
                model: SkinModel::parse(&model).unwrap_or_default(),
                url,
            }
        }
    };
    Ok(Some(KeptLook {
        skin,
        cape: stored.cape,
    }))
}

/// Keep `look` for account `id`: put it back before every launch.
pub fn keep(launcher: &Launcher, id: &str, look: &KeptLook) -> Result<(), KeepError> {
    let layout = layout(launcher);
    let id = checked(id)?;
    let skin = match &look.skin {
        KeptSkin::Default => StoredSkin::Default,
        KeptSkin::Own { png, model, url } => {
            SkinTexture::from_png(png).map_err(KeepError::BadPicture)?;
            write(&layout.kept_skin(id), png)?;
            StoredSkin::Own {
                model: model.api_name().to_owned(),
                url: url.clone(),
            }
        }
    };
    let stored = Stored {
        skin,
        cape: look.cape.clone(),
    };
    let json = serde_json::to_vec_pretty(&stored).expect("serializable");
    // The description last: it is what turns the option on.
    write(&layout.kept_look(id), &json)?;
    if matches!(look.skin, KeptSkin::Default) {
        let _ = std::fs::remove_file(layout.kept_skin(id));
    }
    Ok(())
}

/// Turn the option off for account `id`.
pub fn forget(launcher: &Launcher, id: &str) -> Result<(), KeepError> {
    let layout = layout(launcher);
    let id = checked(id)?;
    for path in [layout.kept_look(id), layout.kept_skin(id)] {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(KeepError::Write { path, source }),
        }
    }
    Ok(())
}

/// Forget what a removed account kept. Offline accounts keep nothing.
pub fn forget_account(launcher: &Launcher, account: &Account) -> Result<(), KeepError> {
    match account {
        Account::Offline { .. } => Ok(()),
        Account::Microsoft { .. } => forget(launcher, &account.id()),
    }
}

/// After a change saved in Ferrite: if account `id` keeps a look, keep
/// the new one. `uploaded` is the skin picture just sent, if any.
pub fn follow(
    launcher: &Launcher,
    id: &str,
    look: &Look,
    uploaded: Option<&[u8]>,
) -> Result<(), KeepError> {
    let Some(old) = kept(launcher, id)? else {
        return Ok(());
    };
    let new = match KeptLook::from_look(look, uploaded) {
        Ok(new) => new,
        // The picture could not be fetched and none was uploaded, so the
        // skin did not change: keep the old skin with the new cape.
        Err(KeepError::NoPicture) => KeptLook {
            skin: old.skin,
            cape: look.profile.active_cape().map(|c| KeptCape {
                id: c.id.clone(),
                name: c.name().to_owned(),
            }),
        },
        Err(e) => return Err(e),
    };
    keep(launcher, id, &new)
}

fn write(path: &std::path::Path, bytes: &[u8]) -> Result<(), KeepError> {
    let err = |source| KeepError::Write {
        path: path.to_owned(),
        source,
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(err)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(err)?;
    std::fs::rename(&tmp, path).map_err(err)
}

/// What was sent to put the kept look back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PutBack {
    pub skin: bool,
    pub cape: bool,
}

impl PutBack {
    pub fn any(self) -> bool {
        self.skin || self.cape
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PutBackError {
    #[error(transparent)]
    Kept(#[from] KeepError),
    #[error("Minecraft services did not accept the sign-in")]
    SignInRefused,
    #[error(transparent)]
    Api(ApiError),
    /// The kept cape is no longer among the account's capes.
    #[error("the account no longer owns the cape {0}")]
    CapeGone(String),
    /// The skin was put back, the cape was not.
    #[error("the skin was put back, but the cape was not: {0}")]
    CapeAfterSkin(Box<PutBackError>),
}

impl From<ApiError> for PutBackError {
    fn from(e: ApiError) -> Self {
        match e {
            ApiError::Unauthorized => PutBackError::SignInRefused,
            e => PutBackError::Api(e),
        }
    }
}

/// Before a launch with `session`: if its account keeps a look, make
/// Minecraft services show it. `Ok(None)` when there is nothing to do
/// (an offline session, or the option is off).
pub fn put_back(launcher: &Launcher, session: &Session) -> Result<Option<PutBack>, PutBackError> {
    if session.user_type != UserType::Msa {
        return Ok(None);
    }
    let Some(mut look) = kept(launcher, &session.uuid)? else {
        return Ok(None);
    };
    let api = ProfileApi::new(launcher.client().clone(), &launcher.config().services_url);
    let token = &session.access_token;
    let mut profile = api.profile(token)?;
    let mut sent = PutBack::default();

    if let Some(p) = put_back_skin(&api, token, &profile, &mut look)? {
        profile = p;
        sent.skin = true;
        // Remember where the picture is served now, so the next launch
        // sees that it is in place.
        if let KeptSkin::Own { url, png, model } = &mut look.skin {
            *url = profile.active_skin().map(|s| s.url.clone());
            // The skin library learns where the picture is served now. It
            // is only a list to choose from, so a failure is left out.
            if let Some(served) = url.as_deref() {
                let _ = crate::flows::skin_library::remember(
                    launcher,
                    &crate::flows::skin_library::Sighting {
                        account_id: &session.uuid,
                        account: &session.name,
                        url: served,
                        model: *model,
                        png: None,
                        uploaded: Some(png),
                        in_use: true,
                    },
                );
            }
        }
        keep(launcher, &session.uuid, &look)?;
    }

    let cape = put_back_cape(&api, token, &profile, &look);
    match cape {
        Ok(changed) => sent.cape = changed,
        Err(e) if sent.skin => return Err(PutBackError::CapeAfterSkin(Box::new(e))),
        Err(e) => return Err(e),
    }
    Ok(Some(sent))
}

/// The hash a texture address ends in.
fn texture_key(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or(url)
}

/// What putting `look` back on `profile` would send: nothing when both
/// are in place.
pub fn differences(look: &KeptLook, profile: &Profile) -> PutBack {
    PutBack {
        skin: !skin_in_place(look, profile),
        cape: profile.active_cape().map(|c| c.id.as_str())
            != look.cape.as_ref().map(|c| c.id.as_str()),
    }
}

fn skin_in_place(look: &KeptLook, profile: &Profile) -> bool {
    let active = profile.active_skin();
    match &look.skin {
        // The game's own skins have a name; uploaded ones do not.
        KeptSkin::Default => active.is_none_or(|s| s.alias.is_some()),
        KeptSkin::Own { model, url, .. } => active.is_some_and(|s| {
            s.alias.is_none()
                && s.model() == *model
                && url
                    .as_deref()
                    .is_some_and(|u| texture_key(u) == texture_key(&s.url))
        }),
    }
}

fn put_back_skin(
    api: &ProfileApi,
    token: &str,
    profile: &Profile,
    look: &mut KeptLook,
) -> Result<Option<Profile>, PutBackError> {
    if skin_in_place(look, profile) {
        return Ok(None);
    }
    Ok(Some(match &look.skin {
        KeptSkin::Default => api.reset_skin(token)?,
        KeptSkin::Own { png, model, .. } => api.upload_skin(token, *model, png)?,
    }))
}

/// Show or hide the cape; `true` when something was sent.
fn put_back_cape(
    api: &ProfileApi,
    token: &str,
    profile: &Profile,
    look: &KeptLook,
) -> Result<bool, PutBackError> {
    if !differences(look, profile).cape {
        return Ok(false);
    }
    match &look.cape {
        Some(cape) => {
            if !profile.capes.iter().any(|c| c.id == cape.id) {
                return Err(PutBackError::CapeGone(cape.name.clone()));
            }
            api.show_cape(token, &cape.id)?;
        }
        None => {
            api.hide_cape(token)?;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_launcher::LauncherConfig;
    use ferrite_net::memory::MemoryTransport;
    use ferrite_net::{Client, Method};
    use ferrite_skin::Image;

    use super::*;

    const BASE: &str = "http://services.test";
    const UUID: &str = "069a79f444e94726a5befca90e38aaf5";

    fn png(rgba: [u8; 4]) -> Vec<u8> {
        let mut i = Image::new(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                i.set(x, y, rgba);
            }
        }
        i.encode_png()
    }

    fn setup() -> (tempfile::TempDir, Arc<MemoryTransport>, Launcher) {
        let dir = tempfile::tempdir().unwrap();
        let t = Arc::new(MemoryTransport::new());
        let mut config = LauncherConfig::new(dir.path());
        config.services_url = BASE.into();
        let launcher = Launcher::with_client(config, Client::new(t.clone()));
        (dir, t, launcher)
    }

    fn session() -> Session {
        Session {
            name: "Alex".into(),
            uuid: UUID.into(),
            access_token: "tok".into(),
            user_type: UserType::Msa,
            xuid: None,
            expires_at: None,
        }
    }

    /// A profile showing the skin at `skin_url` (default when `alias` is
    /// set) and the cape `cape`.
    fn profile(skin_url: &str, variant: &str, alias: Option<&str>, cape: Option<&str>) -> Vec<u8> {
        let alias = alias
            .map(|a| format!(r#","alias":"{a}""#))
            .unwrap_or_default();
        let state = |id| {
            if cape == Some(id) {
                "ACTIVE"
            } else {
                "INACTIVE"
            }
        };
        format!(
            r#"{{"id":"{UUID}","name":"Alex",
            "skins":[{{"id":"s","state":"ACTIVE","url":"{skin_url}","variant":"{variant}"{alias}}}],
            "capes":[{{"id":"c1","state":"{}","url":"http://tex.test/c1","alias":"Migrator"}},
                     {{"id":"c2","state":"{}","url":"http://tex.test/c2","alias":"Vanilla"}}]}}"#,
            state("c1"),
            state("c2"),
        )
        .into_bytes()
    }

    fn own(url: &str) -> KeptLook {
        KeptLook {
            skin: KeptSkin::Own {
                png: png([1, 2, 3, 255]),
                model: SkinModel::Slim,
                url: Some(url.into()),
            },
            cape: Some(KeptCape {
                id: "c1".into(),
                name: "Migrator".into(),
            }),
        }
    }

    fn sent(t: &MemoryTransport) -> Vec<(Method, String)> {
        t.requests()
            .iter()
            .filter(|r| r.method != Method::Get)
            .map(|r| (r.method, r.url.trim_start_matches(BASE).to_owned()))
            .collect()
    }

    #[test]
    fn keeps_and_forgets() {
        let (dir, _t, launcher) = setup();
        assert_eq!(kept(&launcher, UUID).unwrap(), None);
        let look = own("http://textures.test/texture/aaa");
        keep(&launcher, UUID, &look).unwrap();
        assert_eq!(kept(&launcher, UUID).unwrap(), Some(look.clone()));
        assert!(dir.path().join(format!("kept-looks/{UUID}.png")).is_file());

        let default = KeptLook {
            skin: KeptSkin::Default,
            cape: None,
        };
        keep(&launcher, UUID, &default).unwrap();
        assert_eq!(kept(&launcher, UUID).unwrap(), Some(default));
        assert!(!dir.path().join(format!("kept-looks/{UUID}.png")).exists());

        forget(&launcher, UUID).unwrap();
        forget(&launcher, UUID).unwrap();
        assert_eq!(kept(&launcher, UUID).unwrap(), None);
        assert!(matches!(
            kept(&launcher, "../accounts"),
            Err(KeepError::BadId(_))
        ));
    }

    #[test]
    fn nothing_is_sent_when_the_look_is_in_place() {
        let (_d, t, launcher) = setup();
        // Without the option, not even the profile is read.
        assert_eq!(put_back(&launcher, &session()).unwrap(), None);
        assert!(t.requests().is_empty());

        keep(&launcher, UUID, &own("http://textures.test/texture/aaa")).unwrap();
        // The address may come back over https; the hash is what counts.
        t.route(
            &format!("{BASE}/minecraft/profile"),
            200,
            profile(
                "https://textures.test/texture/aaa",
                "SLIM",
                None,
                Some("c1"),
            ),
        );
        assert_eq!(
            put_back(&launcher, &session()).unwrap(),
            Some(PutBack::default())
        );
        assert!(sent(&t).is_empty(), "{:?}", sent(&t));

        let mut offline = session();
        offline.user_type = UserType::Legacy;
        assert_eq!(put_back(&launcher, &offline).unwrap(), None);
    }

    #[test]
    fn puts_back_a_changed_skin_and_cape() {
        let (_d, t, launcher) = setup();
        keep(&launcher, UUID, &own("http://textures.test/texture/aaa")).unwrap();
        // Someone chose another skin and cape elsewhere.
        t.route(
            &format!("{BASE}/minecraft/profile"),
            200,
            profile("http://textures.test/texture/bbb", "SLIM", None, Some("c2")),
        );
        // Uploading again gives the picture a new address.
        t.route(
            &format!("{BASE}/minecraft/profile/skins"),
            200,
            profile("http://textures.test/texture/ccc", "SLIM", None, Some("c2")),
        );
        t.route(
            &format!("{BASE}/minecraft/profile/capes/active"),
            200,
            profile("http://textures.test/texture/ccc", "SLIM", None, Some("c1")),
        );
        let done = put_back(&launcher, &session()).unwrap().unwrap();
        assert_eq!(
            done,
            PutBack {
                skin: true,
                cape: true
            }
        );
        assert_eq!(
            sent(&t),
            [
                (Method::Post, "/minecraft/profile/skins".into()),
                (Method::Put, "/minecraft/profile/capes/active".into()),
            ]
        );
        // The new address is kept, so the next launch sends nothing.
        let KeptSkin::Own { url, .. } = kept(&launcher, UUID).unwrap().unwrap().skin else {
            panic!()
        };
        assert_eq!(url.as_deref(), Some("http://textures.test/texture/ccc"));
        // The skin library knows the skin by its new address.
        let skins = crate::flows::skin_library::list(&launcher).unwrap();
        assert_eq!(skins.len(), 1);
        assert!(skins[0].served_at("http://textures.test/texture/ccc"));
    }

    #[test]
    fn the_arm_model_alone_is_a_difference() {
        let (_d, t, launcher) = setup();
        keep(&launcher, UUID, &own("http://textures.test/texture/aaa")).unwrap();
        t.route(
            &format!("{BASE}/minecraft/profile"),
            200,
            profile(
                "http://textures.test/texture/aaa",
                "CLASSIC",
                None,
                Some("c1"),
            ),
        );
        t.route(
            &format!("{BASE}/minecraft/profile/skins"),
            200,
            profile("http://textures.test/texture/aaa", "SLIM", None, Some("c1")),
        );
        let done = put_back(&launcher, &session()).unwrap().unwrap();
        assert_eq!(
            done,
            PutBack {
                skin: true,
                cape: false
            }
        );
    }

    #[test]
    fn puts_back_the_default_skin_and_no_cape() {
        let (_d, t, launcher) = setup();
        let look = KeptLook {
            skin: KeptSkin::Default,
            cape: None,
        };
        keep(&launcher, UUID, &look).unwrap();
        t.route(
            &format!("{BASE}/minecraft/profile"),
            200,
            profile(
                "http://textures.test/texture/bbb",
                "CLASSIC",
                None,
                Some("c1"),
            ),
        );
        t.route(
            &format!("{BASE}/minecraft/profile/skins/active"),
            200,
            profile(
                "http://textures.test/texture/d",
                "CLASSIC",
                Some("STEVE"),
                Some("c1"),
            ),
        );
        t.route(
            &format!("{BASE}/minecraft/profile/capes/active"),
            200,
            profile(
                "http://textures.test/texture/d",
                "CLASSIC",
                Some("STEVE"),
                None,
            ),
        );
        put_back(&launcher, &session()).unwrap().unwrap();
        assert_eq!(
            sent(&t),
            [
                (Method::Delete, "/minecraft/profile/skins/active".into()),
                (Method::Delete, "/minecraft/profile/capes/active".into()),
            ]
        );
        // A default skin already in place is left alone.
        t.route(
            &format!("{BASE}/minecraft/profile"),
            200,
            profile("http://textures.test/texture/e", "SLIM", Some("ALEX"), None),
        );
        let before = sent(&t).len();
        assert_eq!(
            put_back(&launcher, &session()).unwrap(),
            Some(PutBack::default())
        );
        assert_eq!(sent(&t).len(), before);
    }

    #[test]
    fn failures_say_what_happened() {
        let (_d, t, launcher) = setup();
        keep(&launcher, UUID, &own("http://textures.test/texture/aaa")).unwrap();
        t.route(&format!("{BASE}/minecraft/profile"), 401, b"".to_vec());
        assert!(matches!(
            put_back(&launcher, &session()),
            Err(PutBackError::SignInRefused)
        ));

        // A cape that is gone stops only the cape.
        let mut look = own("http://textures.test/texture/aaa");
        look.cape = Some(KeptCape {
            id: "c9".into(),
            name: "Pan".into(),
        });
        keep(&launcher, UUID, &look).unwrap();
        t.route(
            &format!("{BASE}/minecraft/profile"),
            200,
            profile("http://textures.test/texture/bbb", "SLIM", None, None),
        );
        t.route(
            &format!("{BASE}/minecraft/profile/skins"),
            200,
            profile("http://textures.test/texture/aaa", "SLIM", None, None),
        );
        let err = put_back(&launcher, &session()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "the skin was put back, but the cape was not: the account no longer owns the cape Pan"
        );
    }
}
