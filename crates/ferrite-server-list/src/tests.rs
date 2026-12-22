use super::*;

/// A list as the game writes it: two servers, then one from Direct
/// Connect. The first has everything the game stores and a value it does
/// not know.
fn game_file() -> Vec<u8> {
    let entry = |name: &str, address: &str, hidden: i8| {
        let mut c = Compound::default();
        c.set_text(NAME, name);
        c.set_text(ADDRESS, address);
        c.set(HIDDEN, Tag::Byte(hidden));
        c
    };
    let mut first = entry("§aHome§r", "home.example", 0);
    first.set_text(ICON, PNG);
    first.set("acceptTextures", Tag::Byte(1));
    first.set("fromTheFuture", Tag::Raw(3, vec![0, 0, 0, 7]));
    let mut doc = Document::default();
    doc.root.set(
        SERVERS,
        Tag::List {
            kind: COMPOUND,
            items: [
                first,
                entry("Friends", "friends.example:25570", 0),
                entry("Minecraft Server", "direct.example", 1),
            ]
            .map(Tag::Compound)
            .into(),
        },
    );
    doc.root.set_text("other", "kept");
    doc.to_bytes()
}

/// The eight bytes every PNG file starts with.
const PNG: &str = "iVBORw0KGgo=";

fn dir_with(bytes: &[u8]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(SERVERS_FILE), bytes).unwrap();
    dir
}

fn names(list: &ServerList) -> Vec<String> {
    list.servers().iter().map(Server::plain_name).collect()
}

fn all_addresses(list: &ServerList) -> Vec<String> {
    list.items()
        .iter()
        .map(|t| match t {
            Tag::Compound(c) => c.text(ADDRESS).unwrap(),
            _ => panic!("not an entry"),
        })
        .collect()
}

#[test]
fn reads_the_list_without_direct_connect() {
    let dir = dir_with(&game_file());
    let list = ServerList::load(dir.path()).unwrap();
    assert_eq!(names(&list), ["Home", "Friends"]);
    let servers = list.servers();
    assert_eq!(servers[0].name, "§aHome§r");
    assert_eq!(servers[0].icon.as_deref(), Some(&b"\x89PNG\r\n\x1a\n"[..]));
    assert_eq!(servers[1].address, "friends.example:25570");
    assert_eq!(servers[1].icon, None);
}

#[test]
fn an_edit_keeps_everything_else() {
    let dir = dir_with(&game_file());
    let mut list = ServerList::load(dir.path()).unwrap();
    list.edit(0, "Base", "home.example").unwrap();
    list.save().unwrap();
    let list = ServerList::load(dir.path()).unwrap();
    let Tag::Compound(first) = &list.items()[0] else {
        panic!()
    };
    assert_eq!(first.text(NAME).as_deref(), Some("Base"));
    assert_eq!(first.text(ICON).as_deref(), Some(PNG));
    assert_eq!(first.get("acceptTextures"), Some(&Tag::Byte(1)));
    assert!(first.get("fromTheFuture").is_some());
    assert_eq!(list.doc.root.text("other").as_deref(), Some("kept"));
    assert_eq!(
        fs::read(dir.path().join(SERVERS_OLD_FILE)).unwrap(),
        game_file(),
        "the version before is kept"
    );
}

#[test]
fn another_address_drops_what_was_about_the_old_server() {
    let dir = dir_with(&game_file());
    let mut list = ServerList::load(dir.path()).unwrap();
    list.edit(0, "Home", " new.example ").unwrap();
    let Tag::Compound(first) = &list.items()[0] else {
        panic!()
    };
    assert_eq!(first.text(ADDRESS).as_deref(), Some("new.example"));
    assert_eq!(first.get(ICON), None);
    assert_eq!(first.get("acceptTextures"), None);
    assert!(first.get("fromTheFuture").is_some());
}

#[test]
fn adds_before_the_hidden_entries() {
    let dir = dir_with(&game_file());
    let mut list = ServerList::load(dir.path()).unwrap();
    assert_eq!(list.add("", "new.example").unwrap(), 2);
    assert_eq!(names(&list), ["Home", "Friends", "new.example"]);
    // One the player joined through Direct Connect is taken over.
    assert_eq!(list.add("Direct", "direct.example").unwrap(), 3);
    assert_eq!(
        all_addresses(&list),
        [
            "home.example",
            "friends.example:25570",
            "new.example",
            "direct.example"
        ]
    );
    assert_eq!(names(&list)[3], "Direct");
}

#[test]
fn a_hidden_entry_in_front_can_be_added() {
    let dir = dir_with(&game_file());
    let mut list = ServerList::load(dir.path()).unwrap();
    list.items_mut().rotate_right(1);
    assert_eq!(list.add("Direct", "direct.example").unwrap(), 2);
    assert_eq!(names(&list), ["Home", "Friends", "Direct"]);
}

#[test]
fn moves_and_removes_around_hidden_entries() {
    let dir = dir_with(&game_file());
    let mut list = ServerList::load(dir.path()).unwrap();
    list.items_mut().swap(1, 2);
    list.add("Third", "third.example").unwrap();
    list.move_to(2, 0).unwrap();
    assert_eq!(names(&list), ["Third", "Home", "Friends"]);
    assert_eq!(all_addresses(&list)[1], "direct.example", "it stays put");
    list.move_to(0, 1).unwrap();
    assert_eq!(names(&list), ["Home", "Third", "Friends"]);
    assert_eq!(list.remove(1).unwrap().name, "Third");
    assert_eq!(names(&list), ["Home", "Friends"]);
    assert_eq!(list.items().len(), 3);
    assert!(matches!(list.remove(2), Err(ServerListError::Changed)));
    assert!(matches!(list.move_to(0, 2), Err(ServerListError::Changed)));
}

