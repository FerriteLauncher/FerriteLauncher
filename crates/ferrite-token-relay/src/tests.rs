use std::io::{Read, Write};
use std::net::TcpStream;

use ferrite_net::memory::MemoryTransport;
use serde_json::{Value, json};

use super::*;

const TOKEN: &str = "the-real-token";
const PLAYER: &str = "069a79f444e94726a5befca90e38aaf5";
const JOIN: &str = "https://sessionserver.mojang.com/session/minecraft/join";
const SERVICES: &str = "https://api.minecraftservices.com";
const LIST: &str = "https://discovery.minecraftservices.com/minecraft/client";

struct Game {
    relay: Relay,
    mojang: Arc<MemoryTransport>,
    events: Arc<Mutex<Vec<Event>>>,
}

fn game(addresses: Addresses) -> Game {
    let mojang = Arc::new(MemoryTransport::new());
    let events = Arc::new(Mutex::new(Vec::new()));
    let told = events.clone();
    let relay = Relay::start(Options {
        client: Client::new(mojang.clone()),
        services: Services::default(),
        addresses,
        player: PLAYER.into(),
        token: TOKEN.into(),
        on_event: Arc::new(move |e| lock(&told).push(e)),
    })
    .unwrap();
    Game {
        relay,
        mojang,
        events,
    }
}

impl Game {
    fn ask(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
        ask(self.relay.port(), method, path, headers, body)
    }

    /// As the game asks: with what it believes to be its token.
    fn ask_signed_in(&self, method: &str, path: &str) -> (u16, String) {
        let bearer = format!("Bearer {}", self.relay.stand_in());
        self.ask(method, path, &[("Authorization", &bearer)], "")
    }

    fn join(&self, path: &str, token: &str, player: &str) -> u16 {
        let body =
            json!({"accessToken": token, "selectedProfile": player, "serverId": "-1f"}).to_string();
        self.ask("POST", path, &[], &body).0
    }

    /// The tokens in the requests that reached Mojang's servers.
    fn sent_tokens(&self) -> Vec<Option<String>> {
        self.mojang
            .requests()
            .iter()
            .map(|r| {
                let body = match &r.body {
                    Body::Raw { bytes, .. } => serde_json::from_slice(bytes).unwrap_or_default(),
                    _ => Value::Null,
                };
                let header = |name: &str| {
                    let found = r.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
                    found.map(|(_, v)| v.clone())
                };
                let from_body = body["accessToken"].as_str().map(str::to_owned);
                header("authorization").or(header("cookie")).or(from_body)
            })
            .collect()
    }
}

fn ask(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut text = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    stream
        .write_all(format!("{text}\r\n{body}").as_bytes())
        .unwrap();
    let mut got = String::new();
    stream.read_to_string(&mut got).unwrap();
    let status = got.split(' ').nth(1).unwrap().parse().unwrap();
    let body = got.split_once("\r\n\r\n").unwrap().1.to_owned();
    (status, body)
}

#[test]
fn the_game_joins_a_server_with_the_real_token() {
    let game = game(Addresses::PerServer);
    game.mojang.route(JOIN, 204, "");
    let stand_in = game.relay.stand_in().to_owned();
    assert_ne!(stand_in, TOKEN);
    let path = "/session/session/minecraft/join";
    assert_eq!(game.join(path, &stand_in, PLAYER), 204);
    let dashed = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
    assert_eq!(game.join(path, &stand_in, dashed), 204);
    // Another account of the player, from a mod that changes accounts.
    assert_eq!(game.join(path, "another", "another"), 204);
    // Not as somebody else.
    assert_eq!(game.join(path, &stand_in, "another"), 204);
    let sent: Vec<_> = game.sent_tokens().into_iter().flatten().collect();
    assert_eq!(sent, [TOKEN, TOKEN, "another", &stand_in]);
    assert_eq!(*lock(&game.events), [Event::Joined, Event::Joined]);
}

