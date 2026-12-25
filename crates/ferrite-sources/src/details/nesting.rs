//! How deep the elements of a description are nested.
//!
//! What parses and lays out a description calls itself for each element in
//! another one, and a stack that overflows ends the program. So a stranger's
//! text is measured before it is shown. This is no parser: wherever a text
//! is ambiguous it counts too much rather than too little.
//!
//! The costs go by how much stack gpui-component 1.0.0 took on threads that
//! have 1 MiB, as the main thread has on Windows. Random texts just below
//! [`MAX_COST`] were shown with half of that.

use super::Description;

/// 12 lists or 32 other elements in one another. Of the 400 most downloaded
/// projects of Modrinth, none came above 37.
pub const MAX_COST: usize = 64;

const ELEMENT: usize = 2;
/// Lists, tables, and blocks that are aligned.
const HEAVY: usize = 5;

const HEAVY_NAMES: &[&str] = &["ul", "ol", "menu", "dir", "dl", "dd", "table"];
/// Those that end a paragraph.
const BLOCK_NAMES: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "details",
    "dialog",
    "div",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "main",
    "nav",
    "p",
    "pre",
    "section",
    "summary",
];
const VOID_NAMES: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
/// Elements that end when the one around them ends, or when the next of
/// their kind starts.
const IMPLIED_NAMES: &[&str] = &[
    "dd", "dt", "li", "option", "p", "tbody", "td", "tfoot", "th", "thead", "tr",
];

/// The most that is open at once anywhere in `description`.
pub fn cost(description: &Description) -> usize {
    match description {
        Description::Html(text) => {
            let mut tags = Tags::default();
            tags.read(text);
            tags.most
        }
        Description::Markdown(text) => markdown(text),
    }
}

fn markdown(text: &str) -> usize {
    // HTML in Markdown ends at an empty line, except in these.
    let lower = text.to_ascii_lowercase();
    let is_split = !["<!", "<?", "<pre", "<script", "<style", "<textarea"]
        .iter()
        .any(|start| lower.contains(start));
    let mut most = 0;
    let mut tags = Tags::default();
    for paragraph in paragraphs(text) {
        if is_split {
            tags.open.clear();
            tags.cost = 0;
        }
        tags.most = tags.cost;
        tags.read(paragraph);
        let containers = paragraph.lines().map(containers).max().unwrap_or(0);
        most = most.max(tags.most + containers + emphasis(paragraph));
    }
    most
}

/// The parts of `text` between its empty lines.
fn paragraphs(text: &str) -> Vec<&str> {
    let (mut out, mut start, mut at) = (Vec::new(), 0, 0);
    for line in text.split_inclusive('\n') {
        if line.trim().is_empty() {
            out.push(&text[start..at]);
            start = at;
        }
        at += line.len();
    }
    out.push(&text[start..]);
    out
}

/// What the lists, quotes and footnotes cost that `line` can be in, going by
/// the markers it starts with and how far it is indented: each list in
/// another one is indented by two or more.
fn containers(line: &str) -> usize {
    let (mut spaces, mut cost, mut rest) = (0, 0, line);
    loop {
        let next = rest.trim_start_matches([' ', '\t']);
        let indent = &rest[..rest.len() - next.len()];
        spaces += indent
            .chars()
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum::<usize>();
        let digits = next.len() - next.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let after = if let Some(after) = next.strip_prefix('>') {
            cost += ELEMENT;
            after
        } else if let Some(after) = next.strip_prefix(['-', '+', '*']) {
            if !after.is_empty() && !after.starts_with([' ', '\t']) {
                break;
            }
            cost += HEAVY;
            after
        } else if digits > 0 && next[digits..].starts_with(['.', ')']) {
            cost += HEAVY;
            &next[digits + 1..]
        } else if let Some((_, after)) = next
            .strip_prefix("[^")
            .and_then(|label| label.split_once("]:"))
        {
            cost += HEAVY;
            after
        } else {
            break;
        };
        rest = after;
    }
    match cost {
        0 => 0,
        cost => cost + spaces / 2 * HEAVY,
    }
}

/// What emphasis in emphasis costs in a paragraph of Markdown.
fn emphasis(text: &str) -> usize {
    let (mut open, mut most) = (Vec::new(), 0);
    let mut before = ' ';
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if c == '\\' {
            before = chars.next().map_or(' ', |(_, c)| c);
            continue;
        }
        if !matches!(c, '*' | '_' | '~') {
            before = c;
            continue;
        }
        let mut len = 1;
        while chars.next_if(|(_, next)| *next == c).is_some() {
            len += 1;
        }
        let after = text[start + len..].chars().next().unwrap_or(' ');
        // Underscores inside a word are no emphasis.
        let is_word = |c: char| c == '_' && before.is_alphanumeric() && after.is_alphanumeric();
        let can_open = !after.is_whitespace() && !is_word(c);
        let can_close = !before.is_whitespace() && !is_word(c);
        if can_close && open.last() == Some(&(c, len)) {
            open.pop();
        } else if can_open {
            open.push((c, len));
            // A run of n opens n / 2 elements.
            let elements: usize = open.iter().map(|(_, len)| len.div_ceil(2)).sum();
            most = most.max(elements * ELEMENT);
        }
        before = c;
    }
    most
}

/// The HTML elements that are open.
#[derive(Default)]
struct Tags {
    open: Vec<(String, usize)>,
    cost: usize,
    most: usize,
    /// There is SVG or MathML, in which nothing ends by itself.
    is_foreign: bool,
}

