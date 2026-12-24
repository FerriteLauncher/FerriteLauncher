//! What every flow needs: the launcher configuration, one HTTP client and
//! the secret stores.

use std::path::Path;
use std::sync::Arc;

use ferrite_accounts::{Keychain, TokenStore};
use ferrite_launcher::{
    LAUNCHER_NAME, LAUNCHER_VERSION, Launcher, LauncherConfig, Profile, ProfileStore, QuickPlay,
    TemplateStore,
};
use ferrite_net::Client;

use crate::secrets::{CURSEFORGE_API_KEY, KeychainSecrets, SecretStore};
use crate::settings::{AppSettings, Mirrors};

/// Shared services of one front end. Cheap to clone and `Send + Sync`, so
/// it is handed to every job thread.
///
/// The configuration is a snapshot: when the settings change, the front
/// end builds a new `Services`.
#[derive(Clone)]
pub struct Services {
    inner: Arc<Inner>,
}

struct Inner {
    base: LauncherConfig,
    client: Client,
    tokens: Arc<dyn TokenStore>,
    secrets: Arc<dyn SecretStore>,
}

impl Services {
    /// Services for `base`, with the system keychain for account tokens
    /// and secrets.
    pub fn new(base: LauncherConfig) -> Self {
        Self::with_stores(
            base,
            default_client(),
            Arc::new(Keychain::default()),
            Arc::new(KeychainSecrets::default()),
        )
    }

    /// Services with a custom HTTP client and stores (tests, programs that
    /// must not touch the keychain).
    pub fn with_stores(
        base: LauncherConfig,
        client: Client,
        tokens: Arc<dyn TokenStore>,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                base,
                client,
                tokens,
                secrets,
            }),
        }
    }

    /// The configuration of the desktop app: `settings` on top of the
    /// defaults, mirrors from `FERRITE_*` variables winning over the
    /// file, and the CurseForge API key from the variable or the
    /// keychain. A keychain that cannot be read leaves the key unset.
    pub fn config_from_settings(
        root: &Path,
        settings: &AppSettings,
        env: &Mirrors,
        secrets: &dyn SecretStore,
    ) -> LauncherConfig {
        let mut config = LauncherConfig::new(root);
        settings.apply(&mut config, env);
        config.mod_endpoints.curseforge_api_key = std::env::var("FERRITE_CURSEFORGE_API_KEY")
            .ok()
            .filter(|k| !k.trim().is_empty())
            .or_else(|| secrets.get(CURSEFORGE_API_KEY).ok().flatten());
        config
    }

    /// The same client and stores with another base configuration, for
    /// example after the settings changed.
    pub fn reconfigured(&self, base: LauncherConfig) -> Self {
        Self::with_stores(
            base,
            self.inner.client.clone(),
            self.inner.tokens.clone(),
            self.inner.secrets.clone(),
        )
    }

    pub fn root(&self) -> &Path {
        &self.inner.base.root
    }

    /// The configuration without any profile applied.
    pub fn base_config(&self) -> &LauncherConfig {
        &self.inner.base
    }

    pub fn client(&self) -> &Client {
        &self.inner.client
    }

    pub fn tokens(&self) -> &Arc<dyn TokenStore> {
        &self.inner.tokens
    }

    pub fn secrets(&self) -> &Arc<dyn SecretStore> {
        &self.inner.secrets
    }

    /// A launcher for `config`, sharing this client and token store.
    pub fn launcher_with(&self, config: LauncherConfig) -> Launcher {
        Launcher::with_client(config, self.inner.client.clone())
            .with_token_store(self.inner.tokens.clone())
    }

    /// A launcher with the base configuration (no profile applied).
    pub fn launcher(&self) -> Launcher {
        self.launcher_with(self.inner.base.clone())
    }

    /// A launcher with `profile`'s settings applied (game directory, Java,
    /// memory, arguments, sandbox, mods check, overrides, git history).
    pub fn launcher_for(&self, profile: &Profile) -> Launcher {
        self.launcher_into(profile, None)
    }

    /// Like [`Services::launcher_for`], and the game goes straight to
    /// `quick_play` when it starts.
    pub fn launcher_into(&self, profile: &Profile, quick_play: Option<QuickPlay>) -> Launcher {
        let mut config = self.inner.base.clone();
        config.apply_profile(profile);
        config.quick_play = quick_play;
        // `profile` may have been read before its folder was renamed.
        if let Ok(dir) = self.profiles().game_dir_of(profile) {
            config.game_dir = Some(dir);
        }
        self.launcher_with(config)
    }

    pub fn profiles(&self) -> ProfileStore {
        self.launcher().profiles()
    }

    pub fn templates(&self) -> TemplateStore {
        self.launcher().templates()
    }
}

