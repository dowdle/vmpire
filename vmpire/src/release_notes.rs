//! The release notes: the last chapter of the User's Guide, as a page.

use crate::web::{Auth, Chrome, S, chrome, denied, render};
use askama::Template;
use axum::extract::State;
use axum::response::Response;

const GUIDE: &str = include_str!("../../docs/USERS-GUIDE.md");

/// What to try in a test version.
const TESTING: &str = include_str!("../../docs/TESTING.md");

/// One part of what to test.
struct Part {
    title: String,
    /// What to know first (HTML).
    intro: String,
    /// What to try (HTML), and whether it has passed already.
    steps: Vec<(String, bool)>,
}

struct Version {
    /// Such as "0.8.0 (December 2026)".
    title: String,
    html: String,
    installed: bool,
}

#[derive(Template)]
#[template(path = "release_notes.html")]
struct Page {
    c: Chrome,
    versions: Vec<Version>,
    /// For test versions only.
    testing: Vec<Part>,
}

/// For administrators, like the dashboard with its link to it.
pub(crate) async fn page(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let testing = if is_test(crate::VERSION) { parts(TESTING) } else { vec![] };
    render(Page { testing, c: chrome(&st, s, "dashboard").await, versions: versions(GUIDE, env!("CARGO_PKG_VERSION")) })
}

/// Such as 0.8.1-0.6.test.fc45.
fn is_test(version: &str) -> bool {
    version.split('.').any(|p| p == "test")
}

/// The parts of TESTING.md: a heading, a paragraph if there is one, and
/// steps of one line each.
fn parts(text: &str) -> Vec<Part> {
    let mut all: Vec<Part> = vec![];
    for l in text.lines() {
        if let Some(t) = l.strip_prefix("## ") {
            all.push(Part { title: t.into(), intro: String::new(), steps: vec![] });
            continue;
        }
        let Some(p) = all.last_mut() else { continue };
        if let Some(t) = l.strip_prefix("- [ ] ") {
            p.steps.push((inline(t), false));
        } else if let Some(t) = l.strip_prefix("- [x] ") {
            p.steps.push((inline(t), true));
        } else if !l.is_empty() {
            p.intro += &inline(l);
        }
    }
    all
}

/// The versions in the guide's chapter, newest first.
fn versions(guide: &str, installed: &str) -> Vec<Version> {
    let chapter = guide.lines().skip_while(|l| !(l.starts_with("## ") && l.ends_with(". Release notes"))).skip(1).take_while(|l| !l.starts_with("## "));
    let mut all: Vec<(&str, Vec<&str>)> = vec![];
    for l in chapter {
        if let Some(t) = l.strip_prefix("### ") {
            all.push((t.trim(), vec![]));
        } else if let Some((_, lines)) = all.last_mut() {
            lines.push(l);
        }
    }
    let version = |(t, lines): (&str, Vec<&str>)| Version { title: t.into(), html: blocks(&lines), installed: t.split(' ').next() == Some(installed) };
    all.into_iter().map(version).collect()
}

/// Paragraphs and lists (in lists too), which is all the chapter has.
fn blocks(lines: &[&str]) -> String {
    let mut out = String::new();
    // the indents of the lists that are open
    let mut lists: Vec<usize> = vec![];
    let mut text = String::new();
    fn flush(text: &mut String, out: &mut String, in_list: bool) {
        if !text.is_empty() {
            let t = inline(text);
            *out += &if in_list { t } else { format!("<p>{t}</p>\n") };
            text.clear();
        }
    }
    for l in lines {
        let indent = l.len() - l.trim_start().len();
        let l = l.trim();
        if l.is_empty() {
            flush(&mut text, &mut out, !lists.is_empty());
            continue;
        }
        let item = l.strip_prefix("- ");
        // (what is left of a list's item belongs to the item, unless a blank line came first)
        if item.is_some() || (text.is_empty() && indent == 0) {
            flush(&mut text, &mut out, !lists.is_empty());
            while lists.last().is_some_and(|i| *i > indent || item.is_none()) {
                lists.pop();
                out += "</li></ul>\n";
            }
        }
        match item {
            Some(t) => {
                if lists.last() == Some(&indent) {
                    out += "</li>\n<li>";
                } else {
                    lists.push(indent);
                    out += "<ul><li>";
                }
                text += t;
            }
            None => {
                if !text.is_empty() {
                    text.push(' ');
                }
                text += l;
            }
        }
    }
    flush(&mut text, &mut out, !lists.is_empty());
    for _ in lists {
        out += "</li></ul>\n";
    }
    out
}

