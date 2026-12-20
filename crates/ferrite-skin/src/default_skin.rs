//! The skin the game gives a player who has none: since 1.19.3 one of
//! nine characters, wide or slim, picked from the player's UUID.

use crate::texture::SkinModel;

/// The nine default characters, in the game's order.
pub const CHARACTERS: [&str; 9] = [
    "alex", "ari", "efe", "kai", "makena", "noor", "steve", "sunny", "zuri",
];

/// One of the game's default skins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultSkin {
    /// Lower-case name, for example `steve`.
    pub character: &'static str,
    pub model: SkinModel,
}

impl DefaultSkin {
    /// The name with a capital letter, for showing.
    pub fn display_name(&self) -> String {
        let mut c = self.character.chars();
        c.next()
            .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
            .unwrap_or_default()
    }

    /// Where the picture is inside a client jar of 1.19.3 or newer.
    pub fn jar_path(&self) -> String {
        let folder = match self.model {
            SkinModel::Classic => "wide",
            SkinModel::Slim => "slim",
        };
        format!(
            "assets/minecraft/textures/entity/player/{folder}/{}.png",
            self.character
        )
    }

    /// The default skin of the player with `uuid` (32 hex digits, dashes
    /// allowed). `None` when it is no UUID.
    ///
    /// The game takes `Math.floorMod(uuid.hashCode(), 18)` as an index
    /// into the slim characters followed by the wide ones.
    pub fn for_uuid(uuid: &str) -> Option<Self> {
        let hex: String = uuid.chars().filter(|c| *c != '-').collect();
        if hex.len() != 32 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let msb = u64::from_str_radix(&hex[..16], 16).ok()?;
        let lsb = u64::from_str_radix(&hex[16..], 16).ok()?;
        // java.util.UUID.hashCode
        let hilo = msb ^ lsb;
        let hash = ((hilo >> 32) as i32) ^ (hilo as i32);
        let index = hash.rem_euclid(18) as usize;
        Some(DefaultSkin {
            character: CHARACTERS[index % 9],
            model: if index < 9 {
                SkinModel::Slim
            } else {
                SkinModel::Classic
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_from_the_uuid_hash() {
        // hashCode of 00000000-0000-0000-0000-000000000000 is 0: slim Alex.
        let d = DefaultSkin::for_uuid("00000000000000000000000000000000").unwrap();
        assert_eq!(d.character, "alex");
        assert_eq!(d.model, SkinModel::Slim);
        // hashCode 9: wide Alex. msb = 9, lsb = 0.
        let d = DefaultSkin::for_uuid("00000000-0000-0009-0000-000000000000").unwrap();
        assert_eq!((d.character, d.model), ("alex", SkinModel::Classic));
        // hashCode -1 -> floorMod 17: wide Zuri.
        let d = DefaultSkin::for_uuid("00000000ffffffff0000000000000000").unwrap();
        assert_eq!((d.character, d.model), ("zuri", SkinModel::Classic));
        assert_eq!(
            d.jar_path(),
            "assets/minecraft/textures/entity/player/wide/zuri.png"
        );
        assert_eq!(d.display_name(), "Zuri");
        assert!(DefaultSkin::for_uuid("offline:Steve").is_none());
    }
}