/// The HTTP client every launcher uses, with the launcher's user agent.
pub fn default_client() -> Client {
    Client::default_with_user_agent(&format!("{LAUNCHER_NAME}/{LAUNCHER_VERSION}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecrets;
    use ferrite_accounts::MemoryStore;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn services_and_launcher_cross_threads() {
        assert_send_sync::<Services>();
        // The play flow moves a launcher into a job thread for a whole
        // game session (the pending git push lives inside it).
        fn assert_send<T: Send>() {}
        assert_send::<Launcher>();
    }

    #[test]
    fn launcher_for_applies_the_profile() {
        let dir = tempfile::tempdir().unwrap();
        let services = Services::with_stores(
            LauncherConfig::new(dir.path()),
            default_client(),
            Arc::new(MemoryStore::new()),
            Arc::new(MemorySecrets::new()),
        );
        let mut p = Profile::new("p", "P", "1.21.1");
        p.max_memory_mb = Some(3072);
        let l = services.launcher_for(&p);
        assert_eq!(l.config().max_memory_mb, Some(3072));
        assert_eq!(services.launcher().config().max_memory_mb, None);
        assert_eq!(services.root(), dir.path());
    }

    #[test]
    fn a_launch_goes_to_the_renamed_folder_or_not_at_all() {
        use crate::flows::play::{PlayTarget, prepare};
        use ferrite_launcher::{LauncherError, ProfileEdit, ProfilesError};

        let dir = tempfile::tempdir().unwrap();
        let mut config = LauncherConfig::new(dir.path());
        config.endpoints.manifest_url = "http://127.0.0.1:9/manifest.json".into();
        let services = Services::with_stores(
            config,
            default_client(),
            Arc::new(MemoryStore::new()),
            Arc::new(MemorySecrets::new()),
        );
        let store = services.profiles();
        // Read before the folder is renamed, as by a window left open.
        let p = store
            .create("P", "1.21.1", &ProfileEdit::default())
            .unwrap();
        let folder = |name: &str| dir.path().join("instances").join(name);
        std::fs::create_dir(folder("p").join("saves")).unwrap();
        let early = services.launcher_for(&p);
        std::fs::rename(folder("p"), folder("renamed")).unwrap();
        assert_eq!(services.launcher_for(&p).game_dir(), folder("renamed"));

        let prepare = |launcher: &Launcher| {
            prepare(
                launcher,
                &PlayTarget::profile(&p),
                &Default::default(),
                &|_| {},
            )
            .unwrap_err()
        };
        assert!(matches!(prepare(&early), LauncherError::FolderRenamed(_)));
        std::fs::remove_dir_all(folder("renamed")).unwrap();
        let e = prepare(&services.launcher_for(&p));
        assert!(matches!(
            e,
            LauncherError::Profiles(ProfilesError::UnknownFolder { .. })
        ));
        assert_eq!(crate::Hint::of(&e), Some(crate::Hint::ChooseFolder));
        assert!(!folder("p").exists(), "no empty folder is made");
    }

    #[test]
    fn curseforge_key_comes_from_the_secret_store() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = MemorySecrets::new();
        secrets.set(CURSEFORGE_API_KEY, "k").unwrap();
        // Only when the variable is not set; tests do not set it.
        if std::env::var_os("FERRITE_CURSEFORGE_API_KEY").is_none() {
            let c = Services::config_from_settings(
                dir.path(),
                &AppSettings::default(),
                &Mirrors::default(),
                &secrets,
            );
            assert_eq!(c.mod_endpoints.curseforge_api_key.as_deref(), Some("k"));
        }
    }
}
