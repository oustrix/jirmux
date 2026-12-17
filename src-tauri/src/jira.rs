use serde::{Serialize, Serializer};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;
use ts_rs::TS;

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Sprint {
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    pub state: String,
    pub start_date: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Issue {
    pub key: String,
    pub summary: String,
    pub status: String,
    pub status_category: String,
    pub issue_type: String,
    pub priority: Option<String>,
    pub sprints: Vec<Sprint>,
}

#[derive(Serialize, Clone, Debug, TS)]
#[ts(export)]
pub struct Board {
    pub sprint: Option<Sprint>,
    pub issues: Vec<Issue>,
    /// Column order from the config (`Config::status_order`); filled in by
    /// the `get_board` command, empty when it comes from Jira.
    pub status_order: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum JiraError {
    #[error("Jira: unauthorized (401)")]
    Unauthorized,
    #[error("Jira: HTTP {0}")]
    Http(u16),
    #[error("Jira: network: {0}")]
    Network(String),
    #[error("Jira: parsing the response: {0}")]
    Parse(String),
}

impl Serialize for JiraError {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

const JQL: &str = "assignee = currentUser() AND sprint in openSprints() ORDER BY Rank ASC";
/// Larger description images are shown as a placeholder.
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const SPRINT_SCHEMA: &str = "com.pyxis.greenhopper.jira:gh-sprint";

fn opt_clean(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() || s == "<null>" {
        None
    } else {
        Some(s.to_string())
    }
}

fn parse_sprint_string(s: &str) -> Option<Sprint> {
    let start = s.find('[')?;
    let end = s.rfind(']')?;
    if end <= start {
        return None;
    }
    let body = &s[start + 1..end];
    const KEYS: [&str; 9] = [
        "id",
        "rapidViewId",
        "state",
        "name",
        "startDate",
        "endDate",
        "completeDate",
        "activatedDate",
        "sequence",
    ];
    // Positions of known `key=` markers at the start or right after a comma.
    let mut marks: Vec<(usize, &str)> = Vec::new();
    for key in KEYS {
        let pat = format!("{key}=");
        let mut from = 0;
        while let Some(i) = body[from..].find(&pat) {
            let pos = from + i;
            if pos == 0 || body.as_bytes()[pos - 1] == b',' {
                marks.push((pos, key));
            }
            from = pos + pat.len();
        }
    }
    // Any other `,word=` also terminates a value (goal, boardId, ...).
    let bytes = body.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b',' {
            let rest = &body[i + 1..];
            if let Some(eq) = rest.find('=') {
                let k = &rest[..eq];
                if !k.is_empty()
                    && k.chars().all(|c| c.is_ascii_alphanumeric())
                    && !marks.iter().any(|(p, _)| *p == i + 1)
                {
                    marks.push((i + 1, "?"));
                }
            }
        }
    }
    marks.sort_by_key(|m| m.0);
    let mut id = None;
    let mut name = None;
    let mut state = None;
    let mut start_date = None;
    for (n, (pos, key)) in marks.iter().enumerate() {
        let vstart = pos + key_len(body, *pos);
        let vend = marks.get(n + 1).map(|m| m.0 - 1).unwrap_or(body.len());
        if vstart > vend {
            continue;
        }
        let val = &body[vstart..vend];
        match *key {
            "id" => id = val.trim().parse::<i64>().ok(),
            "name" => name = Some(val.to_string()),
            "state" => state = Some(val.trim().to_uppercase()),
            "startDate" => start_date = opt_clean(val),
            _ => {}
        }
    }
    Some(Sprint {
        id: id?,
        name: name.unwrap_or_default(),
        state: state.unwrap_or_default(),
        start_date,
    })
}

fn key_len(body: &str, pos: usize) -> usize {
    body[pos..].find('=').map(|i| i + 1).unwrap_or(0)
}

pub fn parse_sprint_value(v: &serde_json::Value) -> Vec<Sprint> {
    let Some(arr) = v.as_array() else {
        return vec![];
    };
    arr.iter()
        .filter_map(|item| match item {
            serde_json::Value::String(s) => parse_sprint_string(s),
            serde_json::Value::Object(o) => Some(Sprint {
                id: o.get("id")?.as_i64()?,
                name: o
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                state: o
                    .get("state")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_uppercase(),
                start_date: o
                    .get("startDate")
                    .and_then(|x| x.as_str())
                    .and_then(opt_clean),
            }),
            _ => None,
        })
        .collect()
}

fn parse_ts(s: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .or_else(|| chrono::DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f%z").ok())
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .map(|dt| dt.and_utc().fixed_offset())
        })
}

pub fn select_board(issues: Vec<Issue>) -> Board {
    let mut best: Option<Sprint> = None;
    for sp in issues
        .iter()
        .flat_map(|i| i.sprints.iter())
        .filter(|s| s.state == "ACTIVE")
    {
        let better = match &best {
            None => true,
            Some(b) => {
                let a = sp.start_date.as_deref().and_then(parse_ts);
                let c = b.start_date.as_deref().and_then(parse_ts);
                a > c
            }
        };
        if better {
            best = Some(sp.clone());
        }
    }
    match best {
        None => Board {
            sprint: None,
            issues,
            status_order: Vec::new(),
        },
        Some(sp) => {
            let issues = issues
                .into_iter()
                .filter(|i| i.sprints.iter().any(|s| s.id == sp.id))
                .collect();
            Board {
                sprint: Some(sp),
                issues,
                status_order: Vec::new(),
            }
        }
    }
}

pub struct JiraClient {
    base: String,
    token: String,
    http: reqwest::Client,
    sprint_field: Mutex<Option<String>>,
    /// Inlined description images by absolute URL; only successes are kept.
    images: Mutex<HashMap<String, String>>,
}

/// The error and all its sources, joined with ": ". reqwest's own message is
/// only "error sending request"; the reason (TLS, DNS, refused) is in sources.
fn error_chain(e: &dyn std::error::Error) -> String {
    let mut parts: Vec<String> = vec![e.to_string()];
    let mut cur = e.source();
    while let Some(c) = cur {
        let m = c.to_string();
        if !parts.iter().any(|p| p == &m) {
            parts.push(m);
        }
        cur = c.source();
    }
    parts.join(": ")
}

impl JiraClient {
    /// `insecure_tls` turns off certificate verification for this client only.
    pub fn new(base: String, token: String, insecure_tls: bool) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .danger_accept_invalid_certs(insecure_tls)
            .build()
            .expect("reqwest client");
        Self {
            base: base.trim_end_matches('/').to_string(),
            token,
            http,
            sprint_field: Mutex::new(None),
            images: Mutex::new(HashMap::new()),
        }
    }

    async fn get_json(
        &self,
        url: &str,
        query: &[(&str, &str)],
    ) -> Result<serde_json::Value, JiraError> {
        let resp = self
            .http
            .get(url)
            .query(query)
            .bearer_auth(&self.token)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| JiraError::Network(error_chain(&e)))?;
        let status = resp.status();
        if status.as_u16() == 401 {
            return Err(JiraError::Unauthorized);
        }
        if !status.is_success() {
            return Err(JiraError::Http(status.as_u16()));
        }
        resp.json()
            .await
            .map_err(|e| JiraError::Parse(e.to_string()))
    }

    pub async fn sprint_field_id(&self) -> Result<String, JiraError> {
        if let Some(id) = crate::config::lock(&self.sprint_field).clone() {
            return Ok(id);
        }
        let v = self
            .get_json(&format!("{}/rest/api/2/field", self.base), &[])
            .await?;
        let id = v
            .as_array()
            .ok_or_else(|| JiraError::Parse("field: expected an array".into()))?
            .iter()
            .find(|f| f["schema"]["custom"].as_str() == Some(SPRINT_SCHEMA))
            .and_then(|f| f["id"].as_str())
            .ok_or_else(|| JiraError::Parse("Sprint field not found".into()))?
            .to_string();
        *crate::config::lock(&self.sprint_field) = Some(id.clone());
        Ok(id)
    }

    /// Cleaned description HTML with Jira-hosted images inlined as data
    /// URLs; images that cannot be fetched lose their `src`.
    pub async fn render_description(&self, html: &str) -> String {
        let mut images = HashMap::new();
        for url in crate::description::image_srcs(html, &self.base) {
            if let Some(data) = self.image_data_url(&url).await {
                images.insert(url, data);
            }
        }
        crate::description::sanitize(html, &self.base, &images)
    }

    /// `data:` URL of an image on the Jira host; `None` for other hosts,
    /// failed requests, non-images and anything over `MAX_IMAGE_BYTES`.
    async fn image_data_url(&self, url: &str) -> Option<String> {
        use base64::Engine;
        if !url.starts_with(&format!("{}/", self.base)) {
            return None;
        }
        if let Some(hit) = crate::config::lock(&self.images).get(url) {
            return Some(hit.clone());
        }
        let mut resp = self
            .http
            .get(url)
            .bearer_auth(&self.token)
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let mime = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)?
            .to_str()
            .ok()?
            .split(';')
            .next()?
            .trim()
            .to_ascii_lowercase();
        if !mime.starts_with("image/") {
            return None;
        }
        if resp
            .content_length()
            .is_some_and(|n| n > MAX_IMAGE_BYTES as u64)
        {
            return None;
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.ok()? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_IMAGE_BYTES {
                return None;
            }
        }
        let data = format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&body)
        );
        crate::config::lock(&self.images).insert(url.to_string(), data.clone());
        Some(data)
    }

    pub async fn fetch_board(&self) -> Result<Board, JiraError> {
        let sf = self.sprint_field_id().await?;
        let fields = format!("summary,status,issuetype,priority,{sf}");
        let v = self
            .get_json(
                &format!("{}/rest/api/2/search", self.base),
                &[("jql", JQL), ("fields", &fields), ("maxResults", "200")],
            )
            .await?;
        let raw = v["issues"]
            .as_array()
            .ok_or_else(|| JiraError::Parse("search: no issues".into()))?;
        let mut issues = Vec::with_capacity(raw.len());
        for it in raw {
            let f = &it["fields"];
            let s = |p: &serde_json::Value| p.as_str().unwrap_or("").to_string();
            issues.push(Issue {
                key: it["key"]
                    .as_str()
                    .ok_or_else(|| JiraError::Parse("missing key".into()))?
                    .to_string(),
                summary: s(&f["summary"]),
                status: s(&f["status"]["name"]),
                status_category: s(&f["status"]["statusCategory"]["key"]),
                issue_type: s(&f["issuetype"]["name"]),
                priority: f["priority"]["name"].as_str().map(String::from),
                sprints: parse_sprint_value(&f[sf.as_str()]),
            });
        }
        Ok(select_board(issues))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn inline_images_embeds_jira_images() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/secure/attachment/1/a.png"))
            .and(header("Authorization", "Bearer t"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/png")
                    .set_body_bytes(vec![1u8, 2, 3]),
            )
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let out = c
            .render_description(r#"<p><img src="/secure/attachment/1/a.png"></p>"#)
            .await;
        assert!(out.contains(r#"src="data:image/png;base64,AQID""#), "{out}");
    }

    #[tokio::test]
    async fn inline_images_replaces_failures_with_no_src() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/a.png"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/b.png"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/html")
                    .set_body_string("<html/>"),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/c.png"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/png")
                    .set_body_bytes(vec![0u8; MAX_IMAGE_BYTES + 1]),
            )
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let out = c
            .render_description(
                r#"<img src="/a.png"><img src="/b.png"><img src="/c.png"><img src="https://other.example/d.png">"#,
            )
            .await;
        assert_eq!(out.matches("<img").count(), 4, "{out}");
        assert!(!out.contains("src="), "{out}");
    }

    #[tokio::test]
    async fn inline_images_uses_cache() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/a.png"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/png")
                    .set_body_bytes(vec![1u8]),
            )
            .expect(1)
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        for _ in 0..2 {
            let out = c.render_description(r#"<img src="/a.png">"#).await;
            assert!(out.contains("data:image/png;base64,"), "{out}");
        }
    }

    #[test]
    fn parses_server_string_sprint() {
        let v = json!([
            "com.atlassian.greenhopper.service.sprint.Sprint@1a[id=12,rapidViewId=3,state=ACTIVE,name=Sprint 42,startDate=2026-12-01T10:00:00.000+03:00,endDate=<null>,completeDate=<null>,sequence=12]"
        ]);
        assert_eq!(
            parse_sprint_value(&v),
            vec![Sprint {
                id: 12,
                name: "Sprint 42".into(),
                state: "ACTIVE".into(),
                start_date: Some("2026-12-01T10:00:00.000+03:00".into())
            }]
        );
    }

    #[test]
    fn parses_name_with_commas() {
        let v = json!([
            "x.Sprint@1[id=7,rapidViewId=3,state=ACTIVE,name=IaaS, sprint 7,startDate=<null>,endDate=<null>,goal=a, b]"
        ]);
        let s = parse_sprint_value(&v);
        assert_eq!(s[0].name, "IaaS, sprint 7");
        assert_eq!(s[0].start_date, None);
    }

    #[test]
    fn parses_object_sprint() {
        let v =
            json!([{"id":5,"name":"S5","state":"active","startDate":"2026-12-02T09:00:00.000Z"}]);
        assert_eq!(
            parse_sprint_value(&v),
            vec![Sprint {
                id: 5,
                name: "S5".into(),
                state: "ACTIVE".into(),
                start_date: Some("2026-12-02T09:00:00.000Z".into())
            }]
        );
    }

    fn sp(id: i64, start: &str) -> Sprint {
        Sprint {
            id,
            name: format!("S{id}"),
            state: "ACTIVE".into(),
            start_date: Some(start.into()),
        }
    }
    fn issue(key: &str, sprints: Vec<Sprint>) -> Issue {
        Issue {
            key: key.into(),
            summary: "s".into(),
            status: "Open".into(),
            status_category: "new".into(),
            issue_type: "Task".into(),
            priority: None,
            sprints,
        }
    }

    #[test]
    fn select_latest_active_sprint() {
        let s1 = sp(1, "2026-11-17T10:00:00.000+03:00");
        let s2 = sp(2, "2026-12-01T10:00:00.000+03:00");
        let b = select_board(vec![
            issue("A", vec![s1.clone()]),
            issue("B", vec![s2.clone()]),
            issue("C", vec![s1, s2]),
        ]);
        assert_eq!(b.sprint.unwrap().id, 2);
        let keys: Vec<_> = b.issues.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(keys, ["B", "C"]);
    }

    #[test]
    fn select_compares_across_offsets() {
        // 10:00+03:00 == 07:00Z, which is earlier than 08:00Z although "10" > "08" lexically.
        let a = sp(1, "2026-12-01T10:00:00.000+03:00");
        let b = sp(2, "2026-12-01T08:00:00.000Z");
        let r = select_board(vec![issue("A", vec![a]), issue("B", vec![b])]);
        assert_eq!(r.sprint.unwrap().id, 2);
    }

    #[test]
    fn select_no_sprints() {
        let b = select_board(vec![issue("A", vec![])]);
        assert!(b.sprint.is_none());
        assert_eq!(b.issues.len(), 1);
    }

    async fn mock_field(server: &MockServer) {
        Mock::given(method("GET")).and(path("/rest/api/2/field"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id":"summary","schema":{"type":"string"}},
                {"id":"customfield_10020","schema":{"custom":"com.pyxis.greenhopper.jira:gh-sprint"}}
            ])))
            .mount(server).await;
    }

    #[tokio::test]
    async fn fetch_board_maps_fields() {
        let server = MockServer::start().await;
        mock_field(&server).await;
        Mock::given(method("GET")).and(path("/rest/api/2/search"))
            .and(header("Authorization", "Bearer t"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"issues":[{
                "key":"ALFAIAAS-1",
                "fields":{
                    "summary":"Do it",
                    "status":{"name":"In Progress","statusCategory":{"key":"indeterminate"}},
                    "issuetype":{"name":"Story"},
                    "priority":{"name":"High"},
                    "customfield_10020":["x.Sprint@1[id=12,rapidViewId=3,state=ACTIVE,name=Sprint 42,startDate=2026-12-01T10:00:00.000+03:00,endDate=<null>]"]
                }}]})))
            .mount(&server).await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let b = c.fetch_board().await.unwrap();
        assert_eq!(b.sprint.as_ref().unwrap().id, 12);
        let i = &b.issues[0];
        assert_eq!(i.key, "ALFAIAAS-1");
        assert_eq!(i.summary, "Do it");
        assert_eq!(i.status, "In Progress");
        assert_eq!(i.status_category, "indeterminate");
        assert_eq!(i.issue_type, "Story");
        assert_eq!(i.priority.as_deref(), Some("High"));
    }

    #[tokio::test]
    async fn network_error_shows_the_underlying_cause() {
        // A real reqwest error: nothing listens on port 1. Proxy env vars are
        // bypassed so the test does not depend on the machine's proxy setup.
        // reqwest's own message is only "error sending request"; error_chain
        // must append the cause.
        let err = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get("http://127.0.0.1:1/")
            .send()
            .await
            .unwrap_err();
        let msg = error_chain(&err);
        assert!(msg.starts_with("error sending request"), "{msg}");
        assert!(msg.len() > err.to_string().len(), "{msg}");
        assert!(msg.to_lowercase().contains("connect"), "{msg}");
    }

    #[test]
    fn error_chain_joins_sources_and_skips_repeats() {
        #[derive(Debug)]
        struct E(&'static str, Option<Box<E>>);
        impl std::fmt::Display for E {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for E {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                self.1.as_deref().map(|e| e as _)
            }
        }
        let e = E(
            "error sending request",
            Some(Box::new(E(
                "invalid peer certificate: UnknownIssuer",
                Some(Box::new(E("invalid peer certificate: UnknownIssuer", None))),
            ))),
        );
        assert_eq!(
            error_chain(&e),
            "error sending request: invalid peer certificate: UnknownIssuer"
        );
    }

    #[tokio::test]
    async fn fetch_board_401() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        assert!(matches!(
            c.fetch_board().await,
            Err(JiraError::Unauthorized)
        ));
    }

    #[tokio::test]
    async fn fetch_board_callable_through_tokio_mutex() {
        let server = MockServer::start().await;
        mock_field(&server).await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"issues":[]})))
            .mount(&server)
            .await;
        let m = tokio::sync::Mutex::new(Some(JiraClient::new(server.uri(), "t".into(), false)));
        let g = m.lock().await;
        assert!(
            g.as_ref()
                .unwrap()
                .fetch_board()
                .await
                .unwrap()
                .sprint
                .is_none()
        );
    }
}
