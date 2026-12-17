//! Markdown of an analysis report to HTML safe for `dangerouslySetInnerHTML`.

use std::collections::HashSet;

use ammonia::{Builder, UrlRelative};
use pulldown_cmark::{Options, Parser, html};

/// Sanitizing is the security boundary: no scripts, no images, links only
/// `http`, `https` and `mailto`; relative links are dropped.
// Consumed by `get_analysis` (Task 7).
#[allow(dead_code)]
pub fn to_html(md: &str) -> String {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut raw = String::new();
    html::push_html(&mut raw, Parser::new_ext(md, options));
    let mut b = Builder::default();
    b.rm_tags(["img"])
        .url_schemes(HashSet::from(["http", "https", "mailto"]))
        .url_relative(UrlRelative::Deny);
    b.clean(&raw).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_headings_lists_code() {
        let out = to_html(
            "# Title\n\n- a\n- b\n\n```rust\nlet x = 1;\n```\n\n| h |\n|---|\n| c |\n\n~~gone~~\n",
        );
        assert!(out.contains("<h1>Title</h1>"), "{out}");
        assert!(out.contains("<li>a</li>"), "{out}");
        assert!(out.contains("<pre><code"), "{out}");
        assert!(out.contains("let x = 1;"), "{out}");
        assert!(out.contains("<table>"), "{out}");
        assert!(out.contains("<del>gone</del>"), "{out}");
    }

    #[test]
    fn strips_scripts_and_images() {
        let out = to_html(
            "<script>alert(1)</script>\n\n![x](http://h/a.png)\n\n[l](javascript:x)\n\n<img src=\"http://h/b.png\" onerror=\"y()\">\n",
        );
        assert!(!out.contains("script"), "{out}");
        assert!(!out.contains("img"), "{out}");
        assert!(!out.contains("javascript:"), "{out}");
    }

    #[test]
    fn keeps_safe_links() {
        let out = to_html("[a](https://e.com) [b](mailto:a@b.c) [c](/rel)");
        assert!(out.contains(r#"href="https://e.com""#), "{out}");
        assert!(out.contains(r#"href="mailto:a@b.c""#), "{out}");
        assert!(!out.contains("/rel"), "{out}");
    }
}