#[test]
fn only_what_the_game_does_gets_the_token() {
    let game = game(Addresses::PerServer);
    game.mojang
        .route(&format!("{SERVICES}/player/attributes"), 200, "{\"a\":1}");
    let (status, body) = game.ask_signed_in("GET", "/services/player/attributes");
    assert_eq!((status, body.as_str()), (200, "{\"a\":1}"));
    assert_eq!(game.sent_tokens(), [Some(format!("Bearer {TOKEN}"))]);
    for (method, path) in [
        ("PUT", "/services/minecraft/profile/name/Other"),
        ("PUT", "/services/minecraft/profile/name/Other"),
        ("POST", "/services/minecraft/profile/skins"),
        ("DELETE", "/services/player/attributes"),
        ("GET", "/services/player/attributes/../../minecraft/profile"),
        ("GET", "/services//player/attributes"),
    ] {
        assert_eq!(game.ask_signed_in(method, path).0, 403, "{method} {path}");
    }
    assert_eq!(game.ask_signed_in("GET", "/other").0, 404);
    assert_eq!(game.ask_signed_in("GET", "/servicesx/a").0, 404);
    assert_eq!(game.mojang.requests().len(), 1);
    let events = lock(&game.events);
    assert_eq!(events.len(), 5, "each told once: {events:?}");
    assert_eq!(
        events[0],
        Event::Refused("PUT /minecraft/profile/name/Other".into())
    );
}

#[test]
fn the_token_goes_only_where_the_game_puts_it() {
    let game = game(Addresses::PerServer);
    let stand_in = game.relay.stand_in().to_owned();
    let bearer = format!("Bearer {stand_in}");
    // A server may keep or show what is in another header or in a body.
    let body = json!({"accessToken": stand_in, "selectedProfile": PLAYER}).to_string();
    let headers = [("Authorization", bearer.as_str()), ("X-Note", &stand_in)];
    game.ask("POST", "/services/player/report", &headers, &body);
    let sent = game.mojang.requests().remove(0);
    let with_token: Vec<_> = sent
        .headers
        .iter()
        .filter(|(_, v)| v.contains(TOKEN))
        .map(|(n, _)| n.to_lowercase())
        .collect();
    assert_eq!(with_token, ["authorization"]);
    let Body::Raw { bytes, .. } = &sent.body else {
        panic!("{:?}", sent.body)
    };
    assert_eq!(bytes, body.as_bytes());
    assert!(!sent.follows_redirects);
}

#[test]
fn a_mod_cannot_fill_the_memory_with_refused_requests() {
    let game = game(Addresses::PerServer);
    for i in 0..TOLD + 5 {
        let path = format!("/services/minecraft/profile/name/N{i}");
        assert_eq!(game.ask_signed_in("PUT", &path).0, 403);
    }
    assert_eq!(lock(&game.events).len(), TOLD);
}

#[test]
fn a_request_without_the_stand_in_goes_on_as_it_is() {
    let game = game(Addresses::PerServer);
    let profile = "/session/minecraft/profile/abc?unsigned=true";
    let url = format!("https://sessionserver.mojang.com{profile}");
    game.mojang.route(&url, 200, "{}");
    assert_eq!(
        game.ask("GET", &format!("/session{profile}"), &[], "").0,
        200
    );
    let skins = format!("{SERVICES}/minecraft/profile/skins");
    game.mojang.route(&skins, 200, "{}");
    let own = [("Authorization", "Bearer another")];
    let path = "/services/minecraft/profile/skins";
    assert_eq!(game.ask("POST", path, &own, "{}").0, 200);
    assert_eq!(game.sent_tokens(), [None, Some("Bearer another".into())]);
}

#[test]
fn the_token_never_comes_back() {
    let game = game(Addresses::PerServer);
    game.mojang.route(
        &format!("{SERVICES}/player/attributes"),
        200,
        format!("{{\"you sent\":\"{TOKEN}\"}}"),
    );
    let (status, body) = game.ask_signed_in("GET", "/services/player/attributes");
    assert_eq!(status, 502);
    assert!(!body.contains(TOKEN));
}

