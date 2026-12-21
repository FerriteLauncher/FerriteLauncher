//! `ferrite skin ...` and `ferrite cape ...`: the skin and cape of a
//! Microsoft account, and pictures of how a skin looks.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use ferrite_app::flows::appearance::{
    self, AccountLook, CapeChange, Change, Look, OfflineLook, SkinChange,
};
use ferrite_app::flows::kept_look::{self, KeptLook, KeptSkin};
use ferrite_app::flows::skin_library::{self, LibrarySkin};
use ferrite_launcher::{Launcher, LauncherConfig};
use ferrite_skin::{CapeTexture, Scene, SkinModel};

#[derive(Subcommand)]
pub enum SkinAction {
    /// Show the account's skin and capes.
    Show {
        #[command(flatten)]
        account: AccountArg,
    },
    /// Use a skin file (PNG, 64 x 64 or 64 x 32). Without a file, upload
    /// the current skin again with the arm model given by --model.
    Set {
        file: Option<PathBuf>,
        /// Arm width: classic (4 pixels) or slim (3 pixels). With a file
        /// the default is classic; without one, it is required.
        #[arg(long, value_enum)]
        model: Option<ModelArg>,
        #[command(flatten)]
        account: AccountArg,
    },
    /// Use a skin from the skin library, by name or id (see `ferrite skin
    /// library`).
    Use {
        skin: String,
        /// Arm width (default: the one the library has for it).
        #[arg(long, value_enum)]
        model: Option<ModelArg>,
        #[command(flatten)]
        account: AccountArg,
    },
    /// The skin library: skins added to choose from later, and the skins
    /// Minecraft services showed on your accounts while Ferrite read them.
    Library {
        #[command(subcommand)]
        action: Option<LibraryAction>,
    },
    /// Go back to the game's default skin.
    Reset {
        #[command(flatten)]
        account: AccountArg,
    },
    /// Put the account's skin and cape as they are now back before every
    /// launch, when something else changed them. Changes saved with
    /// Ferrite later are kept instead. With --off, stop.
    Keep {
        /// Stop putting a skin and cape back.
        #[arg(long)]
        off: bool,
        #[command(flatten)]
        account: AccountArg,
    },
    /// Draw the player with a skin and save the picture as PNG: a skin
    /// file, or the account's current skin and cape.
    Preview {
        /// Skin file to draw instead of the account's skin.
        file: Option<PathBuf>,
        /// Where to save the picture.
        #[arg(long, short)]
        out: PathBuf,
        /// Arm width (default: the account's, or classic for a file).
        #[arg(long, value_enum)]
        model: Option<ModelArg>,
        /// Cape file to draw (64 x 32 PNG).
        #[arg(long, conflicts_with = "no_cape")]
        cape: Option<PathBuf>,
        /// Draw no cape.
        #[arg(long)]
        no_cape: bool,
        /// Turn in degrees: 0 shows the front, 180 the back.
        #[arg(long, default_value_t = ferrite_skin::render::FRONT_YAW, allow_negative_numbers = true)]
        yaw: f32,
        /// Tilt in degrees: positive looks from above.
        #[arg(long, default_value_t = ferrite_skin::render::DEFAULT_PITCH, allow_negative_numbers = true)]
        pitch: f32,
        /// Height of the picture in pixels.
        #[arg(long, default_value_t = 400)]
        height: u32,
        #[command(flatten)]
        account: AccountArg,
    },
}

#[derive(Subcommand)]
pub enum LibraryAction {
    /// List the skins in the library (default).
    List,
    /// Add skin files (PNG, 64 x 64 or 64 x 32), named after the file.
    Add {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Name to give the skin (one file only).
        #[arg(long)]
        name: Option<String>,
        /// Arm width (default: guessed from the picture).
        #[arg(long, value_enum)]
        model: Option<ModelArg>,
    },
    /// Give a skin another name.
    Rename { skin: String, name: String },
    /// Take a skin out of the library. No account's skin changes.
    Remove { skin: String },
}

#[derive(Subcommand)]
pub enum CapeAction {
    /// List the capes the account owns (default).
    List {
        #[command(flatten)]
        account: AccountArg,
    },
    /// Show an owned cape, by name or id.
    Use {
        cape: String,
        #[command(flatten)]
        account: AccountArg,
    },
    /// Show no cape.
    Hide {
        #[command(flatten)]
        account: AccountArg,
    },
}

