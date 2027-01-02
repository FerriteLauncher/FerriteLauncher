//! Errors as something to show: a title, the causes, and a hint.
//!
//! The hint is a *kind*, not words: the command line turns
//! [`Hint::SignInAgain`] into "run `ferrite login` again", the UI into a
//! "Sign in again" button. That keeps command names out of the UI and
//! buttons out of the command line.

use std::error::Error;

use ferrite_accounts::auth::AuthError;
use ferrite_launcher::{
    LauncherError, ModListError, ModsError, PacksError, ProfilesError, ProviderError,
};

/// What the user can do about a problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hint {
    /// The account's sign-in is gone or expired.
    SignInAgain { account: Option<String> },
    /// No Java of this major version was found and none may be
    /// downloaded.
    ChooseJava { major: u32 },
    /// The profile's version must be installed first.
    InstallFirst,
    /// Git history wants to push, but the remote has no URL.
    AddRemote { remote: String },
    /// CurseForge needs an API key.
    SetCurseForgeKey,
    /// The profile needs a mod loader for this.
    ChooseLoader,
    /// The mods check failed; see the mods.
    FixMods,
    /// Something has to be done on a web page.
    OpenPage { url: String },
    /// There is no account to play with.
    AddAccount,
    /// Playing needs a sign-in that shows the game is owned.
    ConfirmOwnership,
    /// It is not known which folder is the profile's game directory.
    ChooseFolder,
    /// A server only starts once the user agreed to the Minecraft EULA.
    AgreeToEula,
}

