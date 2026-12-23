//! Bitbucket Server / Data Center over its REST API: the pull requests of a
//! branch, and one more on the user's click. Nothing else is written.

use crate::config::lock;
use crate::http::{self, error_chain, is_tls};
use crate::review::is_object;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;
use ts_rs::TS;

const TIMEOUT: Duration = Duration::from_secs(20);
/// Of one branch, the newest ones.
const PULLS_MAX: &str = "100";

#[derive(Debug, thiserror::Error)]
pub enum BitbucketError {
    /// Also when the token may not do what was asked.
    #[error("Bitbucket did not accept the token. {0}")]
    Unauthorized(String),
    #[error("Bitbucket: {1} (HTTP {0})")]
    Http(u16, String),
    #[error("Bitbucket: network: {0}")]
    Network(String),
    #[error("Bitbucket: TLS certificate: {0}")]
    Tls(String),
    #[error("Bitbucket: unexpected answer: {0}")]
    Parse(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PrState {
    Open,
    Merged,
    Declined,
}

/// A pull request within one repository.
#[derive(Clone, Debug, PartialEq)]
pub struct Pr {
    /// See `repo_id`.
    pub repo: String,
    pub id: u32,
    pub from: String,
    pub to: String,
    pub state: PrState,
    /// The last commit of `from`; of a merged one, when it was merged.
    pub tip: Option<String>,
    /// The commit a merged one became in `to`.
    pub merge: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Reviewer {
    pub name: String,
    pub display_name: String,
}

/// What the user agreed to create.
pub struct NewPr<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    /// Their `name`s.
    pub reviewers: &'a [String],
}

/// Bitbucket as last heard.
#[derive(Clone, Debug, Default)]
pub struct Site {
    pub base: String,
    pub prs: Vec<Pr>,
}

impl Site {
    /// Whether `host` of a repository's address is this server.
    pub fn is_at(&self, host: &str) -> bool {
        host_of(&self.base).is_some_and(|h| h.eq_ignore_ascii_case(host))
    }
}

fn host_of(base: &str) -> Option<String> {
    Some(ammonia::Url::parse(base).ok()?.host_str()?.to_string())
}

/// Bitbucket does not tell the case of names apart.
pub fn repo_id(project: &str, slug: &str) -> String {
    format!("{project}/{slug}").to_lowercase()
}

pub struct Bitbucket {
    base: String,
    token: String,
    http: reqwest::Client,
    /// What was told, by repository and source branch. It goes with the
    /// connection: another server or token starts anew.
    known: Mutex<HashMap<(String, String), Vec<Pr>>>,
}

impl Bitbucket {
    pub fn new(base: &str, token: String, insecure_tls: bool) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            token,
            http: http::client(TIMEOUT, insecure_tls),
            known: Mutex::default(),
        }
    }

    pub fn site(&self) -> Site {
        Site {
            base: self.base.clone(),
            prs: lock(&self.known).values().flatten().cloned().collect(),
        }
    }

    /// Fails when the server is not there or does not take the token.
    pub async fn check(&self) -> Result<(), BitbucketError> {
        let url = format!("{}/rest/api/1.0/repos", self.base);
        let (answer, _) = self
            .send(self.http.get(url).query(&[("limit", "1")]))
            .await?;
        // Any web page answers 200.
        match answer.get("values") {
            Some(Value::Array(_)) => Ok(()),
            _ => Err(BitbucketError::Parse("is this Bitbucket Server?".into())),
        }
    }

