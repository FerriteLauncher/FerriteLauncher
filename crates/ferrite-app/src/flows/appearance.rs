//! An account's skin and cape: read them with their pictures, and change
//! them.
//!
//! Only Microsoft accounts have a skin and capes kept by Minecraft
//! services. An offline player always gets one of the game's default
//! skins, picked from the UUID the game derives from the name, and no
//! cape; that cannot be changed without a mod, so for offline accounts
//! there is only [`OfflineLook`] to show.

use std::path::PathBuf;

use ferrite_accounts::Account;
use ferrite_launcher::{Launcher, LauncherError};
use ferrite_skin::{
    ApiError, Cape, CapeTexture, DefaultSkin, Profile, ProfileApi, SkinModel, SkinTexture,
    TextureError,
};

use crate::flows::kept_look::{self, KeepError};
use crate::flows::session::{self, SessionError};
use crate::flows::skin_library::{self, Sighting};

#[derive(Debug, thiserror::Error)]
pub enum AppearanceError {
    #[error("no account {0:?}")]
    UnknownAccount(String),
    #[error("{0} is an offline account; only Microsoft accounts have a skin and capes to change")]
    Offline(String),
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error(transparent)]
    Launcher(#[from] LauncherError),
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error("{what}")]
    Picture {
        what: String,
        #[source]
        source: TextureError,
    },
    #[error("cannot read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// Minecraft services refused the stored access token.
    #[error("Minecraft services did not accept the sign-in of {0}")]
    SignInRefused(String),
    /// The skin step of a change worked, the cape step did not.
    #[error("the skin was changed, but the cape was not: {0}")]
    CapeAfterSkin(#[source] ApiError),
    /// The change was saved, but the look kept for every launch could not
    /// follow it.
    #[error("the change was saved, but could not be kept for the next launches: {0}")]
    KeepAfterChange(#[source] KeepError),
}

/// A Microsoft account's skin and capes as Minecraft services have them.
#[derive(Debug, Clone)]
pub struct Look {
    pub profile: Profile,
    /// The picture of the skin in use, if it could be fetched.
    pub skin: Option<SkinTexture>,
    /// The file of that picture as Minecraft services keep it, for
    /// uploading it again with the other arm model.
    pub skin_png: Option<Vec<u8>>,
    /// The arm model of the skin in use.
    pub model: SkinModel,
    /// The game's own skin is in use (no uploaded one), with its name.
    pub default_name: Option<String>,
    /// Every owned cape with its picture, if that could be fetched.
    pub capes: Vec<(Cape, Option<CapeTexture>)>,
    /// Pictures that could not be fetched, as messages.
    pub missing: Vec<String>,
    /// The id of the skin in use in the skin library, when it is an own
    /// skin (see [`skin_library`]).
    pub library_id: Option<String>,
    /// Why the skins shown could not be put in the skin library.
    pub library_problem: Option<String>,
}

impl Look {
    /// The id of the cape shown, if any.
    pub fn active_cape(&self) -> Option<&str> {
        self.profile.active_cape().map(|c| c.id.as_str())
    }
}

/// What an offline account looks like in the game.
#[derive(Debug, Clone)]
pub struct OfflineLook {
    pub name: String,
    pub skin: DefaultSkin,
    /// The picture, read from an installed client jar (1.19.3 or newer);
    /// `None` when there is none.
    pub texture: Option<SkinTexture>,
}

/// Either kind of account.
#[derive(Debug, Clone)]
pub enum AccountLook {
    Microsoft(Look),
    Offline(OfflineLook),
}

/// Read the look of the stored account `id_or_name`.
pub fn load(launcher: &Launcher, id_or_name: &str) -> Result<AccountLook, AppearanceError> {
    match find(launcher, id_or_name)? {
        Account::Offline { name } => Ok(AccountLook::Offline(offline_look(launcher, &name))),
        account @ Account::Microsoft { .. } => {
            let (api, token) = signed_in(launcher, &account)?;
            let profile = api
                .profile(&token)
                .map_err(|e| sign_in_error(e, &account))?;
            let mut look = look(&api, profile);
            record(launcher, &account, &api, &mut look, None);
            Ok(AccountLook::Microsoft(look))
        }
    }
}

/// The skin part of a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkinChange {
    /// Upload this picture with this arm model.
    Upload { png: Vec<u8>, model: SkinModel },
    /// Go back to the game's default skin.
    Reset,
}

