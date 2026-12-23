//! Fabric Loader's `config/fabric_loader_dependencies.json`.
//!
//! The file is `{"version": 1, "overrides": {"<mod>": {"-depends":
//! {"<dep>": "*"}, "+depends": {"<dep>": "*"}, ...}}}`. `version` must be
//! the first key, and the only other root key Fabric Loader accepts is
//! `overrides`. Per kind (`depends`, `recommends`, `suggests`,
//! `conflicts`, `breaks`), `-<kind>` removes the mod's relations on the
//! named ids (the range given is not used but must parse) and is applied
//! before `+<kind>`, which adds relations with the given range. So `-`
//! and `+` on the same id replace its range. Supported since Fabric
//! Loader 0.12.12.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::overrides::FileError;

/// Path of the file, relative to the game directory.
pub const FILE: &str = "config/fabric_loader_dependencies.json";

/// The relation kinds Fabric Loader knows, in its order.
pub const KINDS: [&str; 5] = ["depends", "recommends", "suggests", "conflicts", "breaks"];

/// The range the launcher writes: any version.
pub const ANY: &str = "*";

/// One entry: `overrides.<mod_id>.<key>.<dependency> = "*"`, where `key`
/// is `-<kind>` or `+<kind>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Entry {
    #[serde(rename = "mod")]
    pub mod_id: String,
    pub key: String,
    pub dependency: String,
}

impl Entry {
    pub fn new(mod_id: &str, key: impl Into<String>, dependency: &str) -> Self {
        Self {
            mod_id: mod_id.to_owned(),
            key: key.into(),
            dependency: dependency.to_owned(),
        }
    }
}

fn bad(reason: impl Into<String>) -> FileError {
    FileError::Invalid {
        file: FILE,
        reason: reason.into(),
    }
}

/// Edit the file's text: take `remove` out, then put `add` in. `None`
/// for a file that does not exist. Returns the new text, or `None` when
/// nothing changes.
pub fn edit(
    text: Option<&str>,
    remove: &[Entry],
    add: &[Entry],
) -> Result<Option<String>, FileError> {
    let mut root = match text {
        Some(t) if !t.trim().is_empty() => {
            let v: Value =
                serde_json::from_str(t).map_err(|e| bad(format!("not valid JSON: {e}")))?;
            match v {
                Value::Object(m) => m,
                _ => return Err(bad("the root is not an object")),
            }
        }
        _ => Map::new(),
    };
    match root.get("version") {
        None => {}
        Some(v) if v.as_u64() == Some(1) => {}
        Some(v) => return Err(bad(format!("unsupported version {v} (only 1 is known)"))),
    }
    let before = root.clone();
    let overrides = match root
        .entry("overrides")
        .or_insert_with(|| Value::Object(Map::new()))
    {
        Value::Object(m) => m,
        _ => return Err(bad("\"overrides\" is not an object")),
    };

    for e in remove {
        let Some(Value::Object(by_key)) = overrides.get_mut(&e.mod_id) else {
            continue;
        };
        if let Some(Value::Object(ids)) = by_key.get_mut(&e.key) {
            ids.remove(&e.dependency);
            if ids.is_empty() {
                by_key.remove(&e.key);
            }
        }
        if by_key.is_empty() {
            overrides.remove(&e.mod_id);
        }
    }
    for e in add {
        let by_key = match overrides
            .entry(e.mod_id.clone())
            .or_insert_with(|| Value::Object(Map::new()))
        {
            Value::Object(m) => m,
            _ => {
                return Err(bad(format!(
                    "the overrides of {} are not an object",
                    e.mod_id
                )));
            }
        };
        let ids = match by_key
            .entry(e.key.clone())
            .or_insert_with(|| Value::Object(Map::new()))
        {
            Value::Object(m) => m,
            _ => {
                return Err(bad(format!(
                    "\"{}\" of {} is not an object",
                    e.key, e.mod_id
                )));
            }
        };
        ids.entry(e.dependency.clone())
            .or_insert_with(|| Value::String(ANY.into()));
    }

    let empty = overrides.is_empty();
    if text.is_none() && empty {
        return Ok(None);
    }
    if empty && before.get("overrides").is_none() {
        root.remove("overrides");
    }
    if root == before && text.is_some() {
        return Ok(None);
    }
    root.insert("version".into(), Value::from(1));
    Ok(Some(render(&root)))
}

