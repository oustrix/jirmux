use crate::http::{self, error_chain, is_tls};
use serde::{Deserialize, Serialize, Serializer};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use ts_rs::TS;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Sprint {
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    pub state: String,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, TS)]
#[serde(default)]
#[ts(export)]
pub struct Issue {
    pub key: String,
    pub summary: String,
    pub status: String,
    pub status_category: String,
    pub issue_type: String,
    /// Of `issue_type` and `summary`: what the task has to end in.
    pub kind: TaskKind,
    pub priority: Option<String>,
    /// Jira's `updated` timestamp as is.
    pub updated: String,
    pub sprints: Vec<Sprint>,
}

/// What the work on a task has to bring; the board groups its tasks by it.
#[derive(Serialize, Deserialize, Default, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TaskKind {
    Dev,
    Analytics,
    Bug,
    #[default]
    Other,
}

impl TaskKind {
    /// What it has to bring is a text, not code.
    pub fn ends_in_research(self) -> bool {
        self == TaskKind::Analytics
    }

    /// An analytics tag in the summary wins over the issue type.
    pub fn of(issue_type: &str, summary: &str) -> TaskKind {
        let is_tag = |tag: &str| ["аналитика", "analytics"].contains(&tag.trim());
        let summary = summary.to_lowercase();
        let mut tags = summary.split('[').skip(1).filter_map(|s| s.split_once(']'));
        if tags.any(|(tag, _)| is_tag(tag)) {
            return TaskKind::Analytics;
        }
        match issue_type.trim().to_lowercase().as_str() {
            "change task" => TaskKind::Dev,
            "process task" => TaskKind::Analytics,
            "bug" => TaskKind::Bug,
            _ => TaskKind::Other,
        }
    }
}

impl Issue {
    pub fn is_done(&self) -> bool {
        self.status_category == "done"
    }
}

/// A status transition from the changelog: `to` is the status name.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct StatusChange {
    pub at: String,
    pub to: String,
}

/// A change of the Sprint field: the sprints the issue is in afterwards.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct SprintChange {
    pub at: String,
    #[ts(type = "number[]")]
    pub sprint_ids: Vec<i64>,
}

/// An issue of the active sprint with the history the Planning tab needs;
/// changes are sorted by time, issues come in Rank order.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PlanIssue {
    pub key: String,
    pub summary: String,
    pub status: String,
    pub status_category: String,
    pub priority: Option<String>,
    pub created: String,
    pub story_points: Option<f64>,
    pub status_changes: Vec<StatusChange>,
    pub sprint_changes: Vec<SprintChange>,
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

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct EpicRef {
    pub key: String,
    pub summary: Option<String>,
}