    /// Asks for the pull requests from the branch. `only_open`: for a branch
    /// with a long history, whose merges git tells.
    pub async fn load(
        &self,
        project: &str,
        slug: &str,
        from: &str,
        only_open: bool,
    ) -> Result<(), BitbucketError> {
        let at = format!("refs/heads/{from}");
        let query = [
            ("at", at.as_str()),
            ("direction", "OUTGOING"),
            ("state", if only_open { "OPEN" } else { "ALL" }),
            ("order", "NEWEST"),
            ("limit", PULLS_MAX),
        ];
        let url = format!("{}/pull-requests", self.repo_url(project, slug));
        let (answer, _) = self.send(self.http.get(url).query(&query)).await?;
        let repo = repo_id(project, slug);
        let values = answer.get("values").and_then(Value::as_array);
        let values = values.ok_or_else(|| BitbucketError::Parse("no pull requests".into()))?;
        let prs = values.iter().filter_map(|v| parse(v, &repo)).collect();
        lock(&self.known).insert((repo, from.to_string()), prs);
        Ok(())
    }

    /// Who Bitbucket's own page would add; not the user, who may not review.
    pub async fn default_reviewers(
        &self,
        project: &str,
        slug: &str,
        from: &str,
        to: &str,
    ) -> Result<Vec<Reviewer>, BitbucketError> {
        let request = self.http.get(self.repo_url(project, slug));
        let (repo, me) = self.send(request).await?;
        let id = repo.get("id").and_then(Value::as_u64);
        let id = id.ok_or_else(|| BitbucketError::Parse("no repository id".into()))?;
        let query = [
            ("sourceRepoId", id.to_string()),
            ("targetRepoId", id.to_string()),
            ("sourceRefId", format!("refs/heads/{from}")),
            ("targetRefId", format!("refs/heads/{to}")),
        ];
        let url = format!(
            "{}/rest/default-reviewers/1.0/projects/{project}/repos/{slug}/reviewers",
            self.base
        );
        let (answer, _) = self.send(self.http.get(url).query(&query)).await?;
        let users = answer
            .as_array()
            .ok_or_else(|| BitbucketError::Parse("no list of reviewers".into()))?;
        Ok(users
            .iter()
            .filter_map(|u| {
                let name = u.get("name")?.as_str()?;
                let display = u.get("displayName").and_then(Value::as_str);
                Some(Reviewer {
                    name: name.to_string(),
                    display_name: display.unwrap_or(name).to_string(),
                })
            })
            .filter(|r| {
                me.as_ref()
                    .is_none_or(|me| !me.eq_ignore_ascii_case(&r.name))
            })
            .collect())
    }

    /// `only_open` as in `load`.
    pub async fn create(
        &self,
        project: &str,
        slug: &str,
        new: &NewPr<'_>,
        only_open: bool,
    ) -> Result<(), BitbucketError> {
        let of = |branch: &str| {
            json!({
                "id": format!("refs/heads/{branch}"),
                "repository": { "slug": slug, "project": { "key": project } },
            })
        };
        let reviewers = new.reviewers.iter();
        let body = json!({
            "title": new.title,
            "description": new.description,
            "fromRef": of(new.from),
            "toRef": of(new.to),
            "reviewers": reviewers.map(|r| json!({ "user": { "name": r } })).collect::<Vec<_>>(),
        });
        let url = format!("{}/pull-requests", self.repo_url(project, slug));
        let answer = match self.send(self.http.post(url).json(&body)).await {
            Ok((answer, _)) => answer,
            Err(e) => {
                // Somebody may have created one, or only the answer got lost.
                let _ = self.load(project, slug, new.from, only_open).await;
                return Err(e);
            }
        };
        let repo = repo_id(project, slug);
        // Created anyway: when its answer is odd the next Refresh finds it.
        if let Some(pr) = parse(&answer, &repo) {
            let key = (repo, new.from.to_string());
            lock(&self.known).entry(key).or_default().push(pr);
        }
        Ok(())
    }

    /// `project` and `slug` have only characters fit for a URL, see
    /// `pulls::Origin`.
    fn repo_url(&self, project: &str, slug: &str) -> String {
        format!("{}/rest/api/1.0/projects/{project}/repos/{slug}", self.base)
    }