impl Tags {
    fn read(&mut self, text: &str) {
        let mut rest = text;
        while let Some(at) = rest.find('<') {
            rest = &rest[at + 1..];
            let (is_end, tag) = match rest.strip_prefix('/') {
                Some(tag) => (true, tag),
                None => (false, rest),
            };
            if !tag.starts_with(|c: char| c.is_ascii_alphabetic()) {
                continue;
            }
            let end = tag
                .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .unwrap_or(tag.len());
            let name = tag[..end].to_ascii_lowercase();
            let Some(attributes) = attributes(&tag[end..]) else {
                continue;
            };
            rest = &tag[end + attributes.len()..];
            if is_end {
                self.end(&name);
            } else if !VOID_NAMES.contains(&name.as_str()) {
                self.start(name, attributes);
            }
        }
    }

    fn start(&mut self, name: String, attributes: &str) {
        let is_aligned = attributes.to_ascii_lowercase().contains("align");
        let is_list = HEAVY_NAMES.contains(&name.as_str());
        let is_block = is_list || BLOCK_NAMES.contains(&name.as_str());
        let cost = match is_list || is_aligned {
            true => HEAVY,
            false => ELEMENT,
        };
        self.is_foreign |= name == "svg" || name == "math";
        let is_next = IMPLIED_NAMES.contains(&name.as_str()) && self.is_top(&name);
        if !self.is_foreign && (is_next || is_block && self.is_top("p")) {
            self.pop();
        }
        self.open.push((name, cost));
        self.cost += cost;
        self.most = self.most.max(self.cost);
    }

    /// Ends the newest element if it is the one that `name` ends. What is
    /// closed in another order than it was opened stays, as it does for an
    /// HTML parser in some cases.
    fn end(&mut self, name: &str) {
        let implied =
            |(open, _): &&(String, usize)| open != name && IMPLIED_NAMES.contains(&open.as_str());
        let skipped = self.open.iter().rev().take_while(implied).count();
        let at = self.open.len().checked_sub(skipped + 1);
        if at.is_some_and(|at| self.open[at].0 == name) {
            for _ in 0..=skipped {
                self.pop();
            }
        }
    }

    fn is_top(&self, name: &str) -> bool {
        self.open.last().is_some_and(|(open, _)| open == name)
    }

    fn pop(&mut self) {
        if let Some((_, cost)) = self.open.pop() {
            self.cost -= cost;
        }
    }
}

/// What is between the name of a tag and its `>`, which can also be in a
/// quoted value. `None` when the tag does not end.
fn attributes(text: &str) -> Option<&str> {
    let (mut before, mut quote) = (' ', None);
    for (at, c) in text.char_indices() {
        match quote {
            Some(q) if q == c => quote = None,
            Some(_) => {}
            None if c == '>' => return Some(&text[..at]),
            None if matches!(c, '"' | '\'') && before == '=' => quote = Some(c),
            None => {}
        }
        if !c.is_whitespace() {
            before = c;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(text: &str) -> usize {
        cost(&Description::Html(text.into()))
    }

    fn md(text: &str) -> usize {
        cost(&Description::Markdown(text.into()))
    }

    #[test]
    fn counts_what_is_open_at_once() {
        assert_eq!(html("plain"), 0);
        assert_eq!(html("<div><b>x</b></div><div><b>x</b></div>"), 2 * ELEMENT);
        assert_eq!(html("<br><img src=x><hr/><BR/>"), 0);
        assert_eq!(html("<p>a<p>b<p>c<div>d</div>"), ELEMENT);
        assert_eq!(
            html("<ul><li>a<li>b</ul><ul><li>c</li></ul>"),
            HEAVY + ELEMENT
        );
        assert_eq!(html("<div align=\"center\">x</div>"), HEAVY);
        assert_eq!(html("a < b, c <3, <"), 0);
        // Not closed by what is only in a value.
        let hidden = "<div title=\"a>b</div>\">";
        assert_eq!(html(&hidden.repeat(3)), 3 * ELEMENT);
        // Nor in the wrong order.
        assert_eq!(html(&"<span><div></span>".repeat(3)), 6 * ELEMENT);
    }

    #[test]
    fn counts_the_containers_of_markdown() {
        assert_eq!(
            md("- a\n- b\n  - c\n\nText **with** _some_ emphasis"),
            2 * HEAVY
        );
        assert_eq!(md("> - 1. x"), ELEMENT + 3 * HEAVY);
        assert_eq!(md("        indented - code"), 0);
        assert_eq!(md("*a **b *c"), 3 * ELEMENT);
        assert_eq!(md("**a** *b* **c** snake_case_name 2 * 3 * 4"), ELEMENT);
        assert_eq!(md("<div>\n\n<div>\n\n<div>"), ELEMENT);
        assert_eq!(md("<pre>\n\n<div>\n\n<div>"), 3 * ELEMENT);
    }

    #[test]
    fn hostile_descriptions_are_too_deep() {
        let deep = |d: &Description| d.is_too_deep();
        for open in [
            "<div>",
            "<b>",
            "<ul><li>",
            "<table><tr><td>",
            "<span><div></span>",
            "<x y='>'>",
        ] {
            assert!(deep(&Description::Html(open.repeat(300))), "{open}");
            assert!(deep(&Description::Markdown(open.repeat(300))), "{open}");
        }
        for open in ["> ", "- ", "1. ", ">", "*a ", "*a _b ", "[^1]: ", "> * "] {
            assert!(deep(&Description::Markdown(open.repeat(300))), "{open}");
        }
        let lists: String = (0..60)
            .map(|i| format!("{}- a\n", "  ".repeat(i)))
            .collect();
        assert!(deep(&Description::Markdown(lists)));
    }
}