impl Hint {
    /// The hint for the first error in `error`'s chain that has one.
    pub fn of(error: &(dyn Error + 'static)) -> Option<Hint> {
        chain(error).find_map(hint_of_one)
    }
}

fn hint_of_one(e: &(dyn Error + 'static)) -> Option<Hint> {
    if let Some(e) = e.downcast_ref::<LauncherError>() {
        return match e {
            LauncherError::SignInAgain(name) => Some(Hint::SignInAgain {
                account: Some(name.clone()),
            }),
            LauncherError::OfflineNeedsOwner | LauncherError::OwnershipNotConfirmed(_) => {
                Some(Hint::ConfirmOwnership)
            }
            LauncherError::NoJava(major) => Some(Hint::ChooseJava { major: *major }),
            LauncherError::NotInstalled(_) => Some(Hint::InstallFirst),
            LauncherError::NoGitRemote(remote) => Some(Hint::AddRemote {
                remote: remote.clone(),
            }),
            LauncherError::NoModLoader(_) => Some(Hint::ChooseLoader),
            LauncherError::ModCheckFailed(_) => Some(Hint::FixMods),
            LauncherError::PackNotDownloadable {
                page_url: Some(url),
                ..
            } => Some(Hint::OpenPage { url: url.clone() }),
            // Transparent: the chain skips the inner error itself.
            LauncherError::Profiles(p) => hint_of_one(p),
            LauncherError::Mods(m) => hint_of_one(m),
            LauncherError::Packs(p) => hint_of_one(p),
            _ => None,
        };
    }
    if let Some(ProfilesError::UnknownFolder { .. }) = e.downcast_ref::<ProfilesError>() {
        return Some(Hint::ChooseFolder);
    }
    match e.downcast_ref::<crate::flows::session::SessionError>() {
        Some(crate::flows::session::SessionError::NoAccount) => return Some(Hint::AddAccount),
        // Transparent: the chain skips the inner error itself.
        Some(crate::flows::session::SessionError::Launcher(l)) => return hint_of_one(l),
        _ => {}
    }
    {
        use crate::flows::appearance::AppearanceError;
        match e.downcast_ref::<AppearanceError>() {
            Some(AppearanceError::Launcher(l)) => return hint_of_one(l),
            Some(AppearanceError::Session(s)) => return hint_of_one(s),
            Some(AppearanceError::SignInRefused(name)) => {
                return Some(Hint::SignInAgain {
                    account: Some(name.clone()),
                });
            }
            _ => {}
        }
    }
    {
        use crate::flows::server::ServerRunError;
        match e.downcast_ref::<ServerRunError>() {
            Some(ServerRunError::EulaNotAccepted) => return Some(Hint::AgreeToEula),
            Some(ServerRunError::ModCheckFailed(_)) => return Some(Hint::FixMods),
            Some(ServerRunError::Launcher(l)) => return hint_of_one(l),
            Some(ServerRunError::Build(_)) | None => {}
        }
    }
    if let Some(AuthError::Expired | AuthError::Declined) = e.downcast_ref::<AuthError>() {
        return Some(Hint::SignInAgain { account: None });
    }
    // Transparent: the chain skips the inner error itself.
    if let Some(ModListError::Mods(m)) = e.downcast_ref::<ModListError>() {
        return hint_of_one(m);
    }
    if let Some(ModsError::NotDownloadable {
        page_url: Some(url),
        ..
    }) = e.downcast_ref::<ModsError>()
    {
        return Some(Hint::OpenPage { url: url.clone() });
    }
    // Mods and packs keep the site's error as a field, not as a source.
    let provider = e
        .downcast_ref::<ProviderError>()
        .or_else(|| match e.downcast_ref::<ModsError>() {
            Some(ModsError::Provider { error, .. }) => Some(error),
            _ => None,
        })
        .or_else(|| match e.downcast_ref::<PacksError>() {
            Some(PacksError::Provider { error, .. }) => Some(error),
            _ => None,
        })
        .or_else(|| match e.downcast_ref::<ModListError>() {
            Some(ModListError::Provider(error)) => Some(error),
            _ => None,
        });
    if let Some(ProviderError::NotConfigured {
        source_name: "CurseForge",
        ..
    }) = provider
    {
        return Some(Hint::SetCurseForgeKey);
    }
    None
}

fn chain<'a>(e: &'a (dyn Error + 'static)) -> impl Iterator<Item = &'a (dyn Error + 'static)> {
    std::iter::successors(Some(e), |e: &&'a (dyn Error + 'static)| (*e).source())
}

/// An error made ready to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The outermost message, e.g. "downloading assets failed".
    pub title: String,
    /// The messages of the causes, outermost first.
    pub causes: Vec<String>,
    pub hint: Option<Hint>,
}

impl Problem {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            causes: Vec::new(),
            hint: None,
        }
    }

    pub fn with_hint(mut self, hint: Hint) -> Self {
        self.hint = Some(hint);
        self
    }

    /// The problem for `error` and its chain of causes. Causes whose text
    /// is already part of the message before them are left out.
    pub fn from_error(error: &(dyn Error + 'static)) -> Self {
        let mut messages = chain(error).map(|e| e.to_string());
        let title = messages.next().unwrap_or_default();
        let mut causes: Vec<String> = Vec::new();
        for m in messages {
            let previous = causes.last().unwrap_or(&title);
            if m.is_empty() || previous.contains(&m) {
                continue;
            }
            causes.push(m);
        }
        Self {
            title,
            causes,
            hint: Hint::of(error),
        }
    }

    /// Title and causes joined like `anyhow`'s `{:#}`.
    pub fn full_text(&self) -> String {
        std::iter::once(self.title.as_str())
            .chain(self.causes.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(": ")
    }
}

impl<E: Error + 'static> From<&E> for Problem {
    fn from(e: &E) -> Self {
        Problem::from_error(e)
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.full_text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, thiserror::Error)]
    #[error("launch failed")]
    struct Outer(#[source] LauncherError);

    #[test]
    fn hints_come_from_anywhere_in_the_chain() {
        let e = Outer(LauncherError::SignInAgain("Steve".into()));
        let p = Problem::from_error(&e);
        assert_eq!(p.title, "launch failed");
        assert_eq!(
            p.hint,
            Some(Hint::SignInAgain {
                account: Some("Steve".into())
            })
        );
        assert_eq!(p.causes.len(), 1);
    }

    #[test]
    fn java_and_install_hints() {
        assert_eq!(
            Hint::of(&LauncherError::NoJava(21)),
            Some(Hint::ChooseJava { major: 21 })
        );
        assert_eq!(
            Hint::of(&LauncherError::NotInstalled("p".into())),
            Some(Hint::InstallFirst)
        );
        assert_eq!(Hint::of(&LauncherError::Cancelled), None);
    }

    #[test]
    fn page_hint_for_mods_kept_on_the_site() {
        let e = LauncherError::Mods(ModsError::NotDownloadable {
            title: "Locked".into(),
            source_name: "CurseForge",
            file_name: "locked.jar".into(),
            page_url: Some("https://example.org/locked".into()),
        });
        assert_eq!(
            Hint::of(&e),
            Some(Hint::OpenPage {
                url: "https://example.org/locked".into()
            })
        );
    }

    #[test]
    fn a_mod_list_without_a_curseforge_key_says_so() {
        let e = LauncherError::ModList(ModListError::Provider(ProviderError::NotConfigured {
            source_name: "CurseForge",
            message: "no key".into(),
        }));
        assert_eq!(Hint::of(&e), Some(Hint::SetCurseForgeKey));
    }

    #[test]
    fn curseforge_key_hint() {
        let e = ProviderError::NotConfigured {
            source_name: "CurseForge",
            message: "no key".into(),
        };
        assert_eq!(Hint::of(&e), Some(Hint::SetCurseForgeKey));
        // As the mod manager reports it, inside a launcher error.
        let e = LauncherError::Mods(ModsError::Provider {
            source_name: "CurseForge",
            error: e,
        });
        assert_eq!(Hint::of(&e), Some(Hint::SetCurseForgeKey));
    }

    #[test]
    fn repeated_cause_text_is_dropped() {
        #[derive(Debug, thiserror::Error)]
        #[error("a: inner")]
        struct A(#[source] B);
        #[derive(Debug, thiserror::Error)]
        #[error("inner")]
        struct B;
        let p = Problem::from_error(&A(B));
        assert!(p.causes.is_empty());
        assert_eq!(p.full_text(), "a: inner");
    }
}