/// The cape part of a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapeChange {
    Show(String),
    Hide,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    pub skin: Option<SkinChange>,
    pub cape: Option<CapeChange>,
}

impl Change {
    pub fn is_empty(&self) -> bool {
        self.skin.is_none() && self.cape.is_none()
    }
}

/// Read and check a skin file to upload.
pub fn read_skin_file(path: &std::path::Path) -> Result<(Vec<u8>, SkinTexture), AppearanceError> {
    let png = std::fs::read(path).map_err(|source| AppearanceError::Read {
        path: path.to_owned(),
        source,
    })?;
    let texture = SkinTexture::from_png(&png).map_err(|source| AppearanceError::Picture {
        what: path.display().to_string(),
        source,
    })?;
    Ok((png, texture))
}

/// Apply `change` to the Microsoft account `id_or_name`: the skin first,
/// then the cape. Returns the new look.
pub fn apply(
    launcher: &Launcher,
    id_or_name: &str,
    change: &Change,
) -> Result<Look, AppearanceError> {
    let account = find(launcher, id_or_name)?;
    if let Account::Offline { name } = &account {
        return Err(AppearanceError::Offline(name.clone()));
    }
    if let Some(SkinChange::Upload { png, .. }) = &change.skin {
        // Minecraft services check too, but a clear message before
        // anything is sent is better.
        SkinTexture::from_png(png).map_err(|source| AppearanceError::Picture {
            what: "the skin".into(),
            source,
        })?;
    }
    let (api, token) = signed_in(launcher, &account)?;
    let mut profile = None;
    if let Some(skin) = &change.skin {
        let p = match skin {
            SkinChange::Upload { png, model } => api.upload_skin(&token, *model, png),
            SkinChange::Reset => api.reset_skin(&token),
        };
        profile = Some(p.map_err(|e| sign_in_error(e, &account))?);
    }
    if let Some(cape) = &change.cape {
        let p = match cape {
            CapeChange::Show(id) => api.show_cape(&token, id),
            CapeChange::Hide => api.hide_cape(&token),
        };
        profile = Some(match p {
            Ok(p) => p,
            Err(e) if change.skin.is_some() => return Err(AppearanceError::CapeAfterSkin(e)),
            Err(e) => return Err(sign_in_error(e, &account)),
        });
    }
    let profile = match profile {
        Some(p) => p,
        None => api
            .profile(&token)
            .map_err(|e| sign_in_error(e, &account))?,
    };
    let mut look = look(&api, profile);
    let uploaded = match &change.skin {
        Some(SkinChange::Upload { png, .. }) => Some(png.as_slice()),
        _ => None,
    };
    record(launcher, &account, &api, &mut look, uploaded);
    kept_look::follow(launcher, &account.id(), &look, uploaded)
        .map_err(AppearanceError::KeepAfterChange)?;
    Ok(look)
}

fn find(launcher: &Launcher, id_or_name: &str) -> Result<Account, AppearanceError> {
    launcher
        .load_accounts()?
        .find(Some(id_or_name))
        .cloned()
        .ok_or_else(|| AppearanceError::UnknownAccount(id_or_name.to_owned()))
}

/// The profile calls with a fresh access token (refreshed and saved if it
/// had expired).
fn signed_in(
    launcher: &Launcher,
    account: &Account,
) -> Result<(ProfileApi, String), AppearanceError> {
    let session = session::of_account(launcher, Some(&account.id()))?;
    let api = ProfileApi::new(launcher.client().clone(), &launcher.config().services_url);
    Ok((api, session.access_token))
}

/// A refused token means the stored sign-in no longer works.
fn sign_in_error(e: ApiError, account: &Account) -> AppearanceError {
    match e {
        ApiError::Unauthorized => AppearanceError::SignInRefused(account.name().to_owned()),
        e => e.into(),
    }
}

