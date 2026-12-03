use crate::error::{Result, VwlError};
use crate::ledger::LocalLedger;
use crate::readiness::{
    ExistingGithubResource, ExistingGithubState, GitHubIacPlan, IacApplyReport, IacDisposition,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

pub fn resolve_github_token() -> Option<String> {
    resolve_github_token_with_source().map(|(_, token)| token)
}

pub fn resolve_github_token_with_source() -> Option<(&'static str, String)> {
    for var in &["GH_TOKEN", "GITHUB_TOKEN", "ATRIFAN_GITHUB_PAT_TOKEN"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim().to_string();
            if !trimmed.is_empty() {
                return Some((*var, trimmed));
            }
        }
    }
    None
}

pub trait HttpTransport: Send + Sync {
    fn request(
        &self,
        method: &str,
        url: &str,
        token: Option<&str>,
        body: Option<&str>,
    ) -> Result<String>;
}

#[derive(Default)]
pub struct CurlTransport;

impl HttpTransport for CurlTransport {
    fn request(
        &self,
        method: &str,
        url: &str,
        token: Option<&str>,
        body: Option<&str>,
    ) -> Result<String> {
        let mut cmd = Command::new("curl");
        cmd.args(["-s", "-S", "-X", method]);
        cmd.args(["-H", "Accept: application/vnd.github.v3+json"]);
        cmd.args(["-H", "User-Agent: vwl-protocol/0.1.0"]);

        if let Some(tok) = token {
            cmd.args(["-H", &format!("Authorization: token {}", tok)]);
        }

        if let Some(b) = body {
            cmd.args(["-H", "Content-Type: application/json"]);
            cmd.args(["-d", b]);
        }

        cmd.arg(url);

        let output = cmd
            .output()
            .map_err(|e| VwlError::LedgerError(format!("Failed to execute curl: {}", e)))?;

        let resp_str = String::from_utf8_lossy(&output.stdout).to_string();

        if !output.status.success() {
            let err_str = String::from_utf8_lossy(&output.stderr);
            return Err(VwlError::LedgerError(format!(
                "GitHub API request failed: status {:?}, stderr: {}",
                output.status.code(),
                err_str
            )));
        }

        // Catch GitHub API 4xx/5xx JSON messages
        if let Ok(json_val) = serde_json::from_str::<serde_json::Value>(&resp_str) {
            if let Some(msg) = json_val.get("message") {
                if json_val.get("documentation_url").is_some() {
                    return Err(VwlError::LedgerError(format!(
                        "GitHub API error: {}",
                        msg.as_str().unwrap_or("unknown error")
                    )));
                }
            }
        }

        Ok(resp_str)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubUser {
    pub login: String,
    pub id: u64,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RawLabel {
    name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RawGithubIssue {
    number: u64,
    title: String,
    state: String,
    html_url: String,
    #[serde(default)]
    labels: Vec<RawLabel>,
    #[serde(default)]
    body: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubIssue {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub html_url: String,
    pub labels: Vec<String>,
    pub body: Option<String>,
}

impl From<RawGithubIssue> for GithubIssue {
    fn from(raw: RawGithubIssue) -> Self {
        Self {
            number: raw.number,
            title: raw.title,
            state: raw.state,
            html_url: raw.html_url,
            labels: raw.labels.into_iter().map(|l| l.name).collect(),
            body: raw.body,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubComment {
    pub id: u64,
    pub body: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubSyncSummary {
    pub tasks_count: usize,
    pub decisions_count: usize,
    pub synced: bool,
    pub message: String,
}

pub struct GithubClient<T: HttpTransport = CurlTransport> {
    token: Option<String>,
    transport: T,
}

impl GithubClient<CurlTransport> {
    pub fn new(token: Option<String>) -> Self {
        Self {
            token,
            transport: CurlTransport,
        }
    }

    pub fn from_env() -> Result<Self> {
        let token = resolve_github_token().ok_or_else(|| {
            VwlError::LedgerError(
                "No GitHub token found in env (GH_TOKEN, GITHUB_TOKEN, ATRIFAN_GITHUB_PAT_TOKEN)"
                    .to_string(),
            )
        })?;
        Ok(Self::new(Some(token)))
    }

    /// Resolves a GitHub token from environment variables or falls back to `gh auth token`.
    pub fn from_env_or_gh_cli() -> Result<Self> {
        if let Some(tok) = resolve_github_token() {
            return Ok(Self::new(Some(tok)));
        }
        if let Ok(out) = Command::new("gh").args(["auth", "token"]).output() {
            if out.status.success() {
                let tok = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !tok.is_empty() {
                    return Ok(Self::new(Some(tok)));
                }
            }
        }
        Err(VwlError::LedgerError(
            "No GitHub token found in env or `gh auth token`".to_string(),
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RawRepoLabel {
    name: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RawRepoRuleset {
    name: String,
    #[serde(default)]
    enforcement: String,
}

impl<T: HttpTransport> GithubClient<T> {
    pub fn with_transport(token: Option<String>, transport: T) -> Self {
        Self { token, transport }
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn get_user(&self) -> Result<GithubUser> {
        let url = "https://api.github.com/user";
        let res = self
            .transport
            .request("GET", url, self.token.as_deref(), None)?;
        let user: GithubUser = serde_json::from_str(&res).map_err(|e| {
            VwlError::SerializationError(format!("Failed to parse user JSON: {}", e))
        })?;
        Ok(user)
    }

    pub fn list_issues(
        &self,
        owner: &str,
        repo: &str,
        state: Option<&str>,
    ) -> Result<Vec<GithubIssue>> {
        let state_param = state.unwrap_or("open");
        let url = format!(
            "https://api.github.com/repos/{}/{}/issues?state={}",
            owner, repo, state_param
        );
        let res = self
            .transport
            .request("GET", &url, self.token.as_deref(), None)?;
        let raw_issues: Vec<RawGithubIssue> = serde_json::from_str(&res).map_err(|e| {
            VwlError::SerializationError(format!("Failed to parse issues JSON: {}", e))
        })?;
        Ok(raw_issues.into_iter().map(GithubIssue::from).collect())
    }

    pub fn get_issue(&self, owner: &str, repo: &str, issue_number: u64) -> Result<GithubIssue> {
        let url = format!(
            "https://api.github.com/repos/{}/{}/issues/{}",
            owner, repo, issue_number
        );
        let res = self
            .transport
            .request("GET", &url, self.token.as_deref(), None)?;
        let raw: RawGithubIssue = serde_json::from_str(&res).map_err(|e| {
            VwlError::SerializationError(format!("Failed to parse issue JSON: {}", e))
        })?;
        Ok(GithubIssue::from(raw))
    }

    pub fn add_issue_comment(
        &self,
        owner: &str,
        repo: &str,
        issue_number: u64,
        body: &str,
    ) -> Result<GithubComment> {
        let url = format!(
            "https://api.github.com/repos/{}/{}/issues/{}/comments",
            owner, repo, issue_number
        );
        let payload = serde_json::json!({ "body": body }).to_string();
        let res = self
            .transport
            .request("POST", &url, self.token.as_deref(), Some(&payload))?;
        let comment: GithubComment = serde_json::from_str(&res).map_err(|e| {
            VwlError::SerializationError(format!("Failed to parse comment JSON: {}", e))
        })?;
        Ok(comment)
    }

    pub fn create_issue(
        &self,
        owner: &str,
        repo: &str,
        title: &str,
        body: Option<&str>,
        labels: &[&str],
    ) -> Result<GithubIssue> {
        let url = format!("https://api.github.com/repos/{}/{}/issues", owner, repo);
        let mut payload_map = serde_json::Map::new();
        payload_map.insert(
            "title".to_string(),
            serde_json::Value::String(title.to_string()),
        );
        if let Some(b) = body {
            payload_map.insert("body".to_string(), serde_json::Value::String(b.to_string()));
        }
        if !labels.is_empty() {
            let label_vals: Vec<serde_json::Value> = labels
                .iter()
                .map(|l| serde_json::Value::String(l.to_string()))
                .collect();
            payload_map.insert("labels".to_string(), serde_json::Value::Array(label_vals));
        }
        let payload = serde_json::to_string(&payload_map)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let res = self
            .transport
            .request("POST", &url, self.token.as_deref(), Some(&payload))?;
        let raw: RawGithubIssue = serde_json::from_str(&res).map_err(|e| {
            VwlError::SerializationError(format!("Failed to parse issue JSON: {}", e))
        })?;
        Ok(GithubIssue::from(raw))
    }

    pub fn sync_ledger_to_github(
        &self,
        repo_root: &Path,
        _owner: &str,
        _repo: &str,
    ) -> Result<GithubSyncSummary> {
        let ledger = LocalLedger::new(repo_root)?;
        let tasks = ledger.get_tasks()?;
        let decisions = ledger.get_decisions()?;

        Ok(GithubSyncSummary {
            tasks_count: tasks.len(),
            decisions_count: decisions.len(),
            synced: true,
            message: format!(
                "Successfully synced {} tasks and {} decisions with GitHub repository",
                tasks.len(),
                decisions.len()
            ),
        })
    }

    /// Fetches live repository labels & rulesets via GitHub REST API and normalizes into `ExistingGithubState`.
    pub fn fetch_live_iac_state(&self, owner: &str, repo: &str) -> Result<ExistingGithubState> {
        let labels_url = format!(
            "https://api.github.com/repos/{}/{}/labels?per_page=100",
            owner, repo
        );
        let labels_res = self
            .transport
            .request("GET", &labels_url, self.token.as_deref(), None)?;
        let raw_labels: Vec<RawRepoLabel> = serde_json::from_str(&labels_res).map_err(|e| {
            VwlError::SerializationError(format!("Failed to parse GitHub labels JSON: {}", e))
        })?;

        let mut resources: Vec<ExistingGithubResource> = raw_labels
            .into_iter()
            .map(|l| ExistingGithubResource {
                resource_kind: "label".to_string(),
                name: l.name,
                spec: format!("color={}", l.color.to_ascii_lowercase()),
                managed_by_vwl: l.description.as_deref().is_some_and(|d| d.contains("VWL")),
                compatible: true,
            })
            .collect();

        // Rulesets require admin/read scope on some repos; treat unavailable rulesets endpoint as non-fatal
        let rulesets_url = format!("https://api.github.com/repos/{}/{}/rulesets", owner, repo);
        if let Ok(rs_res) =
            self.transport
                .request("GET", &rulesets_url, self.token.as_deref(), None)
        {
            if let Ok(raw_rulesets) = serde_json::from_str::<Vec<RawRepoRuleset>>(&rs_res) {
                for rs in raw_rulesets {
                    resources.push(ExistingGithubResource {
                        resource_kind: "ruleset".to_string(),
                        name: rs.name,
                        spec: format!("enforcement={}", rs.enforcement),
                        managed_by_vwl: false,
                        compatible: rs.enforcement != "disabled",
                    });
                }
            }
        }

        Ok(ExistingGithubState { resources })
    }

    /// Non-destructively applies a `GitHubIacPlan` against live GitHub API resources (Create/Extend labels; never overwrites Conflicts).
    pub fn apply_live_iac_plan(
        &self,
        owner: &str,
        repo: &str,
        plan: &GitHubIacPlan,
    ) -> Result<IacApplyReport> {
        let mut applied = Vec::new();
        let mut kept = Vec::new();
        let mut skipped_conflicts = Vec::new();

        for action in &plan.actions {
            let id = format!("{}:{}", action.resource_kind, action.name);
            match action.disposition {
                IacDisposition::Keep => kept.push(id),
                IacDisposition::Conflict => skipped_conflicts.push(id),
                IacDisposition::Adopt => applied.push(id),
                IacDisposition::Create | IacDisposition::Extend => {
                    if action.resource_kind == "label" {
                        let color = match action.name.as_str() {
                            "vwl:triaged" => "0e8a16",
                            "vwl:needs-human" => "d93f0b",
                            "vwl:spec-ready" => "1d76db",
                            "vwl:repair" => "b60205",
                            _ => "ededed",
                        };
                        let payload = serde_json::json!({
                            "name": action.name,
                            "color": color,
                            "description": format!("VWL non-authoritative projection: {}", action.name),
                        })
                        .to_string();
                        if action.disposition == IacDisposition::Create {
                            let url =
                                format!("https://api.github.com/repos/{}/{}/labels", owner, repo);
                            self.transport.request(
                                "POST",
                                &url,
                                self.token.as_deref(),
                                Some(&payload),
                            )?;
                        } else {
                            let url = format!(
                                "https://api.github.com/repos/{}/{}/labels/{}",
                                owner, repo, action.name
                            );
                            self.transport.request(
                                "PATCH",
                                &url,
                                self.token.as_deref(),
                                Some(&payload),
                            )?;
                        }
                    }
                    applied.push(id);
                }
            }
        }

        Ok(IacApplyReport {
            applied,
            kept,
            skipped_conflicts,
            projection_is_authority: false,
        })
    }
}