#[test]
fn starts_a_list_where_there_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("not/there/yet");
    let mut list = ServerList::load(&game).unwrap();
    assert_eq!(list.servers(), []);
    list.add("あ🎮", "a.example").unwrap();
    list.save().unwrap();
    assert_eq!(ServerList::load(&game).unwrap().servers()[0].name, "あ🎮");
    assert!(!game.join(SERVERS_OLD_FILE).exists());

    // The game's file after its last server was removed: a list of no type.
    let empty = [10, 0, 0, 9, 0, 7]
        .iter()
        .chain(b"servers")
        .chain(&[0, 0, 0, 0, 0, 0])
        .copied()
        .collect::<Vec<u8>>();
    let dir = dir_with(&empty);
    let mut list = ServerList::load(dir.path()).unwrap();
    list.add("A", "a.example").unwrap();
    list.save().unwrap();
    assert_eq!(names(&ServerList::load(dir.path()).unwrap()), ["A"]);
}

#[test]
fn a_damaged_file_is_not_touched() {
    let mut cut = game_file();
    cut.truncate(60);
    let no_list = {
        let mut doc = Document::default();
        doc.root.set_text(SERVERS, "?");
        doc.to_bytes()
    };
    for bytes in [cut, no_list, Vec::new(), b"\x1f\x8b\x08".to_vec()] {
        let dir = dir_with(&bytes);
        assert!(matches!(
            ServerList::load(dir.path()),
            Err(ServerListError::Damaged { .. })
        ));
        assert_eq!(fs::read(dir.path().join(SERVERS_FILE)).unwrap(), bytes);
    }
}

#[test]
fn does_not_overwrite_a_change_made_meanwhile() {
    let dir = dir_with(&game_file());
    let mut mine = ServerList::load(dir.path()).unwrap();
    let mut game = mine.clone();
    game.remove(0).unwrap();
    game.save().unwrap();
    mine.add("A", "a.example").unwrap();
    assert!(matches!(mine.save(), Err(ServerListError::Changed)));
    let now = ServerList::load(dir.path()).unwrap();
    assert_eq!(names(&now), ["Friends"]);
    // The entry that was shown at 0 is no longer there.
    let shown = &mine.servers()[0];
    assert!(matches!(
        now.still_at(0, shown),
        Err(ServerListError::Changed)
    ));
    assert_eq!(mine.still_at(0, shown).unwrap(), 0);
}

#[test]
fn nothing_is_written_without_a_change() {
    let dir = dir_with(&game_file());
    let mut list = ServerList::load(dir.path()).unwrap();
    list.edit(1, "Friends", "friends.example:25570").unwrap();
    list.save().unwrap();
    assert!(!dir.path().join(SERVERS_OLD_FILE).exists());
}

#[cfg(unix)]
#[test]
fn links_are_not_written_through() {
    let outside = dir_with(&game_file());
    let target = outside.path().join(SERVERS_FILE);
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(&target, dir.path().join(SERVERS_FILE)).unwrap();
    assert!(matches!(
        ServerList::load(dir.path()),
        Err(ServerListError::SymbolicLink(_))
    ));

    // A link planted where the new file goes.
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(&target, dir.path().join("servers.dat.ferrite-tmp")).unwrap();
    let mut list = ServerList::load(dir.path()).unwrap();
    list.add("A", "a.example").unwrap();
    list.save().unwrap();
    assert_eq!(fs::read(&target).unwrap(), game_file());
    assert_eq!(names(&ServerList::load(dir.path()).unwrap()), ["A"]);
}

#[test]
fn finds_by_address_name_or_number() {
    let dir = dir_with(&game_file());
    let mut list = ServerList::load(dir.path()).unwrap();
    assert_eq!(list.find("friends.example:25570").unwrap(), 1);
    assert_eq!(list.find("HOME").unwrap(), 0);
    assert_eq!(list.find("2").unwrap(), 1);
    for unknown in ["0", "3", "direct.example"] {
        assert!(matches!(
            list.find(unknown),
            Err(ServerListError::NotFound(_))
        ));
    }
    // A server that is called by a number is meant by it.
    list.add("1", "one.example").unwrap();
    assert_eq!(list.find("1").unwrap(), 2);
    list.add("home", "home2.example").unwrap();
    assert_eq!(list.find("home").unwrap(), 3, "the exact name wins");
    assert!(matches!(
        list.find("Home"),
        Err(ServerListError::Ambiguous(_))
    ));
}

#[test]
fn checks_names_and_addresses() {
    let dir = dir_with(&game_file());
    let mut list = ServerList::load(dir.path()).unwrap();
    assert!(matches!(
        list.add("A", "https://a.example"),
        Err(ServerListError::Address(_))
    ));
    assert!(matches!(
        list.add(&"a".repeat(129), "a.example"),
        Err(ServerListError::NameTooLong)
    ));
    assert!(matches!(
        list.add("a\nb", "a.example"),
        Err(ServerListError::NameWithControlCharacters)
    ));
    // The game takes any text as an address; renaming such an entry works.
    list.entry_mut(0).set_text(ADDRESS, "not an address");
    list.edit(0, "Odd", "not an address").unwrap();
    assert_eq!(list.servers()[0].name, "Odd");
    assert!(list.edit(0, "Odd", "still not one").is_err());
}
