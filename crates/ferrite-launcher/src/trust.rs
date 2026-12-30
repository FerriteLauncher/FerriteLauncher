//! Makes a game trust the sandbox for encrypted connections.
//!
//! A rule about a path, such as `https://example.com/api`, can only be
//! followed by whoever opens the connection. The sandbox does that for the
//! hosts of such rules, with certificates that an [`Authority`] signs. It is
//! made anew for each start of a game, and only that game trusts it: its Java
//! gets a list of its own of whom to trust, which is Java's usual one and the
//! authority. With [`NetworkRules::keep_https_closed`] there is neither.
//!
//! [`Authority`]: ferrite_sandbox::Authority
//! [`NetworkRules::keep_https_closed`]: ferrite_sandbox::network::NetworkRules::keep_https_closed

use std::path::{Path, PathBuf};

use ferrite_sandbox::{Policy, PrivateDirs};

use crate::{LauncherError, write_fresh};

/// The password of Java's own list. It protects nothing: the list holds no
/// secrets.
const PASSWORD: &str = "changeit";

/// What to write before the game starts.
pub(crate) struct Trusts {
    java_home: PathBuf,
    certificate: String,
    folder: PathBuf,
}

const LIST: &str = "trusted";

/// Have the game of `policy` trust a new authority, if a rule needs one.
pub(crate) fn prepare(policy: &mut Policy, java: &Path) -> Result<Option<Trusts>, LauncherError> {
    let is_needed = policy.network
        && ferrite_confine::can_look_inside()
        && (policy.watch.as_ref()).is_some_and(|w| w.rules.need_a_look_inside());
    if !is_needed {
        return Ok(None);
    }
    let error = |e: std::io::Error| LauncherError::Trust(e.to_string());
    let (Some(authority), Some(watch)) = (
        ferrite_confine::new_authority().map_err(error)?,
        &mut policy.watch,
    ) else {
        return Ok(None);
    };
    let folder = PrivateDirs::new(&policy.game_dir).root;
    let java_home = java.parent().and_then(Path::parent);
    let trusts = Trusts {
        java_home: java_home.unwrap_or(Path::new("/")).to_owned(),
        certificate: authority.certificate.clone(),
        folder: folder.clone(),
    };
    watch.authority = Some(authority);
    let list = folder.join(LIST);
    policy.jvm_args.extend([
        format!("-Djavax.net.ssl.trustStore={}", list.display()),
        format!("-Djavax.net.ssl.trustStorePassword={PASSWORD}"),
    ]);
    Ok(Some(trusts))
}

/// Take away the list that an earlier start left for the game at `game_dir`,
/// whose folders [`ferrite_confine::prepare`] has seen to. That game gets
/// nothing to trust.
pub(crate) fn remove(game_dir: &Path) -> Result<(), LauncherError> {
    match std::fs::remove_file(PrivateDirs::new(game_dir).root.join(LIST)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(LauncherError::Trust(e.to_string()))
        }
        _ => Ok(()),
    }
}

impl Trusts {
    pub(crate) fn write(&self) -> Result<(), LauncherError> {
        let error = |what: &str| {
            let what = what.to_owned();
            move |e: std::io::Error| LauncherError::Trust(format!("{what}: {e}"))
        };
        let usual = ["lib/security/cacerts", "jre/lib/security/cacerts"]
            .iter()
            .map(|p| self.java_home.join(p))
            .find(|p| p.is_file())
            .ok_or_else(|| {
                let home = self.java_home.display();
                LauncherError::Trust(format!("Java in {home} has no list of whom to trust"))
            })?;
        // The tool works on files of the launcher's own: the game could put a
        // link in the place of one of its files meanwhile.
        let work = tempfile::tempdir().map_err(error("a temporary folder"))?;
        let list = work.path().join(LIST);
        let certificate = work.path().join("certificate");
        let bytes = std::fs::read(&usual).map_err(error("Java's list"))?;
        std::fs::write(&list, bytes).map_err(error("the list"))?;
        std::fs::write(&certificate, &self.certificate).map_err(error("the certificate"))?;
        let tool =
            (self.java_home.join("bin")).join(format!("keytool{}", std::env::consts::EXE_SUFFIX));
        let done = ferrite_process::command::command(&tool)
            .args(["-importcert", "-noprompt", "-alias", "ferrite-sandbox"])
            .args(["-storepass", PASSWORD, "-file"])
            .arg(&certificate)
            .arg("-keystore")
            .arg(&list)
            .output()
            .map_err(error("keytool"))?;
        if !done.status.success() {
            let said = String::from_utf8_lossy(&done.stdout);
            return Err(LauncherError::Trust(said.trim().to_owned()));
        }
        let bytes = std::fs::read(&list).map_err(error("the list"))?;
        write_fresh(&self.folder.join(LIST), &bytes).map_err(error("the game's list"))
    }
}
