use super::*;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(name)
}

#[test]
fn reads_a_table_of_many_pages() {
    let mut db = Database::open(&fixture("plain.db")).unwrap();
    let table = db.table("many").unwrap().unwrap();
    let rows: Vec<Row> = table.rows().collect();
    assert_eq!(rows.len(), 301);
    let numbers = [
        Some(0),
        Some(1),
        Some(-1),
        Some(127),
        Some(-128),
        Some(300),
        Some(-70000),
        Some(1 << 31),
        Some(-(1 << 40)),
        Some(1 << 62),
        None,
    ];
    for (i, row) in rows[..300].iter().enumerate() {
        assert_eq!(row.int("id"), Some(i as i64 + 1));
        let long = if i % 50 == 0 { 90 } else { 1 };
        let text = format!("row {i} {}", "é".repeat(i % 7 * long));
        assert_eq!(row.text("a name"), Some(text.as_str()));
        assert_eq!(row.int("number"), numbers[i % 11]);
        // Whole numbers are kept as such.
        let real = match i % 4 {
            0 => Value::Int(i as i64 / 4),
            _ => Value::Real(i as f64 / 4.0),
        };
        assert_eq!(row.get("real_one"), &real);
        assert_eq!(row.get("bytes"), &Value::Blob(vec![i as u8; i % 5]));
        // Added after the rows were written.
        let later = if i == 299 { Some("yes") } else { None };
        assert_eq!(row.text("later"), later);
    }
    // Its text goes on in twenty other pages.
    assert_eq!(rows[300].int("id"), Some(1000));
    assert_eq!(
        rows[300].text("a name"),
        Some("long ".repeat(2000).as_str())
    );

    assert_eq!(db.table("empty").unwrap().unwrap().rows().count(), 0);
    assert!(db.table("nothing").unwrap().is_none());
    assert!(db.is_unchanged());
}

#[test]
fn the_log_counts_up_to_the_last_finished_change() {
    let mut db = Database::open(&fixture("modrinth/app.db")).unwrap();
    let names = |db: &mut Database| -> Vec<String> {
        let table = db.table("instances").unwrap().unwrap();
        table
            .rows()
            .map(|r| r.text("name").unwrap().to_owned())
            .collect()
    };
    assert_eq!(names(&mut db), ["Sodium and co", "Old forge"]);

    // Without the log, the file is as it was at the last folding in.
    let dir = tempfile::tempdir().unwrap();
    let alone = dir.path().join("app.db");
    fs::copy(fixture("modrinth/app.db"), &alone).unwrap();
    let mut db = Database::open(&alone).unwrap();
    assert_eq!(names(&mut db), ["Sodium & co"]);

    // A log that appears, or a file that changes, is noticed.
    assert!(db.is_unchanged());
    fs::copy(
        fixture("modrinth/app.db-wal"),
        dir.path().join("app.db-wal"),
    )
    .unwrap();
    assert!(!db.is_unchanged());
}

#[test]
fn reading_leaves_the_folder_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["app.db", "app.db-wal"] {
        fs::copy(fixture("modrinth").join(name), dir.path().join(name)).unwrap();
    }
    let mut db = Database::open(&dir.path().join("app.db")).unwrap();
    db.table("instances").unwrap();
    let mut names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["app.db", "app.db-wal"]);
}

#[test]
fn json_as_text_and_binary() {
    let mut db = Database::open(&fixture("modrinth/app.db")).unwrap();
    let table = db.table("instance_launch_overrides").unwrap().unwrap();
    let row = table.rows().next().unwrap();
    let json = row.get("overrides").json().unwrap();
    assert_eq!(json["memory"]["maximum"], 6144);
    assert_eq!(json["extra_launch_args"][1], "-Dnote=a \"quoted\" é");
    assert_eq!(json["game_resolution"], serde_json::json!([1280, 720]));
    assert_eq!(
        Value::Text("[1, null]".into()).json(),
        Some(serde_json::json!([1, null]))
    );
    assert_eq!(Value::Blob(vec![0xff, 1]).json(), None);
    assert_eq!(Value::Blob(vec![0x1b]).json(), None);
}

#[test]
fn columns() {
    let names = |sql: &str| -> Vec<(String, bool)> {
        columns_of(sql)
            .into_iter()
            .map(|c| (c.name, c.is_rowid))
            .collect()
    };
    let c = |n: &str, r: bool| (n.to_owned(), r);
    assert_eq!(
        names(
            "CREATE TABLE \"t (x)\" (\n -- a, b\n id INTEGER PRIMARY KEY, [b c] TEXT \
             DEFAULT 'a, (b', \"d\"\"e\" DECIMAL(10, 2), f /* g, */, PRIMARY KEY (f), \
             FOREIGN KEY (f) REFERENCES u(v, w))"
        ),
        [
            c("id", true),
            c("b c", false),
            c("d\"e", false),
            c("f", false)
        ]
    );
    assert_eq!(names("CREATE TABLE t"), []);
}

/// Damage must end in an error or in other values, never in a panic or a
/// loop without an end.
#[test]
fn damaged_files_are_no_danger() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("d.db");
    let whole = fs::read(fixture("plain.db")).unwrap();
    let read = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        if let Ok(mut db) = Database::open(&path) {
            let _ = db.table("many");
        }
    };
    for cut in [0, 50, 100, 512, 5000, whole.len() - 1] {
        read(&whole[..cut]);
    }
    let mut at = 7;
    for step in 0..400usize {
        let mut bytes = whole.clone();
        for k in 0..3 {
            let i = (at + k * 7919) % bytes.len();
            bytes[i] = bytes[i].wrapping_add(1 + (step % 255) as u8);
        }
        at = (at * 31 + 17) % whole.len();
        read(&bytes);
    }
    assert!(Database::open(dir.path()).is_err());
    assert!(Database::open(&dir.path().join("none")).is_err());
}