/// Pretty JSON with `version` first, as Fabric Loader requires.
fn render(root: &Map<String, Value>) -> String {
    let mut out = String::from("{\n  \"version\": 1");
    for (k, v) in root {
        if k == "version" {
            continue;
        }
        let value = serde_json::to_string_pretty(v).expect("JSON values serialize");
        out.push_str(",\n  ");
        out.push_str(&serde_json::to_string(k).expect("strings serialize"));
        out.push_str(": ");
        out.push_str(&value.replace('\n', "\n  "));
    }
    out.push_str("\n}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(m: &str, key: &str, d: &str) -> Entry {
        Entry::new(m, key, d)
    }

    #[test]
    fn writes_a_new_file_with_version_first() {
        let text = edit(
            None,
            &[],
            &[
                e("sodium", "-depends", "minecraft"),
                e("sodium", "+depends", "minecraft"),
            ],
        )
        .unwrap()
        .unwrap();
        assert!(text.starts_with("{\n  \"version\": 1,\n  \"overrides\": {"));
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["overrides"]["sodium"]["-depends"]["minecraft"], "*");
        assert_eq!(v["overrides"]["sodium"]["+depends"]["minecraft"], "*");
        assert_eq!(edit(None, &[], &[]).unwrap(), None);
    }

    #[test]
    fn keeps_other_entries_and_removes_only_its_own() {
        let user = r#"{"overrides": {"sodium": {"+depends": {"foo": "*"}, "-depends": {"bar": "*"}}}, "version": 1}"#;
        let mine = [
            e("sodium", "-depends", "minecraft"),
            e("sodium", "+depends", "minecraft"),
        ];
        let text = edit(Some(user), &[], &mine).unwrap().unwrap();
        assert!(text.starts_with("{\n  \"version\": 1,"));
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["overrides"]["sodium"]["+depends"]["foo"], "*");
        assert_eq!(v["overrides"]["sodium"]["+depends"]["minecraft"], "*");
        assert_eq!(v["overrides"]["sodium"]["-depends"]["bar"], "*");
        assert_eq!(v["overrides"]["sodium"]["-depends"]["minecraft"], "*");

        let back = edit(Some(&text), &mine, &[]).unwrap().unwrap();
        let v: Value = serde_json::from_str(&back).unwrap();
        assert_eq!(
            v["overrides"]["sodium"],
            serde_json::json!({"+depends": {"foo": "*"}, "-depends": {"bar": "*"}})
        );

        let only = edit(None, &[], &[e("a", "-breaks", "b")]).unwrap().unwrap();
        let empty = edit(Some(&only), &[e("a", "-breaks", "b")], &[])
            .unwrap()
            .unwrap();
        let v: Value = serde_json::from_str(&empty).unwrap();
        assert_eq!(v, serde_json::json!({"version": 1, "overrides": {}}));
    }

    #[test]
    fn unchanged_files_are_not_rewritten() {
        let a = [e("a", "-depends", "b")];
        let text = edit(None, &[], &a).unwrap().unwrap();
        assert_eq!(edit(Some(&text), &[], &a).unwrap(), None);
        assert_eq!(edit(Some(&text), &a, &a).unwrap(), None);
    }

    #[test]
    fn refuses_files_it_does_not_understand() {
        for bad_text in [
            "not json",
            "[]",
            r#"{"version": 2}"#,
            r#"{"version": 1, "overrides": []}"#,
            r#"{"version": 1, "overrides": {"a": 3}}"#,
            r#"{"version": 1, "overrides": {"a": {"-depends": 3}}}"#,
        ] {
            assert!(
                edit(Some(bad_text), &[], &[e("a", "-depends", "b")]).is_err(),
                "{bad_text}"
            );
        }
    }
}
