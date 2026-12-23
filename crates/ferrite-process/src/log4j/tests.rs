use super::*;

/// What `text`, read as a console's output, comes to.
fn decode(text: &str) -> Vec<String> {
    let mut decoder = Decoder::new(|_| "12:34:56".to_owned());
    let mut lines = Vec::new();
    for line in text.lines() {
        decoder.line(line, &mut |l| lines.push(l.to_owned()));
    }
    decoder.finish(&mut |l| lines.push(l.to_owned()));
    lines
}

/// The fixtures are what `LogTest.java` printed with the libraries and
/// the logging configuration of Minecraft 1.7.10 (without the custom level,
/// which that log4j lacks) and 26.4.1, and what it
/// wrote to `logs/latest.log` in the same run (with one time for all).
#[test]
fn the_console_reads_as_the_games_own_log_file() {
    for (console, file) in [
        (
            include_str!("../../fixtures/console-1.7.10.txt"),
            include_str!("../../fixtures/latest-1.7.10.log"),
        ),
        (
            include_str!("../../fixtures/console-26.4.1.txt"),
            include_str!("../../fixtures/latest-26.4.1.log"),
        ),
    ] {
        let mut lines = decode(console);
        // Printed by the program itself, not logged.
        assert_eq!(lines.remove(0), "plain line before");
        assert_eq!(lines.pop().unwrap(), "plain line after");
        // Only in 1.7.10, the file has the origin of a stack frame as well.
        let file = file.replace(" [1.7.10/:?]", "");
        // 26.4.1 writes no control characters into XML.
        let file = match console.contains('\u{fffd}') {
            true => file.replace('\u{1b}', "\u{fffd}"),
            false => file,
        };
        assert_eq!(lines, file.lines().collect::<Vec<_>>());
    }
}

#[test]
fn other_lines_are_unchanged() {
    for line in [
        "",
        "   ",
        "[12:00:00] [main/INFO] [mod/]: plain",
        "  indented",
        "<b>html</b> &amp; ]]> <![CDATA[",
        "</log4j:Event>",
        "<log4j:Event >",
        "<log4j:Event logger=\"a\" timestamp=\"x\" level=\"INFO\" thread=\"main\">",
        "<log4j:Event logger=\"a\" timestamp=\"1\" lev",
    ] {
        assert_eq!(decode(&format!("{line}\n")), [line]);
    }
}

const OPEN: &str = r#"<log4j:Event logger="a.B" timestamp="1" level="WARN" thread="main">"#;

#[test]
fn a_line_is_passed_on_before_the_event_ends() {
    let mut decoder = Decoder::new(|ms| ms.to_string());
    let mut read = |line: &str| {
        let mut lines = Vec::new();
        decoder.line(line, &mut |l| lines.push(l.to_owned()));
        lines
    };
    assert!(read(&format!("  {OPEN}")).is_empty());
    assert_eq!(
        read("    <log4j:Message><![CDATA[one"),
        ["[1] [main/WARN]: one"]
    );
    assert_eq!(read("two"), ["two"]);
    assert_eq!(read("three]]></log4j:Message>"), ["three"]);
    assert_eq!(read("    <log4j:Throwable><![CDATA[a.E: x"), ["a.E: x"]);
    assert_eq!(read("\tat a.B.c(B.java:1)"), ["\tat a.B.c(B.java:1)"]);
    assert!(read("]]></log4j:Throwable>").is_empty());
    assert!(read("  </log4j:Event>").is_empty());
    assert_eq!(read("plain"), ["plain"]);
}

#[test]
fn an_event_cut_off_by_a_crash_is_kept() {
    assert_eq!(decode(OPEN), ["[12:34:56] [main/WARN]: "]);
    assert_eq!(
        decode(&format!("{OPEN}\n    <log4j:Mess")),
        [OPEN, "    <log4j:Mess"]
    );
    assert_eq!(
        decode(&format!("{OPEN}\n<log4j:Message><![CDATA[half a mess")),
        ["[12:34:56] [main/WARN]: half a mess"]
    );
}

#[test]
fn text_around_events_on_the_same_line() {
    let event = |text: &str| {
        format!("{OPEN}<log4j:Message><![CDATA[{text}]]></log4j:Message></log4j:Event>")
    };
    assert_eq!(
        decode(&format!("no line ending  {}{}tail", event("1"), event("2"))),
        [
            "no line ending",
            "[12:34:56] [main/WARN]: 1",
            "[12:34:56] [main/WARN]: 2",
            "tail"
        ]
    );
}

#[test]
fn unknown_parts_of_an_event_are_shown() {
    let text = format!(
        "{OPEN}\n<log4j:Message><![CDATA[m]]></log4j:Message>\n\
         <log4j:NDC><![CDATA[n]]></log4j:NDC>\n</log4j:Event>\nnext"
    );
    assert_eq!(
        decode(&text),
        [
            "[12:34:56] [main/WARN]: m",
            "<log4j:NDC><![CDATA[n]]></log4j:NDC>",
            "next"
        ]
    );
    // An event that never ended does not hide the next one.
    let text = format!("{OPEN}\nnoise\n{OPEN}\n<log4j:Message>m</log4j:Message>\n</log4j:Event>");
    assert_eq!(decode(&text), [OPEN, "noise", "[12:34:56] [main/WARN]: m"]);
}
