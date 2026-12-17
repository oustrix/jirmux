//! Jira-rendered issue descriptions (`renderedFields.description`): the HTML
//! is cleaned before it reaches the WebView, and images are only kept when
//! the backend could inline them as `data:` URLs.

use ammonia::{Builder, Url, UrlRelative, UrlRelativeEvaluate};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// Absolute URLs of every `<img src>`, relative ones resolved against `base`;
/// first occurrence order, no duplicates.
pub fn image_srcs(html: &str, base: &str) -> Vec<String> {
    let Ok(base) = Url::parse(base) else {
        return Vec::new();
    };
    let found = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = found.clone();
    let mut b = Builder::default();
    b.attribute_filter(move |element, attribute, value| {
        if element == "img"
            && attribute == "src"
            && let Ok(u) = base.join(value)
        {
            crate::config::lock(&sink).push(u.to_string());
        }
        Some(value.into())
    });
    b.clean(html);
    let mut seen = HashSet::new();
    let all = std::mem::take(&mut *crate::config::lock(&found));
    all.into_iter().filter(|u| seen.insert(u.clone())).collect()
}

/// Cleaned HTML. An image's `src` becomes `images[absolute src]`; images not
/// in the map lose `src` (the frontend shows a placeholder for them).
pub fn sanitize(html: &str, base: &str, images: HashMap<String, String>) -> String {
    let Ok(base) = Url::parse(base) else {
        return String::new();
    };
    let resolve = base.clone();
    let mut b = Builder::default();
    b.add_tags(["font"])
        .add_tag_attributes("font", ["color"])
        .add_generic_attributes(["class"])
        // No "data": the scheme check runs on the original value, and the
        // filter's data: URLs for images are not checked again.
        .url_schemes(HashSet::from(["http", "https", "mailto"]))
        .url_relative(UrlRelative::Custom(Box::new(Relative(base))))
        .attribute_filter(move |element, attribute, value| {
            if element == "img" && attribute == "src" {
                // Only data URLs the backend produced itself.
                let abs = resolve.join(value).ok()?;
                return images.get(abs.as_str()).cloned().map(Cow::Owned);
            }
            Some(value.into())
        });
    b.clean(html).to_string()
}

/// Relative links become absolute against the Jira base; in-page anchors
/// (`#section`) stay as they are.
struct Relative(Url);

impl UrlRelativeEvaluate<'_> for Relative {
    fn evaluate<'url>(&self, url: &'url str) -> Option<Cow<'url, str>> {
        if url.starts_with('#') {
            return Some(Cow::Borrowed(url));
        }
        self.0.join(url).ok().map(|u| Cow::Owned(u.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://jira.example.com";

    #[test]
    fn sanitize_strips_scripts_and_handlers() {
        let out = sanitize(
            r#"<p onclick="x()">hi<script>alert(1)</script></p><iframe src="https://e"></iframe>"#,
            BASE,
            HashMap::new(),
        );
        assert_eq!(out, "<p>hi</p>");
    }

    #[test]
    fn sanitize_keeps_jira_markup() {
        let html = r#"<div class="code panel"><div class="codeContent panelContent"><pre class="code-java">x</pre></div></div><table class="confluenceTable"><tr><th class="confluenceTh" colspan="2">h</th></tr></table>"#;
        let out = sanitize(html, BASE, HashMap::new());
        assert!(out.contains(r#"class="code panel""#), "{out}");
        assert!(out.contains(r#"<pre class="code-java">x</pre>"#), "{out}");
        assert!(out.contains(r#"colspan="2""#), "{out}");
    }

    #[test]
    fn sanitize_links_only_safe_schemes_and_absolute() {
        let out = sanitize(
            r#"<a href="javascript:alert(1)">a</a><a href="/browse/X-1">b</a><a href="mailto:a@b.c">c</a><a href="data:text/html,x">d</a>"#,
            BASE,
            HashMap::new(),
        );
        assert!(!out.contains("javascript"), "{out}");
        assert!(!out.contains("data:"), "{out}");
        assert!(
            out.contains(r#"href="https://jira.example.com/browse/X-1""#),
            "{out}"
        );
        assert!(out.contains(r#"href="mailto:a@b.c""#), "{out}");
    }

    #[test]
    fn sanitize_drops_obfuscated_data_links() {
        let out = sanitize(
            r#"<a href="da&#10;ta:text/html,x">a</a><a href="&#1;data:text/html,x">b</a><span title="data: ok">c</span>"#,
            BASE,
            HashMap::new(),
        );
        assert!(!out.contains("href"), "{out}");
        assert!(out.contains(r#"title="data: ok""#), "{out}");
    }

    #[test]
    fn sanitize_keeps_in_page_anchors() {
        let out = sanitize(r##"<a href="#section-2">s</a>"##, BASE, HashMap::new());
        assert!(out.contains(r##"href="#section-2""##), "{out}");
    }

    #[test]
    fn image_srcs_resolves_relative_and_dedups() {
        let html = r#"<img src="/secure/attachment/1/a.png"><img src="https://jira.example.com/images/icons/emoticons/smile.png"><img src="/secure/attachment/1/a.png">"#;
        assert_eq!(
            image_srcs(html, BASE),
            vec![
                "https://jira.example.com/secure/attachment/1/a.png".to_string(),
                "https://jira.example.com/images/icons/emoticons/smile.png".to_string(),
            ]
        );
    }

    #[test]
    fn sanitize_inlines_known_images_and_drops_others() {
        let mut m = HashMap::new();
        m.insert(
            "https://jira.example.com/secure/attachment/1/a.png".to_string(),
            "data:image/png;base64,AAAA".to_string(),
        );
        let out = sanitize(
            r#"<img src="/secure/attachment/1/a.png" alt="a"><img src="https://evil.example/x.png" alt="b"><img src="data:image/svg+xml,<svg/>">"#,
            BASE,
            m,
        );
        assert!(out.contains(r#"src="data:image/png;base64,AAAA""#), "{out}");
        assert!(!out.contains("evil.example"), "{out}");
        assert!(!out.contains("svg"), "{out}");
        assert_eq!(out.matches("<img").count(), 3, "{out}");
    }
}
