//! The options for what a game may do, which several commands take.

use clap::Args;
use ferrite_launcher::{
    NetworkAccess, OldSandboxLevel, Protection, SandboxChoice, SandboxSettings, sandbox_support,
};

#[derive(Args, Clone, Copy, Default)]
pub struct SandboxArgs {
    /// Keep your files and other programs from the game: `on` or `off`.
    #[arg(long, value_name = "ON|OFF", value_parser = on_or_off)]
    sandbox_files: Option<bool>,
    /// The network of the game: `allowed` (nothing is in between), `rules`
    /// (it follows the rules, which takes a little time) or `blocked`.
    #[arg(long, value_name = "ALLOWED|RULES|BLOCKED")]
    sandbox_network: Option<NetworkAccess>,
    /// Give the game the account's access token itself. Some mods that
    /// change the skin from inside the game need it; any mod can take it.
    #[arg(long, conflicts_with = "no_real_token")]
    real_token: bool,
    /// Keep the account's access token here and give the game a stand-in.
    #[arg(long)]
    no_real_token: bool,
    /// The files, the network and the token at once, as in older versions:
    /// `off` (nothing is kept from the game), `filesystem` (the files and
    /// the token are) or `strict` (and it has no network).
    #[arg(long, value_name = "LEVEL")]
    sandbox: Option<OldSandboxLevel>,
}

pub fn on_or_off(s: &str) -> Result<bool, String> {
    match s {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(format!("{s:?} is neither `on` nor `off`")),
    }
}

impl SandboxArgs {
    /// What was asked for the network, other than by a level.
    pub fn network(self) -> Option<NetworkAccess> {
        self.sandbox_network
    }

    /// What was asked for of a game that has `before` so far.
    pub fn choice(self, before: &SandboxSettings) -> SandboxChoice {
        let token = (self.real_token || self.no_real_token).then_some(self.real_token);
        let level = self.sandbox.map(|level| {
            // With files that were kept from it already, the token was chosen.
            let kept_real = before.files && before.real_token;
            level.parts(&before.network.rules, kept_real)
        });
        SandboxChoice {
            files: self.sandbox_files,
            network: self.sandbox_network,
            real_token: token,
        }
        .or(level.unwrap_or_default())
    }
}

/// `ferrite sandbox`: what this computer can enforce.
pub fn report() {
    let files = |network| Protection {
        files: true,
        network,
    };
    let network = |network| Protection {
        files: false,
        network,
    };
    let all = [
        ("files", files(NetworkAccess::Allowed)),
        ("network rules", files(NetworkAccess::Rules)),
        ("no network", files(NetworkAccess::Blocked)),
        (
            "network rules, with open files",
            network(NetworkAccess::Rules),
        ),
        (
            "no network, with open files",
            network(NetworkAccess::Blocked),
        ),
    ];
    for (name, protects) in all {
        let s = sandbox_support(protects);
        let state = if s.available {
            "available"
        } else {
            "not available"
        };
        println!("{name}: {state}: {}", s.mechanism);
        for m in &s.missing {
            println!("    not protected: {m}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_levels_and_single_settings() {
        let choice = |sandbox, args: SandboxArgs, before: &SandboxSettings| {
            let args = SandboxArgs { sandbox, ..args };
            let mut settings = before.clone();
            args.choice(before).apply(&mut settings);
            settings
        };
        let level = |l: &str| Some(l.parse().unwrap());
        let open = SandboxSettings::default();
        let none = SandboxArgs::default();
        assert!(none.choice(&open).is_empty());
        assert_eq!(
            choice(level("filesystem"), none, &open),
            SandboxSettings::recommended()
        );
        let strict = choice(level("strict"), none, &open);
        assert!(strict.files && strict.blocks_network() && !strict.real_token);
        assert_eq!(choice(level("off"), none, &strict), open);
        // One of its own counts more than the level.
        let real = SandboxArgs {
            real_token: true,
            ..none
        };
        let given = choice(level("filesystem"), real, &open);
        assert!(given.files && given.real_token);
        assert!(choice(level("strict"), none, &given).real_token);
        // Each alone leaves the others.
        let rules = SandboxArgs {
            sandbox_network: Some(NetworkAccess::Rules),
            ..none
        };
        let rules = choice(None, rules, &open);
        assert!(!rules.files && rules.real_token);
        assert_eq!(rules.network.access, NetworkAccess::Rules);
    }
}