#[derive(Args, Default)]
pub struct AccountArg {
    /// Account (default: the selected one).
    #[arg(long)]
    account: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ModelArg {
    Classic,
    Slim,
}

impl From<ModelArg> for SkinModel {
    fn from(m: ModelArg) -> Self {
        match m {
            ModelArg::Classic => SkinModel::Classic,
            ModelArg::Slim => SkinModel::Slim,
        }
    }
}

pub fn run_skin(cfg: LauncherConfig, action: SkinAction) -> Result<()> {
    let launcher = Launcher::new(cfg);
    match action {
        SkinAction::Show { account } => {
            let id = account_id(&launcher, &account)?;
            let look = appearance::load(&launcher, &id)?;
            print_look(&look);
            if let AccountLook::Microsoft(_) = look {
                print_kept(&launcher, &id)?;
            }
            Ok(())
        }
        SkinAction::Keep { off, account } => {
            let id = account_id(&launcher, &account)?;
            if off {
                kept_look::forget(&launcher, &id)?;
                println!("Ferrite no longer puts a skin and cape back before launches.");
                return Ok(());
            }
            let look = microsoft_look(&launcher, &id)?;
            kept_look::keep(&launcher, &id, &KeptLook::from_look(&look, None)?)?;
            print_kept(&launcher, &id)
        }
        SkinAction::Set {
            file,
            model,
            account,
        } => {
            let id = account_id(&launcher, &account)?;
            let (png, model) = match file {
                Some(path) => {
                    let (png, _) = appearance::read_skin_file(&path)?;
                    (png, model.map(SkinModel::from).unwrap_or_default())
                }
                None => {
                    let Some(model) = model else {
                        bail!("give a skin file, or --model to change the arms of the current skin")
                    };
                    let look = microsoft_look(&launcher, &id)?;
                    let png = look
                        .skin_png
                        .context("the current skin picture could not be fetched")?;
                    (png, model.into())
                }
            };
            let change = Change {
                skin: Some(SkinChange::Upload { png, model }),
                cape: None,
            };
            let look = appearance::apply(&launcher, &id, &change)?;
            println!("Skin changed.");
            print_look(&AccountLook::Microsoft(look));
            print_kept_note(&launcher, &id);
            Ok(())
        }
        SkinAction::Use {
            skin,
            model,
            account,
        } => {
            let id = account_id(&launcher, &account)?;
            let skins = skin_library::list(&launcher)?;
            let chosen = skin_library::find(&skins, &skin)?;
            let (png, _) = skin_library::picture(&launcher, &chosen.id)?;
            let change = Change {
                skin: Some(SkinChange::Upload {
                    png,
                    model: model.map(SkinModel::from).unwrap_or(chosen.model),
                }),
                cape: None,
            };
            let look = appearance::apply(&launcher, &id, &change)?;
            println!("Skin changed to {}.", skin_label(chosen));
            print_look(&AccountLook::Microsoft(look));
            print_kept_note(&launcher, &id);
            Ok(())
        }
        SkinAction::Library { action } => {
            run_library(&launcher, action.unwrap_or(LibraryAction::List))
        }
        SkinAction::Reset { account } => {
            let id = account_id(&launcher, &account)?;
            let change = Change {
                skin: Some(SkinChange::Reset),
                cape: None,
            };
            let look = appearance::apply(&launcher, &id, &change)?;
            println!("Skin reset to the default.");
            print_look(&AccountLook::Microsoft(look));
            print_kept_note(&launcher, &id);
            Ok(())
        }
        SkinAction::Preview {
            file,
            out,
            model,
            cape,
            no_cape,
            yaw,
            pitch,
            height,
            account,
        } => {
            if !(32..=4096).contains(&height) {
                bail!("--height must be between 32 and 4096");
            }
            let (skin, mut skin_model, mut cape_texture) = match &file {
                Some(path) => (
                    appearance::read_skin_file(path)?.1,
                    SkinModel::Classic,
                    None,
                ),
                None => {
                    let id = account_id(&launcher, &account)?;
                    match appearance::load(&launcher, &id)? {
                        AccountLook::Microsoft(look) => {
                            let cape = look.active_cape().and_then(|active| {
                                look.capes
                                    .iter()
                                    .find(|(c, _)| c.id == active)
                                    .and_then(|(_, t)| t.clone())
                            });
                            let skin = look
                                .skin
                                .context("the current skin picture could not be fetched")?;
                            (skin, look.model, cape)
                        }
                        AccountLook::Offline(look) => {
                            let skin = look.texture.context(
                                "the default skin's picture comes from an installed Minecraft \
                                 1.19.3 or newer; install one first",
                            )?;
                            (skin, look.skin.model, None)
                        }
                    }
                }
            };
            if let Some(m) = model {
                skin_model = m.into();
            }
            if let Some(path) = &cape {
                cape_texture = Some(read_cape(path)?);
            }
            if no_cape {
                cape_texture = None;
            }
            let picture = ferrite_skin::render(
                &Scene {
                    skin: &skin,
                    model: skin_model,
                    cape: cape_texture.as_ref(),
                    yaw,
                    pitch,
                    outer_layer: true,
                },
                height * 3 / 5,
                height,
            );
            std::fs::write(&out, picture.encode_png())
                .with_context(|| format!("cannot write {}", out.display()))?;
            println!("Saved {}", out.display());
            Ok(())
        }
    }
}

fn run_library(launcher: &Launcher, action: LibraryAction) -> Result<()> {
    match action {
        LibraryAction::List => {
            let skins = skin_library::list(launcher)?;
            if skins.is_empty() {
                println!(
                    "The skin library is empty. Add skins with `ferrite skin library add FILE`; \
                     the skins Ferrite sees on your accounts are added too."
                );
                return Ok(());
            }
            let width = skins
                .iter()
                .map(|s| skin_label(s).chars().count())
                .max()
                .unwrap_or(0);
            println!("Skin library ({}):", skins.len());
            for s in &skins {
                println!(
                    "  {}  {:<width$}  {:<12}  {}",
                    &s.id[..8],
                    skin_label(s),
                    arms(s.model),
                    origin(s)
                );
            }
            println!("Use one with `ferrite skin use NAME`.");
            Ok(())
        }
        LibraryAction::Add { files, name, model } => {
            if name.is_some() && files.len() > 1 {
                bail!("--name names one skin; give one file with it");
            }
            for file in &files {
                let skin = skin_library::add_file(
                    launcher,
                    file,
                    name.as_deref(),
                    model.map(SkinModel::from),
                )?;
                println!(
                    "Added {} ({}) [{}]",
                    skin_label(&skin),
                    arms(skin.model),
                    &skin.id[..8]
                );
            }
            Ok(())
        }
        LibraryAction::Rename { skin, name } => {
            let skins = skin_library::list(launcher)?;
            let found = skin_library::find(&skins, &skin)?;
            let renamed = skin_library::rename(launcher, &found.id, Some(&name))?;
            println!("Renamed to {}.", skin_label(&renamed));
            Ok(())
        }
        LibraryAction::Remove { skin } => {
            let skins = skin_library::list(launcher)?;
            let found = skin_library::find(&skins, &skin)?;
            let removed = skin_library::remove(launcher, &found.id)?;
            println!("Removed {} from the skin library.", skin_label(&removed));
            Ok(())
        }
    }
}

/// The skin's name, or where it was seen.
fn skin_label(s: &LibrarySkin) -> String {
    match (&s.name, s.seen.first()) {
        (Some(name), _) => name.clone(),
        (None, Some(seen)) => format!("skin of {}", seen.account),
        (None, None) => format!("skin {}", &s.id[..8]),
    }
}

/// Added by the user, and the accounts it was seen on.
fn origin(s: &LibrarySkin) -> String {
    let mut parts = Vec::new();
    if s.added {
        parts.push(format!("added {}", date(s.added_at)));
    }
    if !s.seen.is_empty() {
        let on: Vec<_> = s
            .seen
            .iter()
            .map(|seen| format!("{} {}", seen.account, date(seen.at)))
            .collect();
        parts.push(format!("seen on {}", on.join(", ")));
    }
    parts.join("; ")
}

/// A Unix time as a UTC date, 2026-12-21.
fn date(unix: u64) -> String {
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = (unix / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn run_cape(cfg: LauncherConfig, action: CapeAction) -> Result<()> {
    let launcher = Launcher::new(cfg);
    match action {
        CapeAction::List { account } => {
            let id = account_id(&launcher, &account)?;
            print_capes(&microsoft_look(&launcher, &id)?);
            Ok(())
        }
        CapeAction::Use { cape, account } => {
            let id = account_id(&launcher, &account)?;
            let look = microsoft_look(&launcher, &id)?;
            let found = look
                .capes
                .iter()
                .map(|(c, _)| c)
                .find(|c| c.id == cape || c.name().eq_ignore_ascii_case(&cape));
            let Some(found) = found else {
                if look.capes.is_empty() {
                    bail!("{} owns no capes", look.profile.name);
                }
                let names: Vec<_> = look.capes.iter().map(|(c, _)| c.name()).collect();
                bail!(
                    "{} owns no cape {cape:?}; it owns {}",
                    look.profile.name,
                    names.join(", ")
                );
            };
            let change = Change {
                skin: None,
                cape: Some(CapeChange::Show(found.id.clone())),
            };
            let look = appearance::apply(&launcher, &id, &change)?;
            println!("Cape changed.");
            print_capes(&look);
            print_kept_note(&launcher, &id);
            Ok(())
        }
        CapeAction::Hide { account } => {
            let id = account_id(&launcher, &account)?;
            let change = Change {
                skin: None,
                cape: Some(CapeChange::Hide),
            };
            let look = appearance::apply(&launcher, &id, &change)?;
            println!("Cape hidden.");
            print_capes(&look);
            print_kept_note(&launcher, &id);
            Ok(())
        }
    }
}

/// The id of the account named by `--account`, or of the selected one.
fn account_id(launcher: &Launcher, arg: &AccountArg) -> Result<String> {
    let accounts = launcher.load_accounts()?;
    match accounts.find(arg.account.as_deref()) {
        Some(a) => Ok(a.id()),
        None => match &arg.account {
            Some(a) => bail!("no account {a:?}"),
            None => bail!("no account; add one with `ferrite login` first"),
        },
    }
}

fn microsoft_look(launcher: &Launcher, id: &str) -> Result<Look> {
    match appearance::load(launcher, id)? {
        AccountLook::Microsoft(look) => Ok(look),
        AccountLook::Offline(look) => Err(appearance::AppearanceError::Offline(look.name).into()),
    }
}

fn read_cape(path: &Path) -> Result<CapeTexture> {
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    CapeTexture::from_png(&bytes).with_context(|| path.display().to_string())
}

fn arms(model: SkinModel) -> &'static str {
    match model {
        SkinModel::Classic => "classic arms",
        SkinModel::Slim => "slim arms",
    }
}

fn print_look(look: &AccountLook) {
    match look {
        AccountLook::Microsoft(look) => {
            println!("{} (Microsoft account)", look.profile.name);
            match &look.default_name {
                Some(name) => println!("Skin:  the default skin {name}, {}", arms(look.model)),
                None => println!("Skin:  your own, {}", arms(look.model)),
            }
            print_capes(look);
            for m in &look.missing {
                println!("warning: could not fetch {m}");
            }
        }
        AccountLook::Offline(OfflineLook {
            name,
            skin,
            texture,
        }) => {
            println!("{name} (offline account)");
            println!(
                "Skin:  the default skin {}, {}, picked by the game from the name",
                skin.display_name(),
                arms(skin.model)
            );
            println!("Cape:  none");
            println!(
                "Offline accounts cannot change their skin or wear a cape: Minecraft keeps \
                 skins and capes for Microsoft accounts."
            );
            if texture.is_none() {
                println!(
                    "(`ferrite skin preview` needs an installed Minecraft 1.19.3 or newer to draw it.)"
                );
            }
        }
    }
}

/// Whether the account keeps a look, and which.
fn print_kept(launcher: &Launcher, id: &str) -> Result<()> {
    match kept_look::kept(launcher, id)? {
        None => println!(
            "Kept for every launch: no (`ferrite skin keep` puts this skin and cape back before every launch)"
        ),
        Some(kept) => {
            let skin = match &kept.skin {
                KeptSkin::Default => "the default skin".to_owned(),
                KeptSkin::Own { model, .. } => format!("your own, {}", arms(*model)),
            };
            let cape = kept.cape.as_ref().map_or("none", |c| c.name.as_str());
            println!("Kept for every launch: skin {skin}; cape {cape}");
            println!("Ferrite puts these back before every launch if something else changed them.");
        }
    }
    Ok(())
}

/// After a change: say that the kept look followed it.
fn print_kept_note(launcher: &Launcher, id: &str) {
    if let Ok(Some(_)) = kept_look::kept(launcher, id) {
        println!("Ferrite keeps this for every launch.");
    }
}

fn print_capes(look: &Look) {
    let active = look.active_cape();
    match look
        .capes
        .iter()
        .find(|(c, _)| Some(c.id.as_str()) == active)
    {
        Some((c, _)) => println!("Cape:  {}", c.name()),
        None => println!("Cape:  none"),
    }
    if look.capes.is_empty() {
        println!("Owned capes: none");
    } else {
        println!("Owned capes:");
        for (c, _) in &look.capes {
            let mark = if Some(c.id.as_str()) == active {
                " (shown)"
            } else {
                ""
            };
            println!("  {}{mark}  [{}]", c.name(), c.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        a: super::SkinAction,
    }

    #[test]
    fn dates_are_utc_days() {
        assert_eq!(super::date(0), "1970-01-01");
        assert_eq!(super::date(951_782_400), "2000-02-29");
        assert_eq!(super::date(1_798_000_000), "2026-12-23");
    }

    #[test]
    fn preview_takes_negative_angles() {
        let t = T::try_parse_from([
            "t", "preview", "--out", "x.png", "--yaw", "-90", "--pitch", "-20",
        ])
        .unwrap();
        let super::SkinAction::Preview { yaw, pitch, .. } = t.a else {
            panic!()
        };
        assert_eq!((yaw, pitch), (-90., -20.));
    }
}
