//! Fabric Loader's `config/fabric_loader_dependencies.json`.
//!
//! The file is `{"version": 1, "overrides": {"<mod>": {"-depends":
//! {"<dep>": "*"}, ...}}}`. `version` must be the first key, and the
//! only other root key Fabric Loader accepts is `overrides`. A key
//! `-<kind>` removes the mod's relations of that kind (`depends`,
//! `recommends`, `suggests`, `conflicts`, `breaks`) on the named ids;
//! the version range given is not used for removal but must parse, so
//! `*` is written. Supported since Fabric Loader 0.12.12.

use ferrite_dep_override::DependencyOverride;
use serde_json::{Map, Value};

use crate::FileError;

/// Path of the file, relative to the game directory.
pub const FILE: &str = "config/fabric_loader_dependencies.json";

/// The relation kinds Fabric Loader knows, in its order.
pub const KINDS: [&str; 5] = ["depends", "recommends", "suggests", "conflicts", "breaks"];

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
    remove: &[DependencyOverride],
    add: &[DependencyOverride],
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

    for o in remove {
        let Some(Value::Object(by_kind)) = overrides.get_mut(&o.mod_id) else {
            continue;
        };
        for kind in KINDS {
            let key = format!("-{kind}");
            if let Some(Value::Object(ids)) = by_kind.get_mut(&key) {
                ids.remove(&o.dependency);
                if ids.is_empty() {
                    by_kind.remove(&key);
                }
            }
        }
        if by_kind.is_empty() {
            overrides.remove(&o.mod_id);
        }
    }
    for o in add {
        let by_kind = match overrides
            .entry(o.mod_id.clone())
            .or_insert_with(|| Value::Object(Map::new()))
        {
            Value::Object(m) => m,
            _ => {
                return Err(bad(format!(
                    "the overrides of {} are not an object",
                    o.mod_id
                )));
            }
        };
        for kind in KINDS {
            let ids = match by_kind
                .entry(format!("-{kind}"))
                .or_insert_with(|| Value::Object(Map::new()))
            {
                Value::Object(m) => m,
                _ => {
                    return Err(bad(format!("\"-{kind}\" of {} is not an object", o.mod_id)));
                }
            };
            ids.entry(o.dependency.clone())
                .or_insert_with(|| Value::String("*".into()));
        }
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

    fn o(m: &str, d: &str) -> DependencyOverride {
        DependencyOverride::new(m, d).unwrap()
    }

    #[test]
    fn writes_a_new_file_with_version_first() {
        let text = edit(None, &[], &[o("sodium", "minecraft")])
            .unwrap()
            .unwrap();
        assert!(text.starts_with("{\n  \"version\": 1,\n  \"overrides\": {"));
        let v: Value = serde_json::from_str(&text).unwrap();
        for kind in KINDS {
            assert_eq!(
                v["overrides"]["sodium"][format!("-{kind}")]["minecraft"],
                "*"
            );
        }
        assert_eq!(edit(None, &[], &[]).unwrap(), None);
    }

    #[test]
    fn keeps_other_entries_and_removes_only_its_own() {
        let user = r#"{"overrides": {"sodium": {"+depends": {"foo": "*"}, "-depends": {"bar": "*"}}}, "version": 1}"#;
        let text = edit(Some(user), &[], &[o("sodium", "minecraft")])
            .unwrap()
            .unwrap();
        assert!(text.starts_with("{\n  \"version\": 1,"));
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["overrides"]["sodium"]["+depends"]["foo"], "*");
        assert_eq!(v["overrides"]["sodium"]["-depends"]["bar"], "*");
        assert_eq!(v["overrides"]["sodium"]["-depends"]["minecraft"], "*");

        let back = edit(Some(&text), &[o("sodium", "minecraft")], &[])
            .unwrap()
            .unwrap();
        let v: Value = serde_json::from_str(&back).unwrap();
        assert_eq!(
            v["overrides"]["sodium"],
            serde_json::json!({"+depends": {"foo": "*"}, "-depends": {"bar": "*"}})
        );

        let only = edit(None, &[], &[o("a", "b")]).unwrap().unwrap();
        let empty = edit(Some(&only), &[o("a", "b")], &[]).unwrap().unwrap();
        let v: Value = serde_json::from_str(&empty).unwrap();
        assert_eq!(v, serde_json::json!({"version": 1, "overrides": {}}));
    }

    #[test]
    fn unchanged_files_are_not_rewritten() {
        let text = edit(None, &[], &[o("a", "b")]).unwrap().unwrap();
        assert_eq!(edit(Some(&text), &[], &[o("a", "b")]).unwrap(), None);
        assert_eq!(
            edit(Some(&text), &[o("a", "b")], &[o("a", "b")]).unwrap(),
            None
        );
    }

    #[test]
    fn refuses_files_it_does_not_understand() {
        for bad_text in [
            "not json",
            "[]",
            r#"{"version": 2}"#,
            r#"{"version": 1, "overrides": []}"#,
            r#"{"version": 1, "overrides": {"a": 3}}"#,
        ] {
            assert!(
                edit(Some(bad_text), &[], &[o("a", "b")]).is_err(),
                "{bad_text}"
            );
        }
    }
}