#[test]
fn the_list_of_addresses_leads_to_the_relay() {
    let game = game(Addresses::List);
    let moved = "https://join.minecraftservices.com/join";
    game.mojang.route(
        LIST,
        200,
        json!({"environment": "prod", "discovery": {
            "session": {"endpoints": {
                "join": {"uri": moved},
                "verify": {"uri": "https://sessionserver.mojang.com/session/minecraft/hasJoined"},
            }},
            "player": {"endpoints": {
                "getAttributes": {"uri": format!("{SERVICES}/player/attributes")},
                "getFriends": {"uri": "https://minecraftservices.com.a.example/friends"},
                "getBlocklist": {"uri": "http://api.minecraftservices.com/privacy/blocklist"},
                "newer": {"uri": format!("{SERVICES}/newer")},
            }},
        }})
        .to_string(),
    );
    game.mojang.route(moved, 204, "");
    let (status, list) = game.ask("GET", "/list", &[], "");
    assert_eq!(status, 200);
    let list: Value = serde_json::from_str(&list).unwrap();
    let uri = |place: &str| {
        let uri = &list["discovery"];
        let (group, name) = place.split_once('/').unwrap();
        uri[group]["endpoints"][name]["uri"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let relay = format!("http://127.0.0.1:{}", game.relay.port());
    assert_eq!(uri("session/join"), format!("{relay}/listed/session/join"));
    assert_eq!(
        uri("player/getAttributes"),
        format!("{relay}/listed/player/getAttributes")
    );
    // Not asked with the token, not Mojang's, or not known: as they were.
    for place in [
        "session/verify",
        "player/getFriends",
        "player/getBlocklist",
        "player/newer",
    ] {
        assert!(!uri(place).starts_with(&relay), "{place}");
    }
    let stand_in = game.relay.stand_in().to_owned();
    assert_eq!(game.join("/listed/session/join", &stand_in, PLAYER), 204);
    assert_eq!(game.sent_tokens(), [None, Some(TOKEN.into())]);
    assert_eq!(*lock(&game.events), [Event::Joined]);
    assert_eq!(game.ask_signed_in("GET", "/listed/player/newer").0, 404);
}

#[test]
fn realms_gets_the_token_in_its_cookie() {
    let game = game(Addresses::PerServer);
    let account = Account {
        client: Client::new(game.mojang.clone()),
        services: Services::default(),
        addresses: Addresses::PerServer,
        player: PLAYER.into(),
        token: TOKEN.into(),
        stand_in: "stand-in".into(),
        on_event: Arc::new(|_| {}),
        listed: Mutex::default(),
        refused: Mutex::default(),
        other_realms: AtomicBool::new(false),
    };
    let usual = "https://pc.realms.minecraft.net";
    let other = "https://java.frontendlegacy.realms.minecraft-services.net";
    let api = "https://java.frontend.realms.minecraft-services.net";
    game.mojang
        .route(&format!("{usual}/feature/v1"), 200, "[\"realms_in_aks\"]");
    let get = |target: &str| {
        let request = Request {
            method: "GET".into(),
            target: target.into(),
            headers: vec![
                (
                    "Cookie".into(),
                    format!("sid=token:stand-in:{PLAYER};user=Alex"),
                ),
                ("X-Realms-Platform".into(), "Java".into()),
            ],
            body: Vec::new(),
        };
        assert!(account.is_named_by(&request));
        realms::answer(&account, &request)
    };
    get("/worlds");
    get("/feature/v1");
    get("/worlds");
    get("/api/v1.0/invite/codes?realmId=1");
    let requests = game.mojang.requests();
    let urls: Vec<_> = requests.iter().map(|r| r.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            format!("{usual}/worlds"),
            format!("{usual}/feature/v1"),
            format!("{other}/worlds"),
            format!("{api}/api/v1.0/invite/codes?realmId=1"),
        ]
    );
    let cookie = format!("sid=token:{TOKEN}:{PLAYER};user=Alex");
    assert_eq!(requests[0].headers, [("Cookie".to_owned(), cookie)]);
}

#[test]
fn games_share_the_port_of_realms() {
    let first = game(Addresses::PerServer);
    let second = game(Addresses::List);
    // Another program may have the port here.
    if !first.relay.has_realms() {
        return;
    }
    assert!(second.relay.has_realms());
    let ask = |stand_in: &str| {
        let cookie = format!("sid=token:{stand_in}:{PLAYER}");
        ask(8080, "GET", "/worlds", &[("Cookie", &cookie)], "").0
    };
    let gone = first.relay.stand_in().to_owned();
    assert_eq!(ask(&gone), 404, "sent on");
    assert_eq!(ask(second.relay.stand_in()), 404, "sent on");
    assert_eq!(first.mojang.requests().len(), 1);
    drop(first);
    assert_eq!(ask(&gone), 401);
}

#[test]
fn which_addresses_may_get_the_token() {
    let usual = Services::at("https://api.minecraftservices.com/");
    assert_eq!(usual, Services::default());
    for (url, trusted) in [
        ("https://api.minecraftservices.com/friends", true),
        ("https://a.b.minecraft-services.net", true),
        ("http://api.minecraftservices.com/friends", false),
        ("https://xminecraftservices.com/", false),
        ("https://a.example/.mojang.com", false),
        ("https://a.example?.mojang.com", false),
        ("https://a@b.example\\.mojang.com/", false),
        ("https://me:x@api.mojang.com/", false),
        ("https://api.mojang.com:444/", false),
    ] {
        assert_eq!(usual.trusts(url), trusted, "{url}");
    }
    let test = Services::at("http://127.0.0.1:9");
    assert_eq!(test.list, "http://127.0.0.1:9/minecraft/client");
    assert!(test.trusts("http://127.0.0.1:9/friends"));
    assert!(!test.trusts("http://127.0.0.1:99/friends"));
}

#[test]
fn what_the_game_is_told() {
    let game = game(Addresses::PerServer);
    let port = game.relay.port();
    let args = game.relay.jvm_args();
    let session = format!("-Dminecraft.api.session.host=http://127.0.0.1:{port}/session");
    assert!(args.contains(&session), "{args:?}");
    assert!(!args.iter().any(|a| a.contains(TOKEN)));
    let realms = args.contains(&"-Drealms.environment=local".to_owned());
    assert_eq!(realms, game.relay.has_realms());
}

/// On Windows another program listens for the game and brings its
/// connections; here a listener of the test stands in for it.
#[test]
fn a_relay_that_does_not_listen_answers_what_is_brought() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mojang = Arc::new(MemoryTransport::new());
    mojang.route(JOIN, 204, "");
    let relay = Relay::without_listening(
        Options {
            client: Client::new(mojang.clone()),
            services: Services::default(),
            addresses: Addresses::PerServer,
            player: PLAYER.into(),
            token: TOKEN.into(),
            on_event: Arc::new(|_| {}),
        },
        port,
        true,
    )
    .unwrap();
    assert_eq!(relay.ports(), [port, realms::PORT]);
    let session = format!("-Dminecraft.api.session.host=http://127.0.0.1:{port}/session");
    assert!(relay.jvm_args().contains(&session));
    assert!(
        relay
            .jvm_args()
            .contains(&"-Drealms.environment=local".to_owned())
    );
    let answerer = relay.answerer().unwrap();
    let bring = |realms: bool| {
        let (stream, _) = listener.accept().unwrap();
        answerer.serve(stream, realms).unwrap();
    };
    let stand_in = relay.stand_in().to_owned();
    let body = json!({"accessToken": stand_in, "selectedProfile": PLAYER, "serverId": "-1f"});
    let asking = std::thread::spawn(move || {
        let path = "/session/session/minecraft/join";
        ask(port, "POST", path, &[], &body.to_string()).0
    });
    bring(false);
    assert_eq!(asking.join().unwrap(), 204);
    let sent = mojang.requests();
    assert!(matches!(&sent[0].body, Body::Raw { bytes, .. } if contains(bytes, TOKEN.as_bytes())));
    // Realms' port is another; a request there that names nobody is refused.
    let asking = std::thread::spawn(move || ask(port, "GET", "/worlds", &[], "").0);
    bring(true);
    // The Host says the relay's port, not Realms'.
    assert_eq!(asking.join().unwrap(), 403);
    assert!(
        Relay::start(Options {
            client: Client::new(mojang),
            services: Services::default(),
            addresses: Addresses::PerServer,
            player: PLAYER.into(),
            token: TOKEN.into(),
            on_event: Arc::new(|_| {}),
        })
        .unwrap()
        .answerer()
        .is_none()
    );
}