fn look(api: &ProfileApi, profile: Profile) -> Look {
    let mut missing = Vec::new();
    let active = profile.active_skin().cloned();
    let fetched = active.as_ref().and_then(|s| {
        match api
            .texture(&s.url)
            .map_err(|e| e.to_string())
            .and_then(|png| {
                SkinTexture::from_png(&png)
                    .map(|t| (t, png))
                    .map_err(|e| e.to_string())
            }) {
            Ok(t) => Some(t),
            Err(e) => {
                missing.push(format!("the skin picture: {e}"));
                None
            }
        }
    });
    let (skin, skin_png) = match fetched {
        Some((t, png)) => (Some(t), Some(png)),
        None => (None, None),
    };
    let capes = profile
        .capes
        .iter()
        .map(|c| {
            let picture = api
                .texture(&c.url)
                .map_err(|e| e.to_string())
                .and_then(|png| CapeTexture::from_png(&png).map_err(|e| e.to_string()));
            match picture {
                Ok(t) => (c.clone(), Some(t)),
                Err(e) => {
                    missing.push(format!("the {} cape picture: {e}", c.name()));
                    (c.clone(), None)
                }
            }
        })
        .collect();
    Look {
        model: active.as_ref().map(|s| s.model()).unwrap_or_default(),
        default_name: active
            .as_ref()
            .and_then(|s| s.alias.as_deref())
            .map(title_case),
        skin,
        skin_png,
        capes,
        missing,
        library_id: None,
        library_problem: None,
        profile,
    }
}

/// Put the account's own skins that Minecraft services list into the
/// skin library: the one in use, with `uploaded` when it was just sent,
/// and any other they still list. Minecraft services keep no history, so
/// this is how earlier skins get into the library. A failure leaves the
/// look as it is, with why in [`Look::library_problem`].
fn record(
    launcher: &Launcher,
    account: &Account,
    api: &ProfileApi,
    look: &mut Look,
    uploaded: Option<&[u8]>,
) {
    let active = look.profile.active_skin().map(|s| s.id.clone());
    let skins: Vec<_> = look
        .profile
        .skins
        .iter()
        // The game's own skins have a name and are always there.
        .filter(|s| s.alias.is_none())
        .cloned()
        .collect();
    for skin in skins {
        let in_use = active.as_deref() == Some(skin.id.as_str());
        let result = (|| {
            let fetched;
            let png = if in_use {
                look.skin_png.as_deref()
            } else if skin_library::knows(launcher, &skin.url)? {
                None
            } else {
                // A skin listed but not in use: fetch it once. One that
                // cannot be fetched is left out.
                fetched = api.texture(&skin.url).ok();
                fetched.as_deref()
            };
            skin_library::remember(
                launcher,
                &Sighting {
                    account_id: &account.id(),
                    account: &look.profile.name,
                    url: &skin.url,
                    model: skin.model(),
                    png,
                    uploaded: if in_use { uploaded } else { None },
                    in_use,
                },
            )
        })();
        match result {
            Ok(Some(entry)) if in_use => look.library_id = Some(entry.id),
            Ok(_) => {}
            Err(e) => {
                look.library_problem.get_or_insert_with(|| e.to_string());
            }
        }
    }
}

fn title_case(alias: &str) -> String {
    let lower = alias.to_ascii_lowercase();
    let mut c = lower.chars();
    c.next()
        .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
        .unwrap_or_default()
}

/// The default skin of an offline player named `name`, with its picture
/// from the newest installed client jar that has it.
pub fn offline_look(launcher: &Launcher, name: &str) -> OfflineLook {
    let (skin, texture) = default_skin(launcher, &ferrite_accounts::auth::offline_uuid(name))
        .expect("offline UUIDs are UUIDs");
    OfflineLook {
        name: name.to_owned(),
        skin,
        texture,
    }
}

/// The default skin the game gives the player with `uuid`, with its
/// picture when an installed client jar has it. `None` when `uuid` is no
/// UUID.
pub fn default_skin(launcher: &Launcher, uuid: &str) -> Option<(DefaultSkin, Option<SkinTexture>)> {
    let skin = DefaultSkin::for_uuid(uuid)?;
    Some((skin, default_texture(launcher, &skin)))
}

