use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::thread;

use base64::Engine as _;

use super::*;

/// A PNG header of this size, which is all that is looked at here.
fn png(edge: u32) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend(edge.to_be_bytes());
    png.extend(edge.to_be_bytes());
    png.extend(b"the rest");
    png
}

fn favicon(edge: u32) -> String {
    let data = base64::engine::general_purpose::STANDARD.encode(png(edge));
    format!("data:image/png;base64,{data}")
}

fn var_int(mut n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
    out
}

/// The packet with which a server answers with `json`.
fn status_packet(json: &str) -> Vec<u8> {
    let mut body = vec![0];
    body.extend(var_int(json.len()));
    body.extend(json.as_bytes());
    let mut out = var_int(body.len());
    out.extend(body);
    out
}

/// A server that treats its connections with `serve`, one after the other.
fn server(mut serve: impl FnMut(usize, TcpStream) + Send + 'static) -> Address {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for (i, stream) in listener.incoming().enumerate() {
            serve(i, stream.unwrap());
        }
    });
    format!("127.0.0.1:{port}").parse().unwrap()
}

/// What the client of 1.7 and later sends to ask for the status.
fn modern_request(host: &str, port: u16) -> Vec<u8> {
    let mut hello = vec![0, 0xff, 0xff, 0xff, 0xff, 0x0f, host.len() as u8];
    hello.extend(host.as_bytes());
    hello.extend(port.to_be_bytes());
    hello.push(1);
    let mut request = vec![hello.len() as u8];
    request.extend(hello);
    request.extend([1, 0]);
    request
}

fn no_srv(_: &str) -> Vec<srv::Record> {
    Vec::new()
}

fn ask(address: &Address) -> Result<Status, StatusError> {
    query_within(address, Duration::from_secs(5), no_srv)
}

/// Asks a server that answers with these bytes and closes.
fn ask_one_that_sends(answer: Vec<u8>) -> Result<Status, StatusError> {
    ask(&server(move |_, mut stream| {
        let _ = stream.read(&mut [0; 512]);
        let _ = stream.write_all(&answer);
    }))
}

#[test]
fn asks_like_the_game_and_reads_the_answer() {
    let json = serde_json::json!({
        "version": {"name": "§cPaper 1.21.1", "protocol": 767},
        "players": {"max": 100, "online": 3, "sample": [
            {"name": "Alex", "id": "00000000-0000-0000-0000-000000000000"},
            {"name": "§aSteve", "id": "x"}, {"name": ""}, 7,
        ]},
        "description": {"text": "Hello\n", "extra": [{"text": "you", "color": "gold"}]},
        "favicon": favicon(64),
        "enforcesSecureChat": true,
    });
    let answer = status_packet(&json.to_string());
    let address = server(move |_, mut stream| {
        let port = stream.local_addr().unwrap().port();
        let expected = modern_request("127.0.0.1", port);
        let mut request = vec![0; expected.len()];
        stream.read_exact(&mut request).unwrap();
        assert_eq!(request, expected);
        // Slowly, in two pieces.
        let (a, b) = answer.split_at(40);
        stream.write_all(a).unwrap();
        thread::sleep(Duration::from_millis(300));
        stream.write_all(b).unwrap();
        let mut ping = [0; 10];
        stream.read_exact(&mut ping).unwrap();
        assert_eq!(ping[..2], [9, 1]);
        stream.write_all(&ping).unwrap();
    });
    let status = ask(&address).unwrap();
    assert_eq!(status.motd_text(), "Hello\nyou");
    assert_eq!(status.motd[1][0].color, Some([0xff, 0xaa, 0]));
    assert_eq!(status.version.as_deref(), Some("Paper 1.21.1"));
    assert_eq!(status.icon, Some(png(64)));
    assert_eq!(
        status.players,
        Some(Players {
            online: 3,
            max: 100,
            sample: vec!["Alex".into(), "Steve".into()]
        })
    );
    // The ping is the small message's, not the slow status's.
    assert!(status.ping < Duration::from_millis(250), "{status:?}");
}

#[test]
fn a_server_may_leave_things_out_and_not_answer_the_ping() {
    let status = ask_one_that_sends(status_packet("{}")).unwrap();
    assert_eq!(status.motd, Vec::<Line>::new());
    assert_eq!(
        (status.players, status.version, status.icon),
        (None, None, None)
    );
    // Values of the wrong kind count as left out.
    let odd =
        r#"{"players": {"online": "3", "max": 5}, "version": 1, "favicon": [], "description": 5}"#;
    let status = ask_one_that_sends(status_packet(odd)).unwrap();
    assert_eq!((status.motd_text().as_str(), status.players), ("5", None));
}

#[test]
fn takes_only_icons_of_the_games_size() {
    for icon in [
        favicon(4096),
        favicon(63),
        "https://example.org/a.png".into(),
        "data:image/png;base64,AAAA".into(),
        "data:image/png;base64,???".into(),
    ] {
        let json = serde_json::json!({ "favicon": icon }).to_string();
        let status = ask_one_that_sends(status_packet(&json)).unwrap();
        assert_eq!(status.icon, None, "{icon}");
    }
}

