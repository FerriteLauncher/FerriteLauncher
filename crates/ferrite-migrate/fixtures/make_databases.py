"""Makes the databases that the tests read, with SQLite itself.

    python3 crates/ferrite-migrate/fixtures/make_databases.py

`plain.db` has small pages, so that a few rows make a tree of several
levels and values that go on in other pages. `modrinth/app.db` and its log
hold what the Modrinth App keeps of its instances: the same table and
column names, made-up content. Its log is as the app leaves it while it
runs: some of the rows are only there, and a last change is not finished.
Needs SQLite 3.45 for `jsonb`.
"""

import json
import shutil
import sqlite3
import tempfile
from pathlib import Path

HERE = Path(__file__).parent


def plain(path):
    db = sqlite3.connect(path)
    db.execute("PRAGMA page_size = 512")
    db.executescript(
        """
        CREATE TABLE many (
            id INTEGER PRIMARY KEY, -- also the row's number, (not) written
            "a name" TEXT NOT NULL DEFAULT 'x, y',
            number INTEGER, /* CHECK (one, two) */
            real_one REAL,
            bytes BLOB,
            CHECK (number IS NOT 5),
            UNIQUE (id, number)
        );
        CREATE TABLE empty (a, b);
        """
    )
    numbers = [0, 1, -1, 127, -128, 300, -70000, 2**31, -(2**40), 2**62, None]
    for i in range(300):
        text = f"row {i} " + "é" * (i % 7) * (90 if i % 50 == 0 else 1)
        db.execute(
            "INSERT INTO many VALUES (?, ?, ?, ?, ?)",
            (i + 1, text, numbers[i % 11], i / 4, bytes([i % 256]) * (i % 5)),
        )
    db.execute("INSERT INTO many VALUES (1000, ?, 7, 0.5, NULL)", ("long " * 2000,))
    db.execute("ALTER TABLE many ADD COLUMN later TEXT")
    db.execute("UPDATE many SET later = 'yes' WHERE id = 300")
    db.commit()
    db.close()


INSTANCES = """
CREATE TABLE settings (
    id INTEGER NOT NULL CHECK (id = 0),
    -- array of strings
    extra_launch_args JSONB NOT NULL,
    mc_memory_max INTEGER NOT NULL DEFAULT 2048,
    custom_dir TEXT NULL,
    PRIMARY KEY (id)
);
CREATE TABLE minecraft_users (
    uuid TEXT NOT NULL, username TEXT NOT NULL,
    access_token TEXT NOT NULL, refresh_token TEXT NOT NULL,
    PRIMARY KEY (uuid)
);
CREATE TABLE instances (
    id TEXT NOT NULL, path TEXT NOT NULL,
    applied_content_set_id TEXT NULL, install_stage TEXT NOT NULL,
    name TEXT NOT NULL, icon_path TEXT NULL,
    created INTEGER NOT NULL, modified INTEGER NOT NULL,
    last_played INTEGER NULL,
    submitted_time_played INTEGER NOT NULL DEFAULT 0,
    recent_time_played INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (id), UNIQUE (path)
);
CREATE TABLE instance_groups (
    id TEXT NOT NULL, name TEXT NOT NULL,
    display_order INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (id)
);
CREATE TABLE instance_group_memberships (
    instance_id TEXT NOT NULL, group_id TEXT NOT NULL,
    PRIMARY KEY (instance_id, group_id)
);
CREATE TABLE instance_launch_overrides (
    instance_id TEXT NOT NULL, overrides JSONB NOT NULL,
    PRIMARY KEY (instance_id)
);
CREATE TABLE instance_content_sets (
    id TEXT NOT NULL, instance_id TEXT NOT NULL,
    game_version TEXT NOT NULL, loader TEXT NOT NULL,
    loader_version TEXT NULL, PRIMARY KEY (id)
);
CREATE TABLE instance_files (
    id TEXT NOT NULL, instance_id TEXT NOT NULL,
    relative_path TEXT NOT NULL, file_name TEXT NOT NULL,
    enabled INTEGER NOT NULL, sha1 TEXT NOT NULL,
    size INTEGER NOT NULL, missing INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (id)
);
CREATE TABLE instance_content_entries (
    id TEXT NOT NULL, instance_id TEXT NOT NULL,
    content_set_id TEXT NOT NULL, file_id TEXT NULL,
    project_type TEXT NOT NULL, project_id TEXT NULL,
    version_id TEXT NULL, PRIMARY KEY (id)
);
"""

