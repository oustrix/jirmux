//! Markdown as the wiki markup of Jira's editor (Server and Data Center).

use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd, TextMergeStream};

use super::render::{OPTIONS, is_outside};

/// What Jira takes for pictures, wherever it stands.
const FACES: [&str; 6] = [":)", ":(", ":P", ":D", ";)", ":-)"];
/// The same between round brackets.
const SIGNS: [&str; 12] = [
    "y", "n", "i", "/", "x", "!", "+", "-", "?", "on", "off", "flag",
];

/// Reads the same in Jira as the Markdown does; what only looks like markup of
/// Jira is escaped.
pub fn to_wiki(md: &str) -> String {
    let events: Vec<_> = TextMergeStream::new(Parser::new_ext(md, OPTIONS)).collect();
    let mut wiki = Wiki::default();
    for (i, event) in events.iter().enumerate() {
        wiki.take(event, &events[i + 1..]);
    }
    wiki.out.trim().to_string()
}

#[derive(Default)]
struct Wiki {
    out: String,
    lists: Vec<List>,
    /// Where the text of the last list item begins: its first block follows the
    /// mark.
    item_at: usize,
    /// A marked list has ended, and nothing has parted it from what follows.
    after_marks: bool,
    in_link: bool,
    in_code_block: bool,
    in_head: bool,
    /// The marks that close what is open: emphasis, links.
    closes: Vec<String>,
}

enum List {
    /// By the mark of its items.
    Marked(char),
    /// Jira counts from 1 only: any other number is written out, the next one is
    /// this.
    Numbered(u64),
}