#[test]
fn what_is_no_minecraft_server_is_said_to_be_none() {
    let mut announces_much = vec![0xff, 0xff, 0x7f, 0];
    announces_much.extend([0xff, 0xff, 0x7f]);
    for answer in [
        b"HTTP/1.1 400 Bad Request\r\n\r\n".to_vec(),
        b"SSH-2.0-OpenSSH_9.9\r\n".to_vec(),
        vec![],
        vec![0],
        vec![0xff; 40],
        announces_much,
        status_packet("[]"),
        status_packet("{\"description\":"),
        status_packet(&"[".repeat(100_000)),
        // The text is longer than its packet.
        vec![3, 0, 9, b'{'],
    ] {
        let shown = String::from_utf8_lossy(&answer[..answer.len().min(20)]).into_owned();
        let result = ask_one_that_sends(answer);
        assert!(
            matches!(result, Err(StatusError::NotMinecraft)),
            "{shown:?}: {result:?}"
        );
    }
}

/// The answer of a server from before 1.7.
fn kick(text: &str) -> Vec<u8> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out = vec![0xff];
    out.extend((units.len() as u16).to_be_bytes());
    out.extend(units.iter().flat_map(|u| u.to_be_bytes()));
    out
}

#[test]
fn asks_old_servers_the_old_way() {
    let newer = ["§1", "78", "1.6.4", "§aOld サーバー", "2", "20"].join("\0");
    for (answer, version) in [
        (newer, Some("1.6.4")),
        ("Old サーバー§2§20".to_owned(), None),
    ] {
        let status = ask(&server(move |i, mut stream| {
            if i % 2 == 0 {
                // It does not know the newer request.
                let _ = stream.read(&mut [0; 512]);
                let _ = stream.write_all(&kick("Protocol error"));
                return;
            }
            let mut start = [0; 3];
            stream.read_exact(&mut start).unwrap();
            assert_eq!(start, [0xfe, 0x01, 0xfa]);
            stream.write_all(&kick(&answer)).unwrap();
            // Wait for the client to close, so nothing it sent is unread.
            let _ = stream.read_to_end(&mut Vec::new());
        }))
        .unwrap();
        assert_eq!(status.motd_text(), "Old サーバー");
        assert_eq!(status.version.as_deref(), version);
        let players = status.players.unwrap();
        assert_eq!((players.online, players.max), (2, 20));
    }
}

#[test]
fn a_server_that_is_off_or_silent_does_not_hold_anything_up() {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
    let closed = closed.unwrap().to_string().parse().unwrap();
    assert!(matches!(ask(&closed), Err(StatusError::Unreachable(_))));

    // One that never answers, and one that sends a byte now and then.
    let silent = server(|_, stream| {
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(5));
            drop(stream);
        });
    });
    let dripping = server(|_, mut stream| {
        thread::spawn(move || {
            for b in status_packet(&" ".repeat(1000)) {
                if stream.write_all(&[b]).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
    });
    for address in [silent, dripping] {
        let started = Instant::now();
        let result = query_within(&address, Duration::from_millis(600), no_srv);
        assert!(matches!(result, Err(StatusError::TimedOut)), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}

#[test]
fn follows_the_dns_entry_and_still_names_the_address_from_the_list() {
    let (tell, told) = std::sync::mpsc::channel();
    let real = server(move |_, mut stream| {
        let mut request = [0; 512];
        let n = stream.read(&mut request).unwrap();
        tell.send(request[..n].to_vec()).unwrap();
        stream.write_all(&status_packet("{}")).unwrap();
    });
    let entry = |name: &str| {
        assert_eq!(name, "_minecraft._tcp.play.example.org");
        vec![srv::Record {
            priority: 0,
            weight: 0,
            port: real.port.unwrap(),
            host: "127.0.0.1.".into(),
        }]
    };
    let listed: Address = "play.example.org".parse().unwrap();
    query_within(&listed, Duration::from_secs(5), entry).unwrap();
    assert_eq!(
        told.recv().unwrap(),
        modern_request("play.example.org", 25565)
    );
}

#[test]
fn asks_the_dns_only_where_the_game_does() {
    let entry = |_: &str| {
        vec![srv::Record {
            priority: 0,
            weight: 0,
            port: 1,
            host: "other.example".into(),
        }]
    };
    let other = ("other.example".to_owned(), 1);
    assert_eq!(target("a.example", None, entry), other);
    assert_eq!(target("a.example", Some(25565), entry), other);
    for (host, port) in [
        ("a.example", Some(25566)),
        ("192.0.2.1", None),
        ("::1", None),
        ("localhost", None),
    ] {
        let expected = (host.to_owned(), port.unwrap_or(25565));
        assert_eq!(target(host, port, entry), expected);
    }
    assert_eq!(
        ascii_host("サーバー.example").unwrap(),
        "xn--vckucxgb.example"
    );
    assert_eq!(ascii_host("my_server.lan").unwrap(), "my_server.lan");
}

#[test]
fn unknown_hosts_are_named() {
    let address: Address = "no-such-server.invalid".parse().unwrap();
    match ask(&address) {
        Err(StatusError::UnknownHost(host)) => assert_eq!(host, "no-such-server.invalid"),
        other => panic!("{other:?}"),
    }
}