# The SHA-1 of the text "sodium jar", which the tests write as the mod.
SODIUM = "b9742036ed8a6811f53b899e19fc630a395b7e4c"


def instance(db, id, path, name, version, loader, loader_version, played, overrides):
    db.execute(
        "INSERT INTO instances VALUES (?, ?, ?, 'installed', ?, NULL, 1, 1, ?, 0, 0)",
        (id, path, id + ":set", name, played),
    )
    db.execute(
        "INSERT INTO instance_content_sets VALUES (?, ?, ?, ?, ?)",
        (id + ":set", id, version, loader, loader_version),
    )
    db.execute(
        "INSERT INTO instance_launch_overrides VALUES (?, jsonb(?))",
        (id, json.dumps(overrides)),
    )


def modrinth(path):
    with tempfile.TemporaryDirectory() as tmp:
        live = Path(tmp) / "app.db"
        db = sqlite3.connect(live, isolation_level=None)
        db.execute("PRAGMA page_size = 1024")
        db.execute("PRAGMA journal_mode = WAL")
        db.execute("PRAGMA wal_autocheckpoint = 0")
        db.executescript(INSTANCES)
        db.execute("INSERT INTO settings VALUES (0, jsonb('[]'), 3072, NULL)")
        db.execute("INSERT INTO minecraft_users VALUES ('u', 'n', 'SECRET', 'SECRET')")
        instance(
            db, "a", "Sodium & co", "Sodium & co", "1.21.1", "fabric", "0.16.9",
            1766000000,
            {
                "java_path": "/opt/java/bin/java",
                "extra_launch_args": ["-XX:+UseZGC", "-Dnote=a \"quoted\" é"],
                "memory": {"maximum": 6144},
                "game_resolution": [1280, 720],
                "hooks": {"pre_launch": "echo hi", "wrapper": "", "post_exit": ""},
            },
        )
        db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        # From here on only in the log.
        instance(
            db, "b", "Old forge", "Old forge", "1.20.1", "forge", "47.3.0", None,
            {"hooks": {"pre_launch": "", "wrapper": "", "post_exit": ""}},
        )
        db.execute("INSERT INTO instance_groups VALUES ('g', 'Survival', 0)")
        db.execute("INSERT INTO instance_groups VALUES ('group:favorites', 'Favorites', -1)")
        db.execute("INSERT INTO instance_group_memberships VALUES ('a', 'group:favorites')")
        db.execute("INSERT INTO instance_group_memberships VALUES ('a', 'g')")
        db.execute(
            "INSERT INTO instance_files VALUES ('f', 'a', 'mods/sodium.jar', 'sodium.jar', 1, ?, 10, 0)",
            (SODIUM,),
        )
        db.execute(
            "INSERT INTO instance_content_entries VALUES ('e', 'a', 'a:set', 'f', 'mod', 'AANobbMI', 'u1OEbNKx')"
        )
        db.execute("UPDATE instances SET name = 'Sodium and co' WHERE id = 'a'")
        db.execute(
            "UPDATE instances SET submitted_time_played = 7000, recent_time_played = 200"
            " WHERE id = 'a'"
        )
        # The app counted down once when the clock was set.
        db.execute("UPDATE instances SET recent_time_played = -5 WHERE id = 'b'")
        path.mkdir(exist_ok=True)
        shutil.copy(live, path / "app.db")
        log = Path(f"{live}-wal").read_bytes()
        # A change that never got finished, and what an older use left.
        db.execute("BEGIN")
        db.execute("UPDATE instances SET name = 'never'")
        db.execute("COMMIT")
        longer = Path(f"{live}-wal").read_bytes()
        (path / "app.db-wal").write_bytes(longer[: len(log) + (len(longer) - len(log)) // 2])
        db.close()


(HERE / "plain.db").unlink(missing_ok=True)
plain(HERE / "plain.db")
modrinth(HERE / "modrinth")