impl Wiki {
    /// `rest`: the events after this one.
    fn take(&mut self, event: &Event, rest: &[Event]) {
        match event {
            Event::Start(tag) => self.start(tag, rest),
            Event::End(tag) => self.end(tag),
            Event::Text(text) if self.in_code_block => self.out.push_str(text),
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                let next = rest.first().and_then(first_char);
                self.text(text, next);
            }
            Event::Code(code) => {
                // Braces as such would run into those of the mark.
                let code = escaped(code, Some(' '), Some(' '))
                    .replace("\\{", "&#123;")
                    .replace("\\}", "&#125;");
                // Next to a letter Jira does not know the mark.
                let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
                let glued = word(self.last()) || word(rest.first().and_then(first_char));
                let code = if glued {
                    code
                } else {
                    format!("{{{{{code}}}}}")
                };
                self.out.push_str(&code);
            }
            Event::SoftBreak => self.out.push(' '),
            Event::HardBreak => self.out.push_str("\\\\ "),
            Event::Rule => {
                self.block();
                self.out.push_str("----\n");
            }
            Event::TaskListMarker(done) => {
                self.out
                    .push_str(if *done { "\\[x\\] " } else { "\\[ \\] " });
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: &Tag, rest: &[Event]) {
        match tag {
            Tag::Paragraph | Tag::HtmlBlock => self.block(),
            Tag::Heading { level, .. } => {
                self.block();
                self.out.push_str(&format!("h{}. ", *level as u8));
            }
            Tag::BlockQuote(_) => {
                self.block();
                self.out.push_str("{quote}\n");
            }
            Tag::CodeBlock(_) => {
                self.block();
                self.out.push_str("{noformat}\n");
                self.in_code_block = true;
            }
            Tag::List(first) => {
                if self.lists.is_empty() {
                    self.block();
                }
                self.lists.push(match first {
                    None => List::Marked('*'),
                    Some(1) => List::Marked('#'),
                    Some(first) => List::Numbered(*first),
                });
            }
            Tag::Item => {
                self.line();
                if !self.in_marks() && self.after_marks {
                    self.part();
                }
                if let Some(List::Numbered(next)) = self.lists.last_mut() {
                    self.out.push_str(&format!("{next}. "));
                    *next += 1;
                } else {
                    let marks = self.lists.iter().filter_map(|l| match l {
                        List::Marked(mark) => Some(mark),
                        List::Numbered(_) => None,
                    });
                    self.out.extend(marks);
                    self.after_marks = true;
                    self.out.push(' ');
                }
                self.item_at = self.out.len();
            }
            Tag::Table(_) => self.block(),
            Tag::TableHead => self.in_head = true,
            Tag::TableRow => self.line(),
            Tag::TableCell => {
                self.out.push_str(if self.in_head { "||" } else { "|" });
                if matches!(rest.first(), Some(Event::End(TagEnd::TableCell))) {
                    self.out.push(' ');
                }
            }
            Tag::Strong => self.mark('*', TagEnd::Strong, rest),
            Tag::Emphasis => self.mark('_', TagEnd::Emphasis, rest),
            Tag::Strikethrough => self.mark('-', TagEnd::Strikethrough, rest),
            Tag::Link {
                link_type,
                dest_url,
                ..
            } => self.link(*link_type, dest_url),
            // Its text stands for it.
            Tag::Image { dest_url, .. } => {
                let url = escaped(dest_url, Some('('), Some(')'));
                self.closes.push(format!(" ({url})"));
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: &TagEnd) {
        match tag {
            TagEnd::BlockQuote(_) => {
                self.line();
                self.out.push_str("{quote}");
            }
            // Without a paragraph the text of a list item follows at once.
            TagEnd::Heading(_) => self.line(),
            TagEnd::CodeBlock => {
                self.line();
                self.out.push_str("{noformat}");
                self.in_code_block = false;
            }
            TagEnd::List(_) => _ = self.lists.pop(),
            TagEnd::Item => self.item_at = usize::MAX,
            TagEnd::TableHead => {
                self.out.push_str("||");
                self.in_head = false;
            }
            TagEnd::TableRow => self.out.push('|'),
            TagEnd::Strong
            | TagEnd::Emphasis
            | TagEnd::Strikethrough
            | TagEnd::Link
            | TagEnd::Image => {
                self.in_link &= *tag != TagEnd::Link;
                let close = self.closes.pop();
                self.out.push_str(&close.unwrap_or_default());
            }
            _ => {}
        }
    }

    fn last(&self) -> Option<char> {
        self.out.chars().last().filter(|c| *c != '\n')
    }

    /// To the start of a line.
    fn line(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    /// A new block. An empty line would end a list, so inside one there is none.
    fn block(&mut self) {
        if self.out.len() == self.item_at {
            return;
        }
        let in_new_quote = self.out.ends_with("{quote}\n");
        self.line();
        if !self.in_marks() && !in_new_quote {
            self.part();
        }
    }

    /// An empty line, which ends the lists of Jira.
    fn part(&mut self) {
        self.out.push('\n');
        self.after_marks = false;
    }

    fn in_marks(&self) -> bool {
        self.lists.iter().any(|l| matches!(l, List::Marked(_)))
    }

    /// Jira links an address in a text by itself, with the escapes in it.
    fn text(&mut self, mut text: &str, next: Option<char>) {
        while !self.in_link
            && let Some(at) = ["http://", "https://"]
                .iter()
                .filter_map(|p| text.find(p))
                .min()
        {
            let (before, rest) = text.split_at(at);
            let end = rest.find(|c: char| c.is_whitespace() || "<>\"«»“”„‘’—–…".contains(c));
            let url = &rest[..end.unwrap_or(rest.len())];
            let url = url.trim_end_matches(['.', ',', ';', ':', '!', '?']);
            let url = match url.contains('(') {
                true => url,
                false => url.trim_end_matches(')'),
            };
            let before = escaped(before, self.last(), Some('['));
            let label = escaped(url, Some('['), Some('|'));
            self.out
                .push_str(&format!("{before}[{label}|{}]", target(url)));
            text = &rest[url.len()..];
        }
        let text = escaped(text, self.last(), next);
        self.out.push_str(&text);
    }

    /// Next to a letter Jira knows a mark only in braces.
    fn mark(&mut self, mark: char, end: TagEnd, rest: &[Event]) {
        let close = rest.iter().position(|e| *e == Event::End(end));
        let next = close.and_then(|i| first_char(rest.get(i + 1)?));
        let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let mark = match word(self.last()) || word(next) {
            true => format!("{{{mark}}}"),
            false => mark.to_string(),
        };
        self.out.push_str(&mark);
        self.closes.push(mark);
    }

    fn link(&mut self, kind: LinkType, url: &str) {
        let url: String = match kind {
            LinkType::Email => format!("mailto:{url}"),
            _ => url.into(),
        };
        // Jira would look for a page of that name.
        if !is_outside(&url) {
            let url = escaped(&url, Some('('), Some(')'));
            return self.closes.push(format!(" ({url})"));
        }
        let url = target(&url);
        self.in_link = true;
        self.out.push('[');
        self.closes.push(format!("|{url}]"));
    }
}

/// An address as it may stand in a link.
fn target(url: &str) -> String {
    url.replace('|', "%7C")
        .replace('[', "%5B")
        .replace(']', "%5D")
        .replace(' ', "%20")
        .replace('{', "%7B")
        .replace('}', "%7D")
}

/// The first character an event puts on the line.
fn first_char(event: &Event) -> Option<char> {
    match event {
        Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => text.chars().next(),
        Event::SoftBreak | Event::HardBreak => Some(' '),
        // Marks of another kind part words as a point does.
        Event::Start(_) | Event::Code(_) => Some('.'),
        _ => None,
    }
}

/// `before` and `after`: what stands beside the text on its line, if anything.
fn escaped(text: &str, before: Option<char>, after: Option<char>) -> String {
    let mut out = String::new();
    let mut before = before;
    let mut rest = text;
    if before.is_none() && is_line_mark(text) {
        out.push_str(&format!("{}&#46;", &text[..2]));
        (before, rest) = (Some('.'), &text[3..]);
    }
    while let Some(c) = rest.chars().next() {
        let tail = &rest[c.len_utf8()..];
        let next = tail.chars().next().or(after);
        let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
        let special = match c {
            '\\' => {
                // Twice it would break the line.
                out.push_str("&#92;");
                (before, rest) = (Some(c), tail);
                continue;
            }
            '{' | '}' | '[' | ']' | '|' => true,
            // Only at the edge of a word do they mark anything; at the start of
            // a line they would begin a list.
            '*' | '_' | '-' | '+' | '^' | '~' => {
                !(word(before) && word(next)) && !(before.is_some() && space(before) && space(next))
            }
            '#' => before.is_none(),
            '!' => !space(next),
            '?' => before == Some('?') || next == Some('?'),
            '(' => {
                let inner = tail.split_once(')').map(|(inner, _)| inner);
                inner.is_some_and(|inner| SIGNS.contains(&inner))
            }
            ':' | ';' => FACES.iter().any(|f| rest.starts_with(f)),
            '&' if is_entity(tail) => {
                out.push_str("&amp;");
                (before, rest) = (Some(c), tail);
                continue;
            }
            _ => false,
        };
        if special {
            out.push('\\');
        }
        out.push(c);
        (before, rest) = (Some(c), tail);
    }
    out
}

fn is_entity(tail: &str) -> bool {
    let name = tail.split_once(';').map(|(name, _)| name);
    name.is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '#'))
}

/// "h1. " at the start of a line makes it a heading, "bq. " a quotation.
fn is_line_mark(text: &str) -> bool {
    let marks = ["h1. ", "h2. ", "h3. ", "h4. ", "h5. ", "h6. ", "bq. "];
    marks.iter().any(|m| text.starts_with(m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_reads_the_same_in_jira() {
        for (md, wiki) in [
            ("# A\n\nText\nmore\n\n### B", "h1. A\n\nText more\n\nh3. B"),
            ("- a\n  - b\n- c", "* a\n** b\n* c"),
            ("1. a\n   - b\n2. c\n\nEnd", "# a\n#* b\n# c\n\nEnd"),
            ("- a\n\n  more\n\n- b", "* a\nmore\n* b"),
            ("**b** _i_ ~~s~~.", "*b* _i_ -s-."),
            ("a**b**c, **d**e", "a{*}b{*}c, {*}d{*}e"),
            (
                "| a | b |\n|---|---|\n| 1 |  |\n| x \\| y | `c` |",
                "||a||b||\n|1| |\n|x \\| y|{{c}}|",
            ),
            ("`a|b{c}d`", "{{a\\|b&#123;c&#125;d}}"),
            ("`{id}`", "{{&#123;id&#125;}}"),
            (
                "```go\nif a[0] { *b }\n```\n\nEnd",
                "{noformat}\nif a[0] { *b }\n{noformat}\n\nEnd",
            ),
            ("- a\n\n  ```\n  x\n  ```", "* a\n{noformat}\nx\n{noformat}"),
            (
                "[t](https://x/y_z) <https://x>",
                "[t|https://x/y_z] [https://x|https://x]",
            ),
            ("[x](docs/a.md)", "x (docs/a.md)"),
            ("![alt](https://x/a.png)", "alt (https://x/a.png)"),
            ("> q\n>\n> r\n\nEnd", "{quote}\nq\n\nr\n{quote}\n\nEnd"),
            ("a\n\n---\n\nb", "a\n\n----\n\nb"),
            ("a  \nb", "a\\\\ b"),
            ("3. a\n4. b", "3. a\n4. b"),
            ("1. a\n\ntext\n\n2. b\n   - c", "# a\n\ntext\n\n2. b\n* c"),
            ("- a\n  # H\n  | b |\n  |---|", "* a\nh1. H\n||b||"),
            ("`enum`s `x`, **`y`**", "enums {{x}}, *{{y}}*"),
            ("<https://x/~me>", "[https://x/\\~me|https://x/~me]"),
            ("3. a\n   - b\n4. c", "3. a\n* b\n\n4. c"),
            ("3. a\n   - b\n\n   more\n4. c", "3. a\n* b\n\nmore\n4. c"),
            ("- a\n-\n\n## B", "* a\n* \n\nh2. B"),
            (
                "see https://x/~me/-/y, (http://y).",
                "see [https://x/\\~me/\\-/y|https://x/~me/-/y], ([http://y|http://y]).",
            ),
            (
                "[https://x/~a b](https://y)",
                "[https://x/\\~a b|https://y]",
            ),
            ("- # H\n  text", "* h1. H\ntext"),
            ("- a\n  ***\n  text", "* a\n----\ntext"),
            ("«https://x/y»—z", "«[https://x/y|https://x/y]»—z"),
            ("https://x/{id}", "[https://x/\\{id\\}|https://x/%7Bid%7D]"),
            ("- [x] done", "* \\[x\\] done"),
        ] {
            assert_eq!(to_wiki(md), wiki, "{md}");
        }
    }

    #[test]
    fn what_only_looks_like_markup_is_escaped() {
        for (md, wiki) in [
            ("is_manual_flag, 2 * 3, a-b", "is_manual_flag, 2 * 3, a-b"),
            ("\\*x and --flag", "\\*x and \\-\\-flag"),
            ("{a} \\[b\\] c|d", "\\{a\\} \\[b\\] c\\|d"),
            ("C:\\dir", "C:&#92;dir"),
            ("List<T> x", "List<T> x"),
            ("ok (x) :) !a!", "ok \\(x) \\:) \\!a!"),
            ("Really?!", "Really?!"),
            ("api: db/schema.sql:68", "api: db/schema.sql:68"),
            ("\\- a", "\\- a"),
            ("`&lt;`", "{{&amp;lt;}}"),
            ("bq. x", "bq&#46; x"),
        ] {
            assert_eq!(to_wiki(md), wiki, "{md}");
        }
    }
}