    /// The answer, and the user the server took the token for.
    async fn send(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<(Value, Option<String>), BitbucketError> {
        let resp = request
            .bearer_auth(&self.token)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| {
                let chain = error_chain(&e);
                if is_tls(&chain) {
                    BitbucketError::Tls(chain)
                } else {
                    BitbucketError::Network(chain)
                }
            })?;
        let status = resp.status();
        let me = resp.headers().get("X-AUSERNAME");
        let me = me.and_then(|v| Some(v.to_str().ok()?.to_string()));
        if status.is_success() {
            let answer = resp.json().await;
            return answer
                .map(|a| (a, me))
                .map_err(|e| BitbucketError::Parse(error_chain(&e)));
        }
        let answer: Value = resp.json().await.unwrap_or_default();
        let said = answer.pointer("/errors/0/message").and_then(Value::as_str);
        let said = said.unwrap_or_default().trim().to_string();
        Err(match status.as_u16() {
            401 | 403 => BitbucketError::Unauthorized(said),
            code if said.is_empty() => BitbucketError::Http(code, "no explanation".into()),
            code => BitbucketError::Http(code, said),
        })
    }
}

/// `None` for one from or to a fork, or of a shape that is not known.
fn parse(v: &Value, repo: &str) -> Option<Pr> {
    let side = |name: &str| {
        let side = v.get(name)?;
        let of = side.get("repository")?;
        let project = of.pointer("/project/key")?.as_str()?;
        let same = repo_id(project, of.get("slug")?.as_str()?) == repo;
        let branch = side.get("id")?.as_str()?.strip_prefix("refs/heads/")?;
        same.then(|| branch.to_string())
    };
    // They become arguments of git.
    let commit = |at: &str| {
        let id = v.pointer(at)?.as_str()?;
        is_object(id).then(|| id.to_string())
    };
    Some(Pr {
        repo: repo.to_string(),
        id: v.get("id")?.as_u64()?.try_into().ok()?,
        from: side("fromRef")?,
        to: side("toRef")?,
        state: match v.get("state")?.as_str()? {
            "OPEN" => PrState::Open,
            "MERGED" => PrState::Merged,
            _ => PrState::Declined,
        },
        tip: commit("/fromRef/latestCommit"),
        merge: commit("/properties/mergeCommit/id"),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    pub fn pr(slug: &str, id: u32, from: &str, to: &str, state: PrState) -> Pr {
        Pr {
            repo: repo_id("IAAS", slug),
            id,
            from: from.into(),
            to: to.into(),
            state,
            tip: None,
            merge: None,
        }
    }

    const SHA: &str = "0123456789012345678901234567890123456789";
    const PULLS: &str = "/rest/api/1.0/projects/IAAS/repos/api/pull-requests";

    fn told(id: u32, state: &str, slug: &str) -> Value {
        let side = |branch: &str, slug: &str| {
            json!({"id": format!("refs/heads/{branch}"), "latestCommit": SHA,
                "repository": {"slug": slug, "project": {"key": "IAAS"}}})
        };
        json!({"id": id, "state": state, "fromRef": side("feature/K-1", slug),
            "toRef": side("test", "api"), "properties": {"mergeCommit": {"id": SHA}}})
    }

    async fn answers(m: &str, at: &str, status: u16, body: Value) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method(m))
            .and(path(at))
            .and(header("Authorization", "Bearer t"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&server)
            .await;
        server
    }

    fn client(server: &MockServer) -> Bitbucket {
        Bitbucket::new(&format!("{}/", server.uri()), "t".into(), false)
    }

    #[tokio::test]
    async fn loads_the_pull_requests_of_a_branch_and_leaves_forks_out() {
        let server = MockServer::start().await;
        let mut odd = told(5, "OPEN", "api");
        odd["fromRef"]["latestCommit"] = json!("--output=x");
        let values = json!([
            told(3, "OPEN", "api"),
            told(2, "MERGED", "api"),
            told(1, "DECLINED", "api"),
            told(4, "OPEN", "fork"),
            odd
        ]);
        Mock::given(path(PULLS))
            .and(query_param("at", "refs/heads/feature/K-1"))
            .and(query_param("direction", "OUTGOING"))
            .and(query_param("state", "ALL"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"values": values})))
            .mount(&server)
            .await;
        let b = client(&server);
        b.load("IAAS", "api", "feature/K-1", false).await.unwrap();
        // Again: replaced, not added.
        b.load("IAAS", "api", "feature/K-1", false).await.unwrap();
        let site = b.site();
        let short: Vec<_> = site.prs.iter().map(|p| (p.id, p.state)).collect();
        use PrState::*;
        assert_eq!(short, [(3, Open), (2, Merged), (1, Declined), (5, Open)]);
        assert_eq!(site.prs[1].merge.as_deref(), Some(SHA));
        assert_eq!(
            (site.prs[0].from.as_str(), site.prs[0].to.as_str()),
            ("feature/K-1", "test")
        );
        assert_eq!(site.prs[3].tip, None);
        assert!(site.is_at("127.0.0.1") && !site.is_at("github.com"));
    }

    #[tokio::test]
    async fn creates_one_and_knows_it() {
        let server = MockServer::start().await;
        let side = |b: &str| {
            json!({"id": format!("refs/heads/{b}"),
            "repository": {"slug": "api", "project": {"key": "IAAS"}}})
        };
        Mock::given(method("POST"))
            .and(path(PULLS))
            .and(body_json(json!({"title": "T", "description": "D",
                "fromRef": side("feature/K-1"), "toRef": side("test"),
                "reviewers": [{"user": {"name": "ann"}}]})))
            .respond_with(ResponseTemplate::new(201).set_body_json(told(7, "OPEN", "api")))
            .expect(1)
            .mount(&server)
            .await;
        let b = client(&server);
        let new = NewPr {
            from: "feature/K-1",
            to: "test",
            title: "T",
            description: "D",
            reviewers: &["ann".into()],
        };
        b.create("IAAS", "api", &new, false).await.unwrap();
        assert_eq!(b.site().prs[0].id, 7);
    }

    #[tokio::test]
    async fn default_reviewers_without_the_user() {
        let server = MockServer::start().await;
        Mock::given(path("/rest/api/1.0/projects/IAAS/repos/api"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("X-AUSERNAME", "Me")
                    .set_body_json(json!({"id": 12})),
            )
            .mount(&server)
            .await;
        Mock::given(path(
            "/rest/default-reviewers/1.0/projects/IAAS/repos/api/reviewers",
        ))
        .and(query_param("sourceRepoId", "12"))
        .and(query_param("targetRefId", "refs/heads/test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"name": "me", "displayName": "Me"}, {"name": "ann", "displayName": "Ann A"}])))
        .mount(&server)
        .await;
        let got = client(&server)
            .default_reviewers("IAAS", "api", "f", "test")
            .await;
        let ann = Reviewer {
            name: "ann".into(),
            display_name: "Ann A".into(),
        };
        assert_eq!(got.unwrap(), [ann]);
    }

    #[tokio::test]
    async fn failures_say_what_the_server_said() {
        let said = json!({"errors": [{"message": "Only one pull request may be open"}]});
        let server = answers("GET", "/rest/api/1.0/repos", 409, said.clone()).await;
        let e = client(&server).check().await.unwrap_err().to_string();
        assert_eq!(e, "Bitbucket: Only one pull request may be open (HTTP 409)");
        let server = answers("GET", "/rest/api/1.0/repos", 401, said).await;
        let e = client(&server).check().await.unwrap_err();
        assert!(matches!(e, BitbucketError::Unauthorized(_)));
        let server = answers("GET", "/rest/api/1.0/repos", 200, json!({"values": []})).await;
        client(&server).check().await.unwrap();
        let server = answers("GET", "/rest/api/1.0/repos", 200, json!({"other": 1})).await;
        assert!(client(&server).check().await.is_err());
    }
}
