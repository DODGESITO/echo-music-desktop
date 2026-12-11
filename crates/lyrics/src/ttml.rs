//! Apple-style TTML (BetterLyrics, Paxsenix) to the Echo line format the parser reads:
//! `[mm:ss.xx]{agent:v1}text` followed by `<word:start:end|...>`. Port of `TTMLParser`.

use roxmltree::{Document, Node};
use std::fmt::Write;

struct Span {
    text: String,
    start: f64,
    end: f64,
    space_after: bool,
}

struct Line {
    text: String,
    start: f64,
    words: Vec<(String, f64, f64)>,
    agent: Option<String>,
    background: Vec<Line>,
}

pub fn to_lrc(ttml: &str) -> Option<String> {
    let doc = Document::parse(ttml).ok()?;
    let mut out = String::new();
    for p in doc.descendants().filter(|n| n.has_tag_name("p")) {
        let Some(begin) = p.attribute("begin") else {
            continue;
        };
        let start = parse_time(begin);
        let Some(line) = parse_block(p, start, attr(p, "agent")) else {
            continue;
        };
        write_line(&mut out, &line, false);
        for bg in &line.background {
            write_line(&mut out, bg, true);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn write_line(out: &mut String, line: &Line, background: bool) {
    let ms = (line.start * 1000.0) as i64;
    let marker = if background {
        "{bg}".to_string()
    } else {
        line.agent
            .as_ref()
            .map(|a| format!("{{agent:{a}}}"))
            .unwrap_or_default()
    };
    let _ = writeln!(
        out,
        "[{:02}:{:02}.{:02}]{marker}{}",
        ms / 60_000,
        (ms % 60_000) / 1000,
        (ms % 1000) / 10,
        line.text
    );
    if !line.words.is_empty() {
        let words: Vec<String> = line
            .words
            .iter()
            .map(|(w, s, e)| format!("{w}:{s}:{e}"))
            .collect();
        let _ = writeln!(out, "<{}>", words.join("|"));
    }
}

/// Attribute by local name, whatever its namespace prefix (`ttm:agent`, `agent`).
fn attr<'a>(node: Node<'a, '_>, local: &str) -> Option<String> {
    node.attributes()
        .find(|a| a.name() == local)
        .map(|a| a.value().to_string())
}

fn role(node: Node) -> String {
    attr(node, "role").unwrap_or_default()
}

fn parse_block(node: Node, start: f64, agent: Option<String>) -> Option<Line> {
    let mut spans = Vec::new();
    let mut background = Vec::new();
    for child in node.children().filter(|c| c.has_tag_name("span")) {
        match role(child).as_str() {
            "x-bg" => {
                let bg_start = child.attribute("begin").map(parse_time).unwrap_or(start);
                if let Some(bg) = parse_block(child, bg_start, None) {
                    background.push(bg);
                }
            }
            "x-translation" | "x-roman" => {}
            _ => {
                let (Some(b), Some(e)) = (child.attribute("begin"), child.attribute("end")) else {
                    continue;
                };
                let text = text_of(child).trim().to_string();
                if text.is_empty() {
                    continue;
                }
                let space_after = child.next_sibling().is_some_and(|n| {
                    n.is_text() && n.text().is_some_and(|t| t.chars().any(char::is_whitespace))
                });
                spans.push(Span {
                    text,
                    start: parse_time(b),
                    end: parse_time(e),
                    space_after,
                });
            }
        }
    }
    let words = merge(spans);
    let mut text = words
        .iter()
        .map(|w| w.0.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        text = direct_text(node).trim().to_string();
    }
    (!text.is_empty()).then_some(Line {
        text,
        start,
        words,
        agent,
        background,
    })
}

fn text_of(node: Node) -> String {
    node.descendants()
        .filter(|n| n.is_text())
        .filter_map(|n| n.text())
        .collect()
}

fn direct_text(node: Node) -> String {
    let mut s = String::new();
    for child in node.children() {
        if child.is_text() {
            s.push_str(child.text().unwrap_or_default());
        } else if child.has_tag_name("span")
            && !matches!(role(child).as_str(), "x-bg" | "x-translation" | "x-roman")
        {
            s.push_str(&text_of(child));
        }
    }
    s
}

/// Syllable spans without a space between them form one word.
fn merge(spans: Vec<Span>) -> Vec<(String, f64, f64)> {
    let mut words: Vec<(String, f64, f64)> = Vec::new();
    let mut joined = true;
    for span in spans {
        match words.last_mut() {
            Some(last) if !joined => {
                last.0.push_str(&span.text);
                last.2 = span.end;
            }
            _ => words.push((span.text, span.start, span.end)),
        }
        joined = span.space_after;
    }
    words
}

fn parse_time(t: &str) -> f64 {
    let t = t.trim().trim_end_matches('s');
    let parts: Vec<f64> = t.split(':').filter_map(|p| p.parse().ok()).collect();
    match parts.as_slice() {
        [s] => *s,
        [m, s] => m * 60.0 + s,
        [h, m, s] => h * 3600.0 + m * 60.0 + s,
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_words_agents_and_background() {
        let ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body><div>
<p begin="00:01.000" end="00:03.000" ttm:agent="v1"><span begin="00:01.000" end="00:01.400">Hel</span><span begin="00:01.400" end="00:01.800">lo</span> <span begin="00:01.800" end="00:02.500">world</span><span ttm:role="x-bg" begin="00:02.600"><span begin="00:02.600" end="00:02.900">(ooh)</span></span></p>
<p begin="1:05.5">Plain line</p>
</div></body></tt>"#;
        let lrc = to_lrc(ttml).unwrap();
        let lines: Vec<&str> = lrc.lines().collect();
        assert_eq!(lines[0], "[00:01.00]{agent:v1}Hello world");
        assert_eq!(lines[1], "<Hello:1:1.8|world:1.8:2.5>");
        assert_eq!(lines[2], "[00:02.60]{bg}(ooh)");
        assert_eq!(lines[4], "[01:05.50]Plain line");
    }
}
