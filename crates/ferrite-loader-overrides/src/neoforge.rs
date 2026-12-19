//! NeoForge's `config/fml.toml`, table `dependencyOverrides`.
//!
//! Each key is a mod id and its value a list of strings: `"-dep"` drops
//! every dependency the mod declares on `dep` (FancyModLoader filters the
//! mod's dependency list by id), `"+dep"` makes it load after `dep`.
//! FancyModLoader reads the table since version 4 (NeoForge for Minecraft
//! 1.21.1); older versions ignore it. The rest of the file is kept as it
//! is, comments included.

use ferrite_dep_override::DependencyOverride;
use toml_edit::{Array, DocumentMut, Item, Table, Value};

use crate::FileError;

/// Path of the file, relative to the game directory.
pub const FILE: &str = "config/fml.toml";

/// The table FancyModLoader reads overrides from.
pub const TABLE: &str = "dependencyOverrides";

fn bad(reason: impl Into<String>) -> FileError {
    FileError::Invalid {
        file: FILE,
        reason: reason.into(),
    }
}

fn entry(dep: &str) -> String {
    format!("-{dep}")
}

/// Edit the file's text: take `remove` out, then put `add` in. `None`
/// for a file that does not exist. Returns the new text, or `None` when
/// nothing changes.
pub fn edit(
    text: Option<&str>,
    remove: &[DependencyOverride],
    add: &[DependencyOverride],
) -> Result<Option<String>, FileError> {
    let mut doc: DocumentMut = text
        .unwrap_or("")
        .parse()
        .map_err(|e| bad(format!("not valid TOML: {e}")))?;
    let before = doc.to_string();

    if !doc.contains_key(TABLE) {
        if add.is_empty() {
            return Ok(None);
        }
        doc.insert(TABLE, Item::Table(Table::new()));
    }
    let table = doc[TABLE]
        .as_table_like_mut()
        .ok_or_else(|| bad(format!("{TABLE} is not a table")))?;

    for o in remove {
        let Some(item) = table.get_mut(&o.mod_id) else {
            continue;
        };
        let wanted = entry(&o.dependency);
        let now_empty = match item.as_value_mut() {
            Some(Value::Array(list)) => {
                list.retain(|v| v.as_str() != Some(wanted.as_str()));
                list.is_empty()
            }
            Some(Value::String(s)) if s.value() == &wanted => true,
            _ => false,
        };
        if now_empty {
            table.remove(&o.mod_id);
        }
    }
    for o in add {
        let wanted = entry(&o.dependency);
        if !table.contains_key(&o.mod_id) {
            table.insert(&o.mod_id, Item::Value(Value::Array(Array::new())));
        }
        let item = table.get_mut(&o.mod_id).expect("just inserted");
        // A single string is accepted by FancyModLoader too; make it a list.
        if let Some(Value::String(s)) = item.as_value() {
            let mut list = Array::new();
            list.push(s.value().clone());
            *item = Item::Value(Value::Array(list));
        }
        match item.as_value_mut() {
            Some(Value::Array(list)) => {
                if !list.iter().any(|v| v.as_str() == Some(wanted.as_str())) {
                    list.push(wanted);
                }
            }
            _ => {
                return Err(bad(format!(
                    "{TABLE}.{} is not a list of strings",
                    o.mod_id
                )));
            }
        }
    }

    let after = doc.to_string();
    if after == before {
        Ok(None)
    } else {
        Ok(Some(after))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(m: &str, d: &str) -> DependencyOverride {
        DependencyOverride::new(m, d).unwrap()
    }

    fn overrides_of(text: &str, id: &str) -> Vec<String> {
        let doc: DocumentMut = text.parse().unwrap();
        doc[TABLE][id]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_str().unwrap().to_owned()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn adds_to_a_new_file() {
        let text = edit(
            None,
            &[],
            &[o("create", "flywheel"), o("create", "minecraft")],
        )
        .unwrap()
        .unwrap();
        assert_eq!(overrides_of(&text, "create"), ["-flywheel", "-minecraft"]);
        assert_eq!(edit(None, &[], &[]).unwrap(), None);
    }

    #[test]
    fn keeps_the_rest_of_the_file() {
        let user = "# my comment\nearlyWindowControl = false\n\n[dependencyOverrides]\n\
                    create = [\"+jei\"]\nother = \"-x\"\n";
        let text = edit(Some(user), &[], &[o("create", "flywheel"), o("other", "y")])
            .unwrap()
            .unwrap();
        assert!(text.starts_with("# my comment\nearlyWindowControl = false\n"));
        assert_eq!(overrides_of(&text, "create"), ["+jei", "-flywheel"]);
        assert_eq!(overrides_of(&text, "other"), ["-x", "-y"]);

        let back = edit(
            Some(&text),
            &[o("create", "flywheel"), o("other", "y")],
            &[],
        )
        .unwrap()
        .unwrap();
        assert_eq!(overrides_of(&back, "create"), ["+jei"]);
        assert_eq!(overrides_of(&back, "other"), ["-x"]);
        assert!(back.contains("earlyWindowControl = false"));
    }

    #[test]
    fn removes_emptied_keys_and_skips_unchanged_files() {
        let text = edit(None, &[], &[o("a", "b")]).unwrap().unwrap();
        assert_eq!(edit(Some(&text), &[], &[o("a", "b")]).unwrap(), None);
        let back = edit(Some(&text), &[o("a", "b")], &[]).unwrap().unwrap();
        let doc: DocumentMut = back.parse().unwrap();
        assert!(doc[TABLE].as_table().unwrap().is_empty());
        assert_eq!(edit(Some("x = 1\n"), &[o("a", "b")], &[]).unwrap(), None);
    }

    #[test]
    fn works_with_an_inline_table() {
        let text = edit(
            Some("dependencyOverrides = { a = [\"-c\"] }\n"),
            &[],
            &[o("a", "b")],
        )
        .unwrap()
        .unwrap();
        assert_eq!(overrides_of(&text, "a"), ["-c", "-b"]);
    }

    #[test]
    fn refuses_files_it_does_not_understand() {
        assert!(edit(Some("not = = toml"), &[], &[o("a", "b")]).is_err());
        assert!(edit(Some("dependencyOverrides = 3\n"), &[], &[o("a", "b")]).is_err());
        assert!(edit(Some("[dependencyOverrides]\na = 3\n"), &[], &[o("a", "b")]).is_err());
    }
}