/// `code`, **bold**, *emphasis* and links, of which only the text is left:
/// they lead to other parts of the guide.
fn inline(t: &str) -> String {
    let mut out = String::new();
    let mut rest = t;
    let mut open: Vec<&str> = vec![];
    while let Some(c) = rest.chars().next() {
        if c == '`'
            && let Some((code, after)) = rest[1..].split_once('`')
        {
            out += &format!("<code>{}</code>", escape(code));
            rest = after;
        } else if c == '['
            && let Some((text, after)) = rest[1..].split_once("](")
            && let Some((_, after)) = after.split_once(')')
        {
            out += &inline(text);
            rest = after;
        } else if c == '*' {
            let (mark, tag) = if rest.starts_with("**") { ("**", "strong") } else { ("*", "em") };
            rest = &rest[mark.len()..];
            if open.last() == Some(&tag) {
                open.pop();
                out += &format!("</{tag}>");
            } else if rest.contains(mark) {
                open.push(tag);
                out += &format!("<{tag}>");
            } else {
                out += mark;
            }
        } else {
            out += &escape(&rest[..c.len_utf8()]);
            rest = &rest[c.len_utf8()..];
        }
    }
    for tag in open.iter().rev() {
        out += &format!("</{tag}>");
    }
    out
}

fn escape(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_becomes_html() {
        let t = ["Intro <b> of", "two lines.", "", "- **One:** `a*b` and", "  more ([section 2](#2-x)).", "    - inner", "      text", "- Two *it*", "", "After."];
        assert_eq!(
            blocks(&t),
            "<p>Intro &lt;b&gt; of two lines.</p>\n<ul><li><strong>One:</strong> <code>a*b</code> and more (section 2).<ul><li>inner text</li></ul>\n</li>\n<li>Two <em>it</em></li></ul>\n<p>After.</p>\n"
        );
    }

    /// The list is for this version, and shown for tests of it only.
    #[test]
    fn what_to_test() {
        assert!(is_test("0.8.1-0.6.test.fc45") && !is_test("0.8.1-1.fc45") && !is_test("0.8.1"));
        assert_eq!(TESTING.lines().next().unwrap(), concat!("# What to test in VMpire ", env!("CARGO_PKG_VERSION")));
        for p in parts(TESTING) {
            assert!(!p.steps.is_empty(), "{}", p.title);
            for t in p.steps.iter().map(|s| &s.0).chain([&p.intro]) {
                assert!(!t.contains("**") && !t.contains('`') && !t.contains("[ ]"), "{t}");
            }
        }
    }

    /// The guide has notes for this version, and nothing is left as it was written.
    #[test]
    fn guide_has_them() {
        let v = versions(GUIDE, env!("CARGO_PKG_VERSION"));
        assert!(v.len() >= 14 && v[0].installed && v.iter().filter(|v| v.installed).count() == 1, "{:?}", v.iter().map(|v| &v.title).collect::<Vec<_>>());
        assert!(v.last().unwrap().title.starts_with("0.1.0"));
        for v in v {
            assert!(v.html.len() > 50, "{}", v.title);
            for tag in ["ul", "li", "p", "strong", "em", "code"] {
                let n = |t: String| v.html.matches(&t).count();
                assert_eq!(n(format!("<{tag}>")), n(format!("</{tag}>")), "{} {tag}", v.title);
            }
            assert!(!v.html.contains("**") && !v.html.contains("]("), "{}", v.html);
        }
    }
}