/// `skin`'s picture from an installed client jar, newest jar first.
fn default_texture(launcher: &Launcher, skin: &DefaultSkin) -> Option<SkinTexture> {
    let layout = ferrite_paths::Layout::new(launcher.config().root.clone());
    let mut jars: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(layout.versions_dir())
        .ok()?
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_string_lossy().into_owned();
            let jar = layout.version_jar(&id);
            let time = jar.metadata().ok()?.modified().ok()?;
            Some((time, jar))
        })
        .collect();
    jars.sort_by_key(|a| std::cmp::Reverse(a.0));
    jars.iter().find_map(|(_, path)| {
        let mut jar = ferrite_jar::Jar::open(path).ok()?;
        let png = jar.read_limited(&skin.jar_path(), 1 << 20).ok()?;
        SkinTexture::from_png(&png).ok()
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::sync::Arc;

    use ferrite_accounts::{Accounts, MemoryStore, MicrosoftProfile, TokenStore, Tokens};
    use ferrite_launcher::LauncherConfig;
    use ferrite_net::memory::MemoryTransport;
    use ferrite_net::{Body, Client, Method};
    use ferrite_skin::Image;

    use super::*;

    const BASE: &str = "http://services.test";

    fn png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut i = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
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
        let tokens = Arc::new(MemoryStore::new());
        let launcher =
            Launcher::with_client(config, Client::new(t.clone())).with_token_store(tokens.clone());
        let mut accounts = Accounts::default();
        accounts.upsert(Account::Offline {
            name: "Steve".into(),
        });
        let ms = Account::Microsoft {
            session: MicrosoftProfile {
                name: "Alex".into(),
                uuid: "069a79f444e94726a5befca90e38aaf5".into(),
                xuid: None,
                expires_at: Some(u64::MAX / 2),
            },
            client_id: "c".into(),
            ownership_service: None,
        };
        tokens
            .save(
                &ms.id(),
                &Tokens {
                    access_token: "tok".into(),
                    refresh_token: None,
                },
            )
            .unwrap();
        accounts.upsert(ms);
        launcher.save_accounts(&accounts).unwrap();
        (dir, t, launcher)
    }

    fn profile(skin_state: &str, cape_state: &str) -> Vec<u8> {
        format!(
            r#"{{"id":"069a79f444e94726a5befca90e38aaf5","name":"Alex",
            "skins":[{{"id":"s","state":"{skin_state}","url":"http://tex.test/skin","variant":"SLIM","alias":"ALEX"}}],
            "capes":[{{"id":"c1","state":"{cape_state}","url":"http://tex.test/cape","alias":"Migrator"}},
                     {{"id":"c2","state":"INACTIVE","url":"http://tex.test/broken"}}]}}"#
        )
        .into_bytes()
    }

    #[test]
    fn loads_a_microsoft_look_with_pictures() {
        let (_d, t, launcher) = setup();
        t.route(
            &format!("{BASE}/minecraft/profile"),
            200,
            profile("ACTIVE", "ACTIVE"),
        );
        t.route("http://tex.test/skin", 200, png(64, 64, [1, 2, 3, 255]));
        t.route("http://tex.test/cape", 200, png(64, 32, [4, 5, 6, 255]));
        t.route("http://tex.test/broken", 200, b"no".to_vec());
        let AccountLook::Microsoft(look) = load(&launcher, "alex").unwrap() else {
            panic!()
        };
        assert_eq!(look.model, SkinModel::Slim);
        assert_eq!(look.default_name.as_deref(), Some("Alex"));
        assert!(look.skin.is_some());
        assert_eq!(look.skin_png, Some(png(64, 64, [1, 2, 3, 255])));
        assert_eq!(look.active_cape(), Some("c1"));
        assert!(look.capes[0].1.is_some());
        assert!(look.capes[1].1.is_none());
        assert_eq!(look.missing.len(), 1, "{:?}", look.missing);
        let auth = &t.requests()[0].headers;
        assert!(auth.contains(&("Authorization".into(), "Bearer tok".into())));
    }

    #[test]
    fn applies_skin_then_cape() {
        let (_d, t, launcher) = setup();
        t.route(
            &format!("{BASE}/minecraft/profile/skins"),
            200,
            profile("ACTIVE", "ACTIVE"),
        );
        t.route(
            &format!("{BASE}/minecraft/profile/capes/active"),
            200,
            profile("ACTIVE", "INACTIVE"),
        );
        let change = Change {
            skin: Some(SkinChange::Upload {
                png: png(64, 64, [9, 9, 9, 255]),
                model: SkinModel::Classic,
            }),
            cape: Some(CapeChange::Hide),
        };
        let look = apply(&launcher, "Alex", &change).unwrap();
        assert_eq!(look.active_cape(), None);
        let methods: Vec<_> = t
            .requests()
            .iter()
            .filter(|r| r.url.starts_with(BASE))
            .map(|r| r.method)
            .collect();
        assert_eq!(methods, [Method::Post, Method::Delete]);
        assert!(matches!(t.requests()[0].body, Body::Raw { .. }));
    }

    #[test]
    fn a_kept_look_follows_changes_saved_here() {
        use crate::flows::kept_look::{self, KeptLook, KeptSkin};
        let (_d, t, launcher) = setup();
        let id = "069a79f444e94726a5befca90e38aaf5";
        // The answer names a default skin; give it an own skin instead.
        let own = String::from_utf8(profile("ACTIVE", "ACTIVE"))
            .unwrap()
            .replace(r#","alias":"ALEX""#, "");
        t.route(&format!("{BASE}/minecraft/profile/skins"), 200, own);
        t.route("http://tex.test/skin", 500, b"".to_vec());
        let upload = |rgba| Change {
            skin: Some(SkinChange::Upload {
                png: png(64, 64, rgba),
                model: SkinModel::Classic,
            }),
            cape: None,
        };
        // Without the option nothing is kept.
        apply(&launcher, "Alex", &upload([9, 9, 9, 255])).unwrap();
        assert_eq!(kept_look::kept(&launcher, id).unwrap(), None);

        kept_look::keep(
            &launcher,
            id,
            &KeptLook {
                skin: KeptSkin::Default,
                cape: None,
            },
        )
        .unwrap();
        // The picture could not be fetched back, so the one sent is kept.
        apply(&launcher, "Alex", &upload([8, 8, 8, 255])).unwrap();
        let kept = kept_look::kept(&launcher, id).unwrap().unwrap();
        assert_eq!(
            kept.skin,
            KeptSkin::Own {
                png: png(64, 64, [8, 8, 8, 255]),
                model: SkinModel::Slim,
                url: Some("http://tex.test/skin".into()),
            }
        );
        assert_eq!(kept.cape.unwrap().id, "c1");
    }

    #[test]
    fn own_skins_shown_go_into_the_library() {
        let (_d, t, launcher) = setup();
        // In use: an own skin. Also listed: an earlier own skin and a
        // default one, which stays out.
        let body = r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Alex",
            "skins":[{"id":"s1","state":"ACTIVE","url":"http://tex.test/aaa","variant":"SLIM"},
                     {"id":"s2","state":"INACTIVE","url":"http://tex.test/bbb","variant":"CLASSIC"},
                     {"id":"s3","state":"INACTIVE","url":"http://tex.test/ccc","alias":"STEVE"}],
            "capes":[]}"#;
        t.route(
            &format!("{BASE}/minecraft/profile"),
            200,
            body.as_bytes().to_vec(),
        );
        t.route("http://tex.test/aaa", 200, png(64, 64, [1, 1, 1, 255]));
        t.route("http://tex.test/bbb", 200, png(64, 64, [2, 2, 2, 255]));
        t.route("http://tex.test/ccc", 200, png(64, 64, [3, 3, 3, 255]));
        let AccountLook::Microsoft(look) = load(&launcher, "Alex").unwrap() else {
            panic!()
        };
        assert!(look.library_problem.is_none(), "{:?}", look.library_problem);
        let skins = skin_library::list(&launcher).unwrap();
        assert_eq!(skins.len(), 2);
        let in_use = skins
            .iter()
            .find(|s| Some(&s.id) == look.library_id.as_ref())
            .unwrap();
        assert_eq!(in_use.model, SkinModel::Slim);
        assert_eq!(in_use.seen[0].account, "Alex");
        assert!(skins.iter().any(|s| s.served_at("http://tex.test/bbb")));

        // Read again, the earlier skin is known by its address and not
        // fetched again.
        let fetches = |t: &MemoryTransport| {
            t.requests()
                .iter()
                .filter(|r| r.url == "http://tex.test/bbb")
                .count()
        };
        let before = fetches(&t);
        load(&launcher, "Alex").unwrap();
        assert_eq!(fetches(&t), before);
        assert_eq!(skin_library::list(&launcher).unwrap().len(), 2);
    }

    #[test]
    fn a_skin_chosen_from_the_library_stays_one_entry() {
        let (_d, t, launcher) = setup();
        let mine =
            skin_library::add(&launcher, &png(64, 64, [4, 4, 4, 255]), Some("Mine"), None).unwrap();
        // Minecraft services serve the upload as a slightly other file.
        let own = String::from_utf8(profile("ACTIVE", "ACTIVE"))
            .unwrap()
            .replace(r#","alias":"ALEX""#, "");
        t.route(&format!("{BASE}/minecraft/profile/skins"), 200, own);
        t.route("http://tex.test/skin", 200, png(64, 64, [4, 4, 5, 255]));
        t.route("http://tex.test/cape", 200, png(64, 32, [4, 5, 6, 255]));
        let (picture, _) = skin_library::picture(&launcher, &mine.id).unwrap();
        let look = apply(
            &launcher,
            "Alex",
            &Change {
                skin: Some(SkinChange::Upload {
                    png: picture,
                    model: SkinModel::Slim,
                }),
                cape: None,
            },
        )
        .unwrap();
        assert_eq!(look.library_id.as_deref(), Some(mine.id.as_str()));
        let skins = skin_library::list(&launcher).unwrap();
        assert_eq!(skins.len(), 1);
        assert_eq!(skins[0].name.as_deref(), Some("Mine"));
        assert_eq!(skins[0].seen[0].account, "Alex");
    }

    #[test]
    fn refuses_bad_pictures_and_offline_accounts_before_sending() {
        let (_d, t, launcher) = setup();
        let change = Change {
            skin: Some(SkinChange::Upload {
                png: png(32, 32, [0; 4]),
                model: SkinModel::Classic,
            }),
            cape: None,
        };
        assert!(matches!(
            apply(&launcher, "Alex", &change),
            Err(AppearanceError::Picture {
                source: TextureError::SkinSize(32, 32),
                ..
            })
        ));
        assert!(matches!(
            apply(&launcher, "Steve", &Change::default()),
            Err(AppearanceError::Offline(_))
        ));
        assert!(t.requests().is_empty());
    }

    #[test]
    fn failures_name_what_happened() {
        let (_d, t, launcher) = setup();
        t.route(&format!("{BASE}/minecraft/profile"), 401, b"".to_vec());
        let err = load(&launcher, "Alex").unwrap_err();
        assert!(matches!(err, AppearanceError::SignInRefused(ref n) if n == "Alex"));
        assert_eq!(
            crate::Hint::of(&err),
            Some(crate::Hint::SignInAgain {
                account: Some("Alex".into())
            })
        );
        t.route(
            &format!("{BASE}/minecraft/profile/skins/active"),
            200,
            profile("ACTIVE", "ACTIVE"),
        );
        t.route(
            &format!("{BASE}/minecraft/profile/capes/active"),
            400,
            br#"{"errorMessage":"profile does not own cape"}"#.to_vec(),
        );
        let change = Change {
            skin: Some(SkinChange::Reset),
            cape: Some(CapeChange::Show("x".into())),
        };
        let err = apply(&launcher, "Alex", &change).unwrap_err();
        assert_eq!(
            err.to_string(),
            "the skin was changed, but the cape was not: Minecraft services refused the change: profile does not own cape"
        );
    }

    #[test]
    fn offline_accounts_get_their_default_skin_from_a_client_jar() {
        let (dir, _t, launcher) = setup();
        let AccountLook::Offline(look) = load(&launcher, "Steve").unwrap() else {
            panic!()
        };
        // floorMod(UUID "OfflinePlayer:Steve".hashCode(), 18).
        let expected =
            DefaultSkin::for_uuid(&ferrite_accounts::auth::offline_uuid("Steve")).unwrap();
        assert_eq!(look.skin, expected);
        // Java: Math.floorMod(UUID.nameUUIDFromBytes("OfflinePlayer:Steve").hashCode(), 18) = 11.
        assert_eq!(
            (expected.character, expected.model),
            ("efe", SkinModel::Classic)
        );
        assert!(look.texture.is_none());

        let jar_path = dir.path().join("versions/1.21.1/1.21.1.jar");
        std::fs::create_dir_all(jar_path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&jar_path).unwrap());
        zip.start_file(
            expected.jar_path(),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(&png(64, 64, [7, 7, 7, 255])).unwrap();
        zip.finish().unwrap();
        let look = offline_look(&launcher, "Steve");
        assert_eq!(look.texture.unwrap().image().get(8, 8), [7, 7, 7, 255]);
    }
}