/// A task as the analysis agent sees it. Internal: never sent to the UI.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskContext {
    pub key: String,
    pub summary: String,
    /// Jira wiki markup as written; empty when there is none.
    pub description: String,
    pub issue_type: String,
    pub status: String,
    pub status_category: String,
    pub epic: Option<EpicRef>,
    pub links: Vec<LinkedIssue>,
    pub epic_siblings: Vec<IssueRef>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkedIssue {
    /// The link type's name seen from this task ("blocks", "is blocked by").
    pub relation: String,
    pub key: String,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IssueRef {
    pub key: String,
    pub summary: String,
}

/// What the task view shows beyond the board's `Issue`; `due_date` is
/// `YYYY-MM-DD`.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct IssueDetails {
    pub assignee: Option<String>,
    pub reporter: Option<String>,
    pub story_points: Option<f64>,
    pub epic: Option<EpicRef>,
    pub labels: Vec<String>,
    pub components: Vec<String>,
    pub due_date: Option<String>,
    /// Cleaned HTML; `None` when the issue has no description.
    pub description_html: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum JiraError {
    #[error("Jira: unauthorized")]
    Unauthorized,
    #[error("Jira: HTTP {0}")]
    Http(u16),
    #[error("Jira: network: {0}")]
    Network(String),
    #[error("Jira: TLS certificate: {0}")]
    Tls(String),
    #[error("Jira: parsing the response: {0}")]
    Parse(String),
}

/// Certificate failures get their own variant so the UI can offer to trust
/// the certificate; everything else stays a plain network error.
fn classify_network(chain: String) -> JiraError {
    if is_tls(&chain) {
        JiraError::Tls(chain)
    } else {
        JiraError::Network(chain)
    }
}

impl Serialize for JiraError {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

const JQL: &str = "assignee = currentUser() AND sprint in openSprints() ORDER BY Rank ASC";
/// Larger description images are shown as a placeholder.
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
/// Description images downloaded at once.
const IMAGE_FETCHES: usize = 4;
/// A failed image is tried again after this long.
const FAILED_IMAGE_RETRY: Duration = Duration::from_secs(5 * 60);
const SPRINT_SCHEMA: &str = "com.pyxis.greenhopper.jira:gh-sprint";
const EPIC_LINK_SCHEMA: &str = "com.pyxis.greenhopper.jira:gh-epic-link";
const STORY_POINTS_NAME: &str = "Story Points";

#[derive(Clone, Debug)]
struct FieldIds {
    sprint: String,
    epic_link: Option<String>,
    story_points: Option<String>,
}

fn check_key(key: &str) -> Result<(), JiraError> {
    if key.is_empty()
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(JiraError::Parse(format!("invalid issue key: {key}")));
    }
    Ok(())
}

/// A string field's text; empty when absent.
fn text(v: &serde_json::Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// The key in the task's Epic Link field, when the field exists and is set.
fn epic_key(ids: &FieldIds, fields: &serde_json::Value) -> Option<String> {
    ids.epic_link
        .as_deref()
        .and_then(|id| fields[id].as_str())
        .and_then(opt_clean)
}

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
    let mut end_date = None;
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
            "endDate" => end_date = opt_clean(val),
            _ => {}
        }
    }
    Some(Sprint {
        id: id?,
        name: name.unwrap_or_default(),
        state: state.unwrap_or_default(),
        start_date,
        end_date,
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
                end_date: o
                    .get("endDate")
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

/// The active sprint the user works in: of the ACTIVE sprints the issues
/// are in, the one that started last.
fn active_sprint<'a>(sprints: impl Iterator<Item = &'a Sprint>) -> Option<Sprint> {
    let mut best: Option<&Sprint> = None;
    for sp in sprints.filter(|s| s.state == "ACTIVE") {
        let better = match best {
            None => true,
            Some(b) => {
                let a = sp.start_date.as_deref().and_then(parse_ts);
                let c = b.start_date.as_deref().and_then(parse_ts);
                a > c
            }
        };
        if better {
            best = Some(sp);
        }
    }
    best.cloned()
}

/// The active sprint and the items in it; without one, every item.
fn in_active_sprint<T>(
    items: Vec<T>,
    sprints: impl Fn(&T) -> &[Sprint],
) -> (Option<Sprint>, Vec<T>) {
    let sprint = active_sprint(items.iter().flat_map(|i| sprints(i).iter()));
    let items = match &sprint {
        None => items,
        Some(sp) => items
            .into_iter()
            .filter(|i| sprints(i).iter().any(|s| s.id == sp.id))
            .collect(),
    };
    (sprint, items)
}

pub fn select_board(issues: Vec<Issue>) -> Board {
    let (sprint, issues) = in_active_sprint(issues, |i| &i.sprints);
    Board {
        sprint,
        issues,
        status_order: Vec::new(),
    }
}

/// Ids in a Sprint changelog value (`"11, 12"`); anything else is no ids.
fn sprint_ids(v: &serde_json::Value) -> Vec<i64> {
    v.as_str()
        .unwrap_or("")
        .split(',')
        .filter_map(|p| p.trim().parse().ok())
        .collect()
}

pub struct JiraClient {
    base: String,
    /// `base` parsed once: description images must share its origin.
    base_url: Option<ammonia::Url>,
    token: String,
    http: reqwest::Client,
    fields: Mutex<Option<FieldIds>>,
    /// Description images by absolute URL: the inlined `data:` URL, or the
    /// time of a failed attempt.
    images: Mutex<HashMap<String, Result<String, Instant>>>,
    /// Epic summaries by key; an epic's summary rarely changes.
    epics: Mutex<HashMap<String, String>>,
}

impl JiraClient {
    /// `insecure_tls` turns off certificate verification for this client only.
    pub fn new(base: String, token: String, insecure_tls: bool) -> Self {
        let http = http::client(Duration::from_secs(8), insecure_tls);
        let base = base.trim_end_matches('/').to_string();
        Self {
            base_url: ammonia::Url::parse(&base).ok(),
            base,
            token,
            http,
            fields: Mutex::new(None),
            images: Mutex::new(HashMap::new()),
            epics: Mutex::new(HashMap::new()),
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
            .map_err(|e| classify_network(error_chain(&e)))?;
        let status = resp.status();
        if matches!(status.as_u16(), 401 | 403) {
            return Err(JiraError::Unauthorized);
        }
        if !status.is_success() {
            return Err(JiraError::Http(status.as_u16()));
        }
        resp.json()
            .await
            .map_err(|e| JiraError::Parse(e.to_string()))
    }

    /// The Sprint field's id; doubles as the connection check in settings.
    pub async fn sprint_field_id(&self) -> Result<String, JiraError> {
        Ok(self.field_ids().await?.sprint)
    }

    /// Ids of the custom fields, looked up once by schema (Sprint, Epic
    /// Link) or exact name (Story Points: similar names exist).
    async fn field_ids(&self) -> Result<FieldIds, JiraError> {
        if let Some(ids) = crate::config::lock(&self.fields).clone() {
            return Ok(ids);
        }
        let v = self
            .get_json(&format!("{}/rest/api/2/field", self.base), &[])
            .await?;
        let all = v
            .as_array()
            .ok_or_else(|| JiraError::Parse("field: expected an array".into()))?;
        let id = |f: Option<&serde_json::Value>| f.and_then(|f| f["id"].as_str()).map(String::from);
        let by_schema = |schema: &str| {
            id(all
                .iter()
                .find(|f| f["schema"]["custom"].as_str() == Some(schema)))
        };
        let ids = FieldIds {
            sprint: by_schema(SPRINT_SCHEMA)
                .ok_or_else(|| JiraError::Parse("Sprint field not found".into()))?,
            epic_link: by_schema(EPIC_LINK_SCHEMA),
            story_points: id(all.iter().find(|f| {
                f["name"].as_str() == Some(STORY_POINTS_NAME)
                    && f["schema"]["type"].as_str() == Some("number")
            })),
        };
        *crate::config::lock(&self.fields) = Some(ids.clone());
        Ok(ids)
    }

    async fn search(
        &self,
        jql: &str,
        fields: &str,
        expand: Option<&str>,
    ) -> Result<Vec<serde_json::Value>, JiraError> {
        let mut q = vec![("jql", jql), ("fields", fields), ("maxResults", "200")];
        if let Some(e) = expand {
            q.push(("expand", e));
        }
        let mut v = self
            .get_json(&format!("{}/rest/api/2/search", self.base), &q)
            .await?;
        match v["issues"].take() {
            serde_json::Value::Array(a) => Ok(a),
            _ => Err(JiraError::Parse("search: no issues".into())),
        }
    }

    /// Cleaned description HTML with Jira-hosted images inlined as data
    /// URLs; images that cannot be fetched lose their `src`.
    pub async fn render_description(&self, html: &str) -> String {
        use futures_util::StreamExt;
        let images: HashMap<String, String> =
            futures_util::stream::iter(crate::description::image_srcs(html, &self.base))
                .map(|url| async move {
                    let data = self.cached_image(&url).await;
                    data.map(|d| (url, d))
                })
                .buffer_unordered(IMAGE_FETCHES)
                .filter_map(|x| async move { x })
                .collect()
                .await;
        crate::description::sanitize(html, &self.base, images)
    }

    /// `image_data_url` behind a cache: successes are kept for the client's
    /// lifetime, failures for `FAILED_IMAGE_RETRY` (the details poll would
    /// otherwise retry them every minute).
    async fn cached_image(&self, url: &str) -> Option<String> {
        match crate::config::lock(&self.images).get(url) {
            Some(Ok(data)) => return Some(data.clone()),
            Some(Err(at)) if at.elapsed() < FAILED_IMAGE_RETRY => return None,
            _ => {}
        }
        let data = self.image_data_url(url).await;
        let entry = data.clone().ok_or_else(Instant::now);
        crate::config::lock(&self.images).insert(url.to_string(), entry);
        data
    }

    /// `data:` URL of an image on the Jira host; `None` for other hosts,
    /// failed requests, non-images and anything over `MAX_IMAGE_BYTES`.
    async fn image_data_url(&self, url: &str) -> Option<String> {
        use base64::Engine;
        let same_origin = match (ammonia::Url::parse(url), &self.base_url) {
            (Ok(u), Some(b)) => u.origin() == b.origin(),
            _ => false,
        };
        if !same_origin {
            return None;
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
        Some(format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&body)
        ))
    }

    /// Cached summary of an epic. It is a nice-to-have: a failed lookup
    /// leaves it out and keeps the details.
    async fn epic_summary(&self, key: &str) -> Option<String> {
        if let Some(hit) = crate::config::lock(&self.epics).get(key) {
            return Some(hit.clone());
        }
        let summary = self
            .search(&format!("key = \"{key}\""), "summary", None)
            .await
            .ok()?
            .first()?["fields"]["summary"]
            .as_str()
            .and_then(opt_clean)?;
        crate::config::lock(&self.epics).insert(key.to_string(), summary.clone());
        Some(summary)
    }

    async fn epic_ref(&self, key: String) -> EpicRef {
        EpicRef {
            summary: self.epic_summary(&key).await,
            key,
        }
    }

    pub async fn fetch_issue_details(&self, key: &str) -> Result<IssueDetails, JiraError> {
        check_key(key)?;
        let ids = self.field_ids().await?;
        let mut fields = String::from("assignee,reporter,labels,components,duedate,description");
        for id in [&ids.story_points, &ids.epic_link].into_iter().flatten() {
            fields.push(',');
            fields.push_str(id);
        }
        let issues = self
            .search(&format!("key = \"{key}\""), &fields, Some("renderedFields"))
            .await?;
        let it = issues
            .first()
            .ok_or_else(|| JiraError::Parse("issue not found".into()))?;
        let f = &it["fields"];
        let opt = |p: &serde_json::Value| p.as_str().and_then(opt_clean);
        let strings = |p: &serde_json::Value| -> Vec<String> {
            p.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        };
        let epic = match epic_key(&ids, f) {
            None => None,
            Some(k) => Some(self.epic_ref(k).await),
        };
        let description_html = match it["renderedFields"]["description"].as_str() {
            Some(h) if !h.trim().is_empty() => Some(self.render_description(h).await),
            _ => None,
        };
        Ok(IssueDetails {
            assignee: opt(&f["assignee"]["displayName"]),
            reporter: opt(&f["reporter"]["displayName"]),
            story_points: ids.story_points.as_deref().and_then(|id| f[id].as_f64()),
            epic,
            labels: strings(&f["labels"]),
            components: f["components"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["name"].as_str().map(String::from))
                .collect(),
            due_date: opt(&f["duedate"]),
            description_html,
        })
    }

    /// Everything the analysis needs from Jira: the task's own fields, its
    /// links, its epic and the epic's other tasks. The siblings are a
    /// nice-to-have: a failed search leaves them empty.
    pub async fn fetch_task_context(&self, key: &str) -> Result<TaskContext, JiraError> {
        check_key(key)?;
        let ids = self.field_ids().await?;
        let mut fields = String::from("summary,description,issuetype,status,issuelinks");
        if let Some(id) = &ids.epic_link {
            fields.push(',');
            fields.push_str(id);
        }
        let issues = self
            .search(&format!("key = \"{key}\""), &fields, None)
            .await?;
        let it = issues
            .first()
            .ok_or_else(|| JiraError::Parse("issue not found".into()))?;
        let f = &it["fields"];
        let links = f["issuelinks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| {
                let (relation, other) =
                    match (l["outwardIssue"].is_object(), l["inwardIssue"].is_object()) {
                        (true, _) => (&l["type"]["outward"], &l["outwardIssue"]),
                        (_, true) => (&l["type"]["inward"], &l["inwardIssue"]),
                        _ => return None,
                    };
                Some(LinkedIssue {
                    relation: text(relation),
                    key: other["key"].as_str()?.to_string(),
                    summary: text(&other["fields"]["summary"]),
                })
            })
            .collect();
        let (epic, epic_siblings) = match epic_key(&ids, f) {
            None => (None, Vec::new()),
            Some(k) => {
                let siblings_jql = format!("\"Epic Link\" = {k} AND key != {key}");
                let (siblings, epic) = futures_util::future::join(
                    self.search(&siblings_jql, "summary", None),
                    self.epic_ref(k),
                )
                .await;
                let siblings = siblings
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|i| {
                        Some(IssueRef {
                            key: i["key"].as_str()?.to_string(),
                            summary: text(&i["fields"]["summary"]),
                        })
                    })
                    .collect();
                (Some(epic), siblings)
            }
        };
        Ok(TaskContext {
            key: key.to_string(),
            summary: text(&f["summary"]),
            description: text(&f["description"]),
            issue_type: text(&f["issuetype"]["name"]),
            status: text(&f["status"]["name"]),
            status_category: text(&f["status"]["statusCategory"]["key"]),
            epic,
            links,
            epic_siblings,
        })
    }

    /// The task's summary and description (wiki markup as written), the
    /// text its analysis hash covers.
    pub async fn fetch_summary_description(
        &self,
        key: &str,
    ) -> Result<(String, String), JiraError> {
        check_key(key)?;
        let issues = self
            .search(&format!("key = \"{key}\""), "summary,description", None)
            .await?;
        let f = &issues
            .first()
            .ok_or_else(|| JiraError::Parse("issue not found".into()))?["fields"];
        Ok((text(&f["summary"]), text(&f["description"])))
    }

    pub async fn fetch_board(&self) -> Result<Board, JiraError> {
        let sf = self.field_ids().await?.sprint;
        let fields = format!("summary,status,issuetype,priority,updated,{sf}");
        let raw = self.search(JQL, &fields, None).await?;
        let mut issues = Vec::with_capacity(raw.len());
        for it in &raw {
            let f = &it["fields"];
            let (summary, issue_type) = (text(&f["summary"]), text(&f["issuetype"]["name"]));
            issues.push(Issue {
                key: it["key"]
                    .as_str()
                    .ok_or_else(|| JiraError::Parse("missing key".into()))?
                    .to_string(),
                kind: TaskKind::of(&issue_type, &summary),
                summary,
                status: text(&f["status"]["name"]),
                status_category: text(&f["status"]["statusCategory"]["key"]),
                issue_type,
                priority: f["priority"]["name"].as_str().and_then(opt_clean),
                updated: text(&f["updated"]),
                sprints: parse_sprint_value(&f[sf.as_str()]),
            });
        }
        Ok(select_board(issues))
    }

    /// The board's issues with story points and changelog (status and
    /// Sprint changes), limited to the active sprint.
    pub async fn fetch_planning(&self) -> Result<(Option<Sprint>, Vec<PlanIssue>), JiraError> {
        let ids = self.field_ids().await?;
        let sf = ids.sprint.as_str();
        let mut fields = format!("summary,status,priority,created,{sf}");
        if let Some(id) = &ids.story_points {
            fields.push(',');
            fields.push_str(id);
        }
        let raw = self.search(JQL, &fields, Some("changelog")).await?;
        let mut rows = Vec::with_capacity(raw.len());
        for it in &raw {
            let f = &it["fields"];
            let mut status_changes = Vec::new();
            let mut sprint_changes = Vec::new();
            for h in it["changelog"]["histories"]
                .as_array()
                .into_iter()
                .flatten()
            {
                let at = text(&h["created"]);
                for item in h["items"].as_array().into_iter().flatten() {
                    let field = item["field"].as_str().unwrap_or("");
                    if field == "status" {
                        status_changes.push(StatusChange {
                            at: at.clone(),
                            to: text(&item["toString"]),
                        });
                    } else if item["fieldId"].as_str() == Some(sf) || field == "Sprint" {
                        sprint_changes.push(SprintChange {
                            at: at.clone(),
                            sprint_ids: sprint_ids(&item["to"]),
                        });
                    }
                }
            }
            status_changes.sort_by_cached_key(|c| parse_ts(&c.at));
            sprint_changes.sort_by_cached_key(|c| parse_ts(&c.at));
            let issue = PlanIssue {
                key: it["key"]
                    .as_str()
                    .ok_or_else(|| JiraError::Parse("missing key".into()))?
                    .to_string(),
                summary: text(&f["summary"]),
                status: text(&f["status"]["name"]),
                status_category: text(&f["status"]["statusCategory"]["key"]),
                priority: f["priority"]["name"].as_str().and_then(opt_clean),
                created: text(&f["created"]),
                story_points: ids.story_points.as_deref().and_then(|id| f[id].as_f64()),
                status_changes,
                sprint_changes,
            };
            rows.push((issue, parse_sprint_value(&f[sf])));
        }
        let (sprint, rows) = in_active_sprint(rows, |(_, s)| s);
        Ok((sprint, rows.into_iter().map(|(i, _)| i).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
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
    async fn inline_images_fetches_concurrently() {
        let server = MockServer::start().await;
        for p in ["/a.png", "/b.png", "/c.png"] {
            Mock::given(method("GET"))
                .and(path(p))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("content-type", "image/png")
                        .set_body_bytes(vec![1u8])
                        .set_delay(Duration::from_millis(600)),
                )
                .mount(&server)
                .await;
        }
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let started = std::time::Instant::now();
        let out = c
            .render_description(r#"<img src="/a.png"><img src="/b.png"><img src="/c.png">"#)
            .await;
        assert_eq!(out.matches("data:image/png").count(), 3, "{out}");
        assert!(started.elapsed() < Duration::from_millis(1500));
    }

    #[tokio::test]
    async fn inline_images_remembers_failures() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/a.png"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        for _ in 0..2 {
            let out = c.render_description(r#"<img src="/a.png">"#).await;
            assert!(!out.contains("src="), "{out}");
        }
    }

    #[tokio::test]
    async fn inline_images_matches_host_by_origin() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/a.png"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/png")
                    .set_body_bytes(vec![1u8]),
            )
            .mount(&server)
            .await;
        // Configured with an upper-case host; Jira renders a lower-case one.
        let base = server.uri().replace("127.0.0.1", "LOCALHOST");
        let html = format!(
            r#"<img src="{}/a.png">"#,
            server.uri().replace("127.0.0.1", "localhost")
        );
        let c = JiraClient::new(base, "t".into(), false);
        let out = c.render_description(&html).await;
        assert!(out.contains("data:image/png"), "{out}");
    }

    #[tokio::test]
    async fn inline_images_do_not_follow_redirects_off_the_jira_origin() {
        let other = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/x.png"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/png")
                    .set_body_bytes(vec![1u8]),
            )
            .expect(0)
            .mount(&other)
            .await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/a.png"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/x.png", other.uri()).as_str()),
            )
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let out = c.render_description(r#"<img src="/a.png">"#).await;
        assert!(!out.contains("src="), "{out}");
    }

    #[tokio::test]
    async fn inline_images_follow_redirects_within_the_jira_origin() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/a.png"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", "/b.png"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/b.png"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/png")
                    .set_body_bytes(vec![1u8]),
            )
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let out = c.render_description(r#"<img src="/a.png">"#).await;
        assert!(out.contains("data:image/png"), "{out}");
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

    async fn mock_fields_full(server: &MockServer) {
        Mock::given(method("GET")).and(path("/rest/api/2/field"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id":"summary","name":"Summary","schema":{"type":"string"}},
                {"id":"customfield_10020","name":"Sprint","schema":{"type":"array","custom":"com.pyxis.greenhopper.jira:gh-sprint"}},
                {"id":"customfield_37384","name":"Story points (not dev)","schema":{"type":"number"}},
                {"id":"customfield_17991","name":"Original story points","schema":{"type":"number"}},
                {"id":"customfield_10372","name":"Story Points","schema":{"type":"number"}},
                {"id":"customfield_10008","name":"Epic Link","schema":{"type":"any","custom":"com.pyxis.greenhopper.jira:gh-epic-link"}}
            ])))
            .mount(server).await;
    }

    fn details_issue(extra: serde_json::Value, rendered: serde_json::Value) -> serde_json::Value {
        let mut fields = json!({
            "summary":"Do it",
            "status":{"name":"In Progress","statusCategory":{"key":"indeterminate"}},
            "issuetype":{"name":"Story"},
            "priority":{"name":"High"},
            "assignee":{"displayName":"Ivan"},
            "reporter":{"displayName":"Olga"},
            "labels":["net"],
            "components":[{"name":"lb"}],
            "duedate":"2026-12-20"
        });
        for (k, v) in extra.as_object().unwrap() {
            fields[k] = v.clone();
        }
        json!({"issues":[{"key":"A-1","fields":fields,"renderedFields":rendered}]})
    }

    async fn mock_details(server: &MockServer, body: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search"))
            .and(query_param("jql", "key = \"A-1\""))
            .and(query_param("expand", "renderedFields"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn details_maps_fields() {
        let server = MockServer::start().await;
        mock_fields_full(&server).await;
        mock_details(
            &server,
            details_issue(
                json!({"customfield_10372":5.0,"customfield_37384":99.0,"customfield_10008":"A-100"}),
                json!({"description":"<p>hi</p>"}),
            ),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search"))
            .and(query_param("jql", "key = \"A-100\""))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    json!({"issues":[{"key":"A-100","fields":{"summary":"LB 2.0"}}]}),
                ),
            )
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let d = c.fetch_issue_details("A-1").await.unwrap();
        assert_eq!(d.assignee.as_deref(), Some("Ivan"));
        assert_eq!(d.reporter.as_deref(), Some("Olga"));
        assert_eq!(d.story_points, Some(5.0));
        assert_eq!(
            d.epic,
            Some(EpicRef {
                key: "A-100".into(),
                summary: Some("LB 2.0".into())
            })
        );
        assert_eq!(d.labels, vec!["net".to_string()]);
        assert_eq!(d.components, vec!["lb".to_string()]);
        assert_eq!(d.due_date.as_deref(), Some("2026-12-20"));
        assert_eq!(d.description_html.as_deref(), Some("<p>hi</p>"));
    }

    #[tokio::test]
    async fn details_without_custom_fields() {
        let server = MockServer::start().await;
        mock_field(&server).await;
        mock_details(
            &server,
            details_issue(json!({}), json!({"description":"<p>hi</p>"})),
        )
        .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let d = c.fetch_issue_details("A-1").await.unwrap();
        assert_eq!(d.story_points, None);
        assert_eq!(d.epic, None);
        // Only the field list and one search: no epic lookup.
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn details_without_description() {
        for rendered in [
            json!({"description":null}),
            json!({"description":""}),
            json!(null),
        ] {
            let server = MockServer::start().await;
            mock_field(&server).await;
            mock_details(&server, details_issue(json!({}), rendered.clone())).await;
            let c = JiraClient::new(server.uri(), "t".into(), false);
            let d = c.fetch_issue_details("A-1").await.unwrap();
            assert_eq!(d.description_html, None, "{rendered}");
        }
    }

    #[tokio::test]
    async fn details_rejects_bad_key() {
        let server = MockServer::start().await;
        mock_field(&server).await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        assert!(c.fetch_issue_details("A-1\" OR x").await.is_err());
        assert!(c.fetch_issue_details("").await.is_err());
        let reqs = server.received_requests().await.unwrap();
        assert!(reqs.iter().all(|r| r.url.path() != "/rest/api/2/search"));
    }

    #[tokio::test]
    async fn details_issue_not_found() {
        let server = MockServer::start().await;
        mock_field(&server).await;
        mock_details(&server, json!({"issues":[]})).await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        assert!(matches!(
            c.fetch_issue_details("A-1").await,
            Err(JiraError::Parse(_))
        ));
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
                start_date: Some("2026-12-01T10:00:00.000+03:00".into()),
                end_date: None,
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
                start_date: Some("2026-12-02T09:00:00.000Z".into()),
                end_date: None,
            }]
        );
    }

    #[test]
    fn parses_end_date_from_string_and_object() {
        let end = "2026-12-26T10:00:00.000+03:00";
        let v = json!([
            "x.Sprint@1[id=7,rapidViewId=3,state=ACTIVE,name=S7,startDate=2026-12-14T10:00:00.000+03:00,endDate=2026-12-26T10:00:00.000+03:00,completeDate=<null>,sequence=7]",
            {"id":5,"state":"active","endDate":end}
        ]);
        let s = parse_sprint_value(&v);
        assert_eq!(s[0].end_date.as_deref(), Some(end));
        assert_eq!(s[1].end_date.as_deref(), Some(end));
    }

    fn sp(id: i64, start: &str) -> Sprint {
        Sprint {
            id,
            name: format!("S{id}"),
            state: "ACTIVE".into(),
            start_date: Some(start.into()),
            end_date: None,
        }
    }
    #[test]
    fn the_kind_follows_the_type_and_the_tag() {
        for (issue_type, summary, kind) in [
            ("Change task", "s", TaskKind::Dev),
            (" CHANGE TASK ", "s", TaskKind::Dev),
            ("Process task", "s", TaskKind::Analytics),
            ("Bug", "s", TaskKind::Bug),
            ("Task", "s", TaskKind::Other),
            ("", "", TaskKind::Other),
            ("Change task", "[Аналитика] (x)", TaskKind::Analytics),
            ("Task", "[Backend] [ analytics ] x", TaskKind::Analytics),
            ("Change task", "[Go] (Аналитика x)", TaskKind::Dev),
            ("Change task", "[Аналитика x", TaskKind::Dev),
        ] {
            assert_eq!(
                TaskKind::of(issue_type, summary),
                kind,
                "{issue_type}, {summary}"
            );
        }
    }

    fn issue(key: &str, sprints: Vec<Sprint>) -> Issue {
        Issue {
            key: key.into(),
            summary: "s".into(),
            status: "Open".into(),
            status_category: "new".into(),
            issue_type: "Task".into(),
            kind: TaskKind::Other,
            priority: None,
            updated: String::new(),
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
    async fn fetch_planning_maps_changelog() {
        let server = MockServer::start().await;
        mock_fields_full(&server).await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search"))
            .and(query_param("expand", "changelog"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"issues":[{
                "key":"A-1",
                "fields":{
                    "summary":"Do it",
                    "status":{"name":"In Progress","statusCategory":{"key":"indeterminate"}},
                    "issuetype":{"name":"Story"},
                    "priority":{"name":"High"},
                    "created":"2026-12-10T09:00:00.000+0300",
                    "customfield_10372":5.0,
                    "customfield_10020":["x.Sprint@1[id=12,rapidViewId=3,state=ACTIVE,name=S12,startDate=2026-12-14T10:00:00.000+03:00,endDate=2026-12-26T10:00:00.000+03:00]"]
                },
                "changelog":{"histories":[
                    {"created":"2026-12-18T12:00:00.000+0300","items":[
                        {"field":"status","toString":"Done"}
                    ]},
                    {"created":"2026-12-17T12:00:00.000+0300","items":[
                        {"field":"Sprint","fieldId":"customfield_10020","from":"11","to":"11, 12"},
                        {"field":"status","toString":"In Progress"},
                        {"field":"assignee","toString":"me"}
                    ]}
                ]}
            }]})))
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let (sprint, issues) = c.fetch_planning().await.unwrap();
        let sp = sprint.unwrap();
        assert_eq!(sp.id, 12);
        assert_eq!(
            sp.end_date.as_deref(),
            Some("2026-12-26T10:00:00.000+03:00")
        );
        let i = &issues[0];
        assert_eq!(i.key, "A-1");
        assert_eq!(i.created, "2026-12-10T09:00:00.000+0300");
        assert_eq!(i.story_points, Some(5.0));
        assert_eq!(i.priority.as_deref(), Some("High"));
        assert_eq!(
            i.sprint_changes,
            vec![SprintChange {
                at: "2026-12-17T12:00:00.000+0300".into(),
                sprint_ids: vec![11, 12]
            }]
        );
        assert_eq!(
            i.status_changes,
            vec![
                StatusChange {
                    at: "2026-12-17T12:00:00.000+0300".into(),
                    to: "In Progress".into()
                },
                StatusChange {
                    at: "2026-12-18T12:00:00.000+0300".into(),
                    to: "Done".into()
                },
            ]
        );
    }

    #[tokio::test]
    async fn fetch_planning_without_changelog_or_story_points() {
        let server = MockServer::start().await;
        mock_field(&server).await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"issues":[{
                "key":"A-2",
                "fields":{
                    "summary":"x",
                    "status":{"name":"Done","statusCategory":{"key":"done"}},
                    "issuetype":{"name":"Task"},
                    "created":"2026-12-15T09:00:00.000+0300",
                    "customfield_10020":["x.Sprint@1[id=12,rapidViewId=3,state=ACTIVE,name=S12,startDate=2026-12-14T10:00:00.000+03:00,endDate=<null>]"]
                }
            }]})))
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let (_, issues) = c.fetch_planning().await.unwrap();
        let i = &issues[0];
        assert_eq!(i.story_points, None);
        assert_eq!(i.status_category, "done");
        assert!(i.status_changes.is_empty());
        assert!(i.sprint_changes.is_empty());
    }

    #[test]
    fn sprint_change_ids_tolerate_empty_and_spaces() {
        assert_eq!(sprint_ids(&json!("")), Vec::<i64>::new());
        assert_eq!(sprint_ids(&json!(null)), Vec::<i64>::new());
        assert_eq!(sprint_ids(&json!(" 3,4 , 5")), vec![3, 4, 5]);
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
    async fn board_carries_updated() {
        let server = MockServer::start().await;
        mock_field(&server).await;
        Mock::given(method("GET")).and(path("/rest/api/2/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"issues":[{
                "key":"A-1",
                "fields":{
                    "summary":"s",
                    "updated":"2026-12-17T10:00:00.000+0300",
                    "status":{"name":"Open","statusCategory":{"key":"new"}},
                    "issuetype":{"name":"Task"},
                    "customfield_10020":["x.Sprint@1[id=12,rapidViewId=3,state=ACTIVE,name=Sprint 42,startDate=2026-12-01T10:00:00.000+03:00,endDate=<null>]"]
                }}]})))
            .mount(&server).await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let b = c.fetch_board().await.unwrap();
        assert_eq!(b.issues[0].updated, "2026-12-17T10:00:00.000+0300");
        let reqs = server.received_requests().await.unwrap();
        let search = reqs
            .iter()
            .find(|r| r.url.path() == "/rest/api/2/search")
            .unwrap();
        let fields = search
            .url
            .query_pairs()
            .find(|(k, _)| k == "fields")
            .unwrap()
            .1
            .to_string();
        assert!(fields.split(',').any(|f| f == "updated"), "{fields}");
    }

    fn ctx_issue(extra: serde_json::Value) -> serde_json::Value {
        let mut fields = json!({
            "summary":"Do it",
            "description":"h1. Goal\nwiki",
            "status":{"name":"In Progress","statusCategory":{"key":"indeterminate"}},
            "issuetype":{"name":"Story"},
            "issuelinks":[
                {"type":{"outward":"blocks","inward":"is blocked by"},
                 "outwardIssue":{"key":"A-2","fields":{"summary":"S2"}}},
                {"type":{"outward":"blocks","inward":"is blocked by"},
                 "inwardIssue":{"key":"A-3","fields":{"summary":"S3"}}}
            ]
        });
        for (k, v) in extra.as_object().unwrap() {
            fields[k] = v.clone();
        }
        json!({"issues":[{"key":"A-1","fields":fields}]})
    }

    async fn mock_search(server: &MockServer, jql: &str, body: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search"))
            .and(query_param("jql", jql))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn task_context_reads_links_epic_and_siblings() {
        let server = MockServer::start().await;
        mock_fields_full(&server).await;
        mock_search(
            &server,
            "key = \"A-1\"",
            ctx_issue(json!({"customfield_10008":"E-1"})),
        )
        .await;
        mock_search(
            &server,
            "key = \"E-1\"",
            json!({"issues":[{"key":"E-1","fields":{"summary":"Epic"}}]}),
        )
        .await;
        mock_search(
            &server,
            "\"Epic Link\" = E-1 AND key != A-1",
            json!({"issues":[{"key":"A-5","fields":{"summary":"S5"}}]}),
        )
        .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let t = c.fetch_task_context("A-1").await.unwrap();
        assert_eq!(t.key, "A-1");
        assert_eq!(t.summary, "Do it");
        assert_eq!(t.description, "h1. Goal\nwiki");
        assert_eq!(t.issue_type, "Story");
        assert_eq!(t.status, "In Progress");
        assert_eq!(t.status_category, "indeterminate");
        let link = |r: &str, k: &str, s: &str| LinkedIssue {
            relation: r.into(),
            key: k.into(),
            summary: s.into(),
        };
        assert_eq!(
            t.links,
            vec![
                link("blocks", "A-2", "S2"),
                link("is blocked by", "A-3", "S3")
            ]
        );
        assert_eq!(
            t.epic,
            Some(EpicRef {
                key: "E-1".into(),
                summary: Some("Epic".into())
            })
        );
        assert_eq!(
            t.epic_siblings,
            vec![IssueRef {
                key: "A-5".into(),
                summary: "S5".into()
            }]
        );
    }

    #[tokio::test]
    async fn task_context_without_epic_skips_siblings_search() {
        let server = MockServer::start().await;
        mock_fields_full(&server).await;
        mock_search(
            &server,
            "key = \"A-1\"",
            ctx_issue(json!({"description":null})),
        )
        .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let t = c.fetch_task_context("A-1").await.unwrap();
        assert_eq!(t.epic, None);
        assert!(t.epic_siblings.is_empty());
        assert_eq!(t.description, "");
        // Field list and one search only.
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn task_context_survives_a_failed_siblings_search() {
        let server = MockServer::start().await;
        mock_fields_full(&server).await;
        mock_search(
            &server,
            "key = \"A-1\"",
            ctx_issue(json!({"customfield_10008":"E-1"})),
        )
        .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let t = c.fetch_task_context("A-1").await.unwrap();
        assert!(t.epic_siblings.is_empty());
        assert_eq!(t.epic.unwrap().key, "E-1");
    }

    #[tokio::test]
    async fn summary_description_asks_only_for_the_hashed_text() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search"))
            .and(query_param("jql", "key = \"A-1\""))
            .and(query_param("fields", "summary,description"))
            .respond_with(ResponseTemplate::new(200).set_body_json(ctx_issue(json!({}))))
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        let (summary, description) = c.fetch_summary_description("A-1").await.unwrap();
        assert_eq!(summary, "Do it");
        assert_eq!(description, "h1. Goal\nwiki");
        assert!(c.fetch_summary_description("A-1\" OR x").await.is_err());
    }

    #[tokio::test]
    async fn task_context_rejects_bad_key() {
        let server = MockServer::start().await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        assert!(c.fetch_task_context("A-1\" OR x").await.is_err());
        assert!(server.received_requests().await.unwrap().is_empty());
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
    async fn forbidden_is_unauthorized() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/field"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        let c = JiraClient::new(server.uri(), "t".into(), false);
        assert!(matches!(
            c.sprint_field_id().await,
            Err(JiraError::Unauthorized)
        ));
    }

    #[test]
    fn classify_network_detects_tls() {
        assert!(matches!(
            classify_network(
                "error sending request: invalid peer certificate: UnknownIssuer".into()
            ),
            JiraError::Tls(_)
        ));
        assert!(matches!(
            classify_network("error sending request: Connection refused".into()),
            JiraError::Network(_)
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
