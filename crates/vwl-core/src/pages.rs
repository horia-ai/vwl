use crate::canonicalizer::CanonicalizerStore;
use crate::error::{Result, VwlError};
use crate::escalation::{EscalationStatus, EscalationStore};
use crate::observability::{
    CustomerCapability, CustomerLedgerProjection, CustomerPrincipal, CustomerRole, ExecutionView,
    LedgerProjector, LedgerTarget, WorkUnitView,
};
use crate::readiness::{GitHubPrincipal, ProjectBindings};
use crate::regression::RegressionAttributionProof;
use crate::taxonomy::NodeRegistryStore;
use crate::telemetry::{TelemetryMetricsSummary, TelemetryProjector, ASSOCIATION_DISCLAIMER};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const VWL_PAGES_TEMPLATE_VERSION: &str = "vwl-pages-m0-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubLoginSession {
    pub github_user_id: u64,
    pub login: String,
    pub github_role: String,
    pub customer_role: CustomerRole,
    pub capabilities: Vec<CustomerCapability>,
    pub token_present: bool,
    pub logged_in_at: u64,
}

impl GithubLoginSession {
    pub fn session_path(repo_root: &Path) -> PathBuf {
        repo_root.join(".vwl").join("session.yaml")
    }

    pub fn load(repo_root: &Path) -> Result<Option<Self>> {
        let p = Self::session_path(repo_root);
        if !p.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(p)?;
        let session: Self =
            serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        Ok(Some(session))
    }

    pub fn to_customer_principal(&self) -> CustomerPrincipal {
        CustomerPrincipal {
            actor_id: self.login.clone(),
            role: self.customer_role,
            assigned_node_ids: Vec::new(),
        }
    }
}

/// Resolves GitHub identity without persisting raw PAT tokens or granting implicit PDK custody (Sections 265, 286).
pub struct GithubAuthResolver;

impl GithubAuthResolver {
    pub fn login_with_principal(
        repo_root: &Path,
        principal: GitHubPrincipal,
        token_present: bool,
        now: u64,
    ) -> Result<GithubLoginSession> {
        let bindings = ProjectBindings::load(repo_root).ok();
        let is_bound_owner = bindings.as_ref().is_some_and(|b| {
            b.principal.login.eq_ignore_ascii_case(&principal.login)
                || (b.principal.github_user_id != 0
                    && b.principal.github_user_id == principal.github_user_id)
        });

        let customer_role = if is_bound_owner {
            if principal.role.eq_ignore_ascii_case("AUDITOR") {
                CustomerRole::ProjectAuditor
            } else {
                CustomerRole::ProjectAdmin
            }
        } else {
            // Section 275 #1/#10: GitHub membership alone never escalates to VWL ProjectAdmin without customer binding
            CustomerRole::VendorSupport
        };

        let cp = CustomerPrincipal {
            actor_id: principal.login.clone(),
            role: customer_role,
            assigned_node_ids: Vec::new(),
        };
        let session = GithubLoginSession {
            github_user_id: principal.github_user_id,
            login: principal.login,
            github_role: principal.role,
            customer_role,
            capabilities: cp.capabilities(),
            token_present,
            logged_in_at: now,
        };
        let path = GithubLoginSession::session_path(repo_root);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let yaml = serde_yaml::to_string(&session)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(session)
    }

    /// Resolves principal via `gh api user` (using existing keyring `gh auth` or env token) cleanly.
    pub fn resolve_from_gh_cli(repo_root: &Path, now: u64) -> Result<GithubLoginSession> {
        let out = std::process::Command::new("gh")
            .args(["api", "user", "--jq", ".login,.id"])
            .env_remove("GH_TOKEN")
            .current_dir(repo_root)
            .output()?;
        if !out.status.success() {
            return Err(VwlError::GitCommandFailed(format!(
                "GitHub CLI login not authenticated (`gh auth login`): {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut lines = stdout.lines().map(str::trim);
        let login = lines.next().unwrap_or("unknown").to_string();
        let uid = lines
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        Self::login_with_principal(
            repo_root,
            GitHubPrincipal {
                github_user_id: uid,
                login,
                role: "ADMIN".to_string(),
                recorded_at: now,
            },
            true,
            now,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PagesInstallOptions {
    pub docs_dir: String,
    pub namespace: String,
    pub with_workflow: bool,
    pub force: bool,
    pub now: u64,
}

impl Default for PagesInstallOptions {
    fn default() -> Self {
        Self {
            docs_dir: "docs".to_string(),
            namespace: "vwl".to_string(),
            with_workflow: false,
            force: false,
            now: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PagesManifest {
    pub template_version: String,
    pub docs_dir: String,
    pub namespace: String,
    pub generated_files: Vec<String>,
    pub projection_path: String,
    pub workflow_generated: bool,
    pub updated_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PagesConfig {
    pub docs_dir: String,
    pub namespace: String,
    pub projection_path: String,
    pub parity_digest: String,
    pub installed_at: u64,
}

impl PagesConfig {
    pub fn config_path(repo_root: &Path) -> PathBuf {
        repo_root.join(".vwl").join("pages_config.yaml")
    }

    pub fn load(repo_root: &Path) -> Result<Option<Self>> {
        let p = Self::config_path(repo_root);
        if !p.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(p)?;
        let cfg: Self =
            serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        Ok(Some(cfg))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PagesInstallResult {
    pub namespace: String,
    pub pages_dir: PathBuf,
    pub projection_path: PathBuf,
    pub parity_digest: String,
    pub workflow_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeSummary {
    pub node_id: String,
    pub alias: String,
    pub mode: String,
}

/// Canonical read-only Repo Pages projection shared verbatim with `vwl ledger` and `vwl why` (Section 266/309/320).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoPagesProjection {
    pub schema_epoch: u32,
    pub template_version: String,
    pub read_only: bool,
    pub authority_notice: String,
    pub telemetry_notice: String,
    pub repo_name: String,
    pub canonical_head: String,
    pub parity_digest: String,
    pub work_units: Vec<WorkUnitView>,
    pub executions: Vec<ExecutionView>,
    pub regressions: Vec<RegressionAttributionProof>,
    pub nodes: Vec<NodeSummary>,
    pub open_escalations: usize,
    pub canonical_links: usize,
    pub metrics: TelemetryMetricsSummary,
}

pub struct PagesInstaller;

impl PagesInstaller {
    pub fn build_projection(repo_root: &Path) -> Result<RepoPagesProjection> {
        let admin = CustomerPrincipal {
            actor_id: "pages-projection".to_string(),
            role: CustomerRole::ProjectAdmin,
            assigned_node_ids: Vec::new(),
        };
        let proj: CustomerLedgerProjection =
            LedgerProjector::project(repo_root, &admin, &LedgerTarget::Overview)?;
        let metrics = TelemetryProjector::project(repo_root)?;
        let nodes = NodeRegistryStore::new(repo_root)
            .list_nodes()?
            .into_iter()
            .map(|n| NodeSummary {
                node_id: n.node_id,
                alias: n.alias,
                mode: format!("{:?}", n.mode),
            })
            .collect();
        let open_escalations = EscalationStore::new(repo_root)
            .list_escalations()?
            .into_iter()
            .filter(|e| e.status == EscalationStatus::Waiting)
            .count();
        let canonical_links = CanonicalizerStore::new(repo_root)
            .list_causal_links()?
            .len();

        Ok(RepoPagesProjection {
            schema_epoch: 1,
            template_version: VWL_PAGES_TEMPLATE_VERSION.to_string(),
            read_only: true,
            authority_notice: "Pages is demonstrably non-authoritative: static UI cannot mutate VWL work/decisions directly.".to_string(),
            telemetry_notice: ASSOCIATION_DISCLAIMER.to_string(),
            repo_name: proj.repo_name,
            canonical_head: proj.canonical_head,
            parity_digest: proj.parity_digest,
            work_units: proj.work_units,
            executions: proj.executions,
            regressions: proj.regressions,
            nodes,
            open_escalations,
            canonical_links,
            metrics,
        })
    }

    pub fn install(repo_root: &Path, opts: &PagesInstallOptions) -> Result<PagesInstallResult> {
        let clean_ns = opts.namespace.trim().trim_matches('/');
        if clean_ns.is_empty() || clean_ns.contains("..") {
            return Err(VwlError::InvalidTask(format!(
                "Invalid Pages namespace '{}'",
                opts.namespace
            )));
        }
        let target_dir = repo_root.join(&opts.docs_dir).join(clean_ns);
        let manifest_path = target_dir.join(".vwl-pages-manifest.yaml");

        // Preserve any customer-occupied directory unless owned by VWL manifest or explicitly forced
        if target_dir.exists() && !manifest_path.exists() && !opts.force {
            let has_entries = fs::read_dir(&target_dir)?.next().is_some();
            if has_entries {
                return Err(VwlError::VerificationFailed(format!(
                    "PAGES_NAMESPACE_OCCUPIED: '{}' already holds non-VWL customer Pages content; pick another --namespace",
                    target_dir.display()
                )));
            }
        }

        let data_dir = target_dir.join("data");
        fs::create_dir_all(&data_dir)?;

        let projection = Self::build_projection(repo_root)?;
        let projection_path = data_dir.join("projection.json");
        let proj_json = serde_json::to_string_pretty(&projection)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(&projection_path, proj_json)?;

        let index_path = target_dir.join("index.html");
        fs::write(&index_path, Self::render_dashboard_html(&projection))?;

        let workflow_path = if opts.with_workflow {
            let wf_dir = repo_root.join(".github").join("workflows");
            fs::create_dir_all(&wf_dir)?;
            let wf = wf_dir.join("vwl-pages.yml");
            fs::write(&wf, Self::render_pages_workflow(&opts.docs_dir))?;
            Some(wf)
        } else {
            None
        };

        let rel_proj = format!("{}/{}/data/projection.json", opts.docs_dir, clean_ns);
        let manifest = PagesManifest {
            template_version: VWL_PAGES_TEMPLATE_VERSION.to_string(),
            docs_dir: opts.docs_dir.clone(),
            namespace: clean_ns.to_string(),
            generated_files: vec![
                format!("{}/{}/index.html", opts.docs_dir, clean_ns),
                rel_proj.clone(),
            ],
            projection_path: rel_proj.clone(),
            workflow_generated: opts.with_workflow,
            updated_at: opts.now,
        };
        fs::write(
            &manifest_path,
            serde_yaml::to_string(&manifest)
                .map_err(|e| VwlError::SerializationError(e.to_string()))?,
        )?;

        let cfg = PagesConfig {
            docs_dir: opts.docs_dir.clone(),
            namespace: clean_ns.to_string(),
            projection_path: rel_proj,
            parity_digest: projection.parity_digest.clone(),
            installed_at: opts.now,
        };
        let cfg_path = PagesConfig::config_path(repo_root);
        if let Some(parent) = cfg_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(
            cfg_path,
            serde_yaml::to_string(&cfg).map_err(|e| VwlError::SerializationError(e.to_string()))?,
        )?;

        Ok(PagesInstallResult {
            namespace: clean_ns.to_string(),
            pages_dir: target_dir,
            projection_path,
            parity_digest: projection.parity_digest,
            workflow_path,
        })
    }

    pub fn sync_projection(repo_root: &Path) -> Result<Option<PagesConfig>> {
        let Some(mut cfg) = PagesConfig::load(repo_root)? else {
            return Ok(None);
        };
        let proj = Self::build_projection(repo_root)?;
        let out_path = repo_root.join(&cfg.projection_path);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(
            out_path,
            serde_json::to_string_pretty(&proj)
                .map_err(|e| VwlError::SerializationError(e.to_string()))?,
        )?;
        cfg.parity_digest = proj.parity_digest;
        fs::write(
            PagesConfig::config_path(repo_root),
            serde_yaml::to_string(&cfg).map_err(|e| VwlError::SerializationError(e.to_string()))?,
        )?;
        Ok(Some(cfg))
    }

    fn render_dashboard_html(proj: &RepoPagesProjection) -> String {
        format!(
            r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>VWL Repo Projection — Read-Only Evidence Dashboard</title>
  <style>
    body {{ font-family: system-ui, -apple-system, sans-serif; margin: 2rem auto; max-width: 980px; background: #0d1117; color: #e6edf3; padding: 0 1rem; }}
    .banner {{ background: #161b22; border: 1px solid #30363d; border-radius: 8px; padding: 1rem; margin-bottom: 1.5rem; }}
    .badge {{ display: inline-block; padding: 0.2rem 0.6rem; border-radius: 999px; font-size: 0.8rem; background: #1f6feb; color: #fff; }}
    .grid {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 1rem; margin: 1rem 0; }}
    .card {{ background: #161b22; border: 1px solid #30363d; border-radius: 8px; padding: 1rem; }}
    table {{ width: 100%; border-collapse: collapse; margin-top: 1rem; }}
    th, td {{ text-align: left; padding: 0.6rem; border-bottom: 1px solid #30363d; font-size: 0.9rem; }}
    code {{ background: #21262d; padding: 0.1rem 0.35rem; border-radius: 4px; }}
  </style>
</head>
<body>
  <div class="banner">
    <span class="badge">READ-ONLY PROJECTION ({version})</span>
    <h1>Virtual Work Ledger — Repository Dashboard</h1>
    <p><strong>Authority Notice:</strong> {authority}</p>
    <p><strong>Canonical Head:</strong> <code id="head">{head}</code> | <strong>Parity Digest:</strong> <code id="parity">{parity}</code></p>
    <p><strong>Metrics Notice:</strong> {telem} (unavailable provider cost reported as <code>UNKNOWN</code>).</p>
  </div>
  <div class="grid" id="summary"></div>
  <h2>WorkUnits &amp; Decisions (/ledger &amp; /why Parity)</h2>
  <table>
    <thead><tr><th>WorkUnit</th><th>Objective</th><th>Candidate</th><th>Decision</th><th>Proofs (Pass/Fail)</th></tr></thead>
    <tbody id="wu-rows"></tbody>
  </table>
  <h2>Regressions &amp; Telemetry (/metrics)</h2>
  <pre id="metrics"></pre>
  <script>
    fetch('./data/projection.json').then(r => r.json()).then(data => {{
      const s = document.getElementById('summary');
      s.innerHTML = [
        ['WorkUnits', data.work_units.length],
        ['Executions', data.executions.length],
        ['Nodes', data.nodes.length],
        ['Regressions', data.regressions.length],
        ['Recipes (/metrics)', data.metrics.recipe_count],
        ['Capability Uses', data.metrics.capability_use_count]
      ].map(([k, v]) => `<div class="card"><div>${{k}}</div><h2>${{v}}</h2></div>`).join('');
      const tb = document.getElementById('wu-rows');
      tb.innerHTML = data.work_units.map(w => `<tr><td><code>${{w.work_unit_id}}</code></td><td>${{w.objective}}</td><td><code>${{(w.candidate_commit||'').slice(0,8)}}</code></td><td>${{w.decision_outcome}}</td><td>${{w.passing_proofs}} / ${{w.failing_proofs}}</td></tr>`).join('');
      document.getElementById('metrics').textContent = JSON.stringify({{metrics: data.metrics, regressions: data.regressions}}, null, 2);
    }});
  </script>
</body>
</html>
"#,
            version = proj.template_version,
            authority = proj.authority_notice,
            head = proj.canonical_head,
            parity = proj.parity_digest,
            telem = proj.telemetry_notice
        )
    }

    fn render_pages_workflow(docs_dir: &str) -> String {
        format!(
            r#"name: Deploy VWL Repo Pages (Read-Only Projection)

on:
  push:
    branches: ["main"]
    paths: ["{docs}/**"]

permissions:
  contents: read
  pages: write
  id-token: write

jobs:
  deploy:
    environment:
      name: github-pages
      url: ${{{{ steps.deployment.outputs.page_url }}}}
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/configure-pages@v5
      - uses: actions/upload-pages-artifact@v3
        with:
          path: '{docs}'
      - id: deployment
        uses: actions/deploy-pages@v4
"#,
            docs = docs_dir
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeRequest {
    pub method: String,
    pub path: String,
    pub origin: String,
    pub bridge_nonce: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeResponse {
    pub status_code: u16,
    pub body_json: String,
}

/// Strictly read-only localhost prototype bridge (Section 265.2 / 274 / 275 #6).
/// Browser renders; local VWL enforces Origin + CSRF nonce + CustomerPrincipal capability checks and decrypts locally.
pub struct PagesBridge;

impl PagesBridge {
    fn is_allowed_origin(origin: &str) -> bool {
        let lower = origin.trim().to_ascii_lowercase();
        lower.starts_with("http://127.0.0.1")
            || lower.starts_with("http://localhost")
            || lower.ends_with(".github.io")
    }

    pub fn handle_request(
        repo_root: &Path,
        expected_nonce: &str,
        principal: &CustomerPrincipal,
        req: &BridgeRequest,
    ) -> Result<BridgeResponse> {
        if !req.method.eq_ignore_ascii_case("GET") {
            return Ok(BridgeResponse {
                status_code: 405,
                body_json: serde_json::json!({
                    "error": "PAGES_CANNOT_MUTATE_CANONICAL_AUTHORITY",
                    "detail": format!("Method '{}' rejected: VWL Pages bridge is strictly read-only", req.method)
                })
                .to_string(),
            });
        }

        if !Self::is_allowed_origin(&req.origin) || req.bridge_nonce != expected_nonce {
            return Ok(BridgeResponse {
                status_code: 403,
                body_json: serde_json::json!({
                    "error": "BRIDGE_CSRF_OR_ORIGIN_DENIED",
                    "detail": "Origin or ephemeral bridge nonce validation failed"
                })
                .to_string(),
            });
        }

        let path = req.path.trim();
        let target = if path == "/api/projection" || path == "/api/ledger" {
            Some(LedgerTarget::Overview)
        } else if let Some(rest) = path.strip_prefix("/api/ledger/") {
            Some(LedgerTarget::WorkUnit(rest.to_string()))
        } else if let Some(sha) = path.strip_prefix("/api/why/") {
            Some(LedgerTarget::Commit(sha.to_string()))
        } else if path == "/api/audit" {
            Some(LedgerTarget::Audit)
        } else if path == "/api/metrics" {
            if !principal.has_capability(CustomerCapability::ProjectLedgerRead) {
                return Ok(BridgeResponse {
                    status_code: 403,
                    body_json: serde_json::json!({"error": "AUTHORIZATION_DENIED"}).to_string(),
                });
            }
            let summary = TelemetryProjector::project(repo_root)?;
            return Ok(BridgeResponse {
                status_code: 200,
                body_json: serde_json::to_string_pretty(&summary)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?,
            });
        } else {
            None
        };

        let Some(target) = target else {
            return Ok(BridgeResponse {
                status_code: 403,
                body_json: serde_json::json!({
                    "error": "PAGES_CANNOT_MUTATE_CANONICAL_AUTHORITY",
                    "detail": format!("Unsupported or non-read endpoint '{}'", path)
                })
                .to_string(),
            });
        };

        match LedgerProjector::project(repo_root, principal, &target) {
            Ok(proj) => Ok(BridgeResponse {
                status_code: 200,
                body_json: serde_json::to_string_pretty(&proj)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?,
            }),
            Err(e) => Ok(BridgeResponse {
                status_code: 403,
                body_json: serde_json::json!({
                    "error": "AUTHORIZATION_DENIED",
                    "detail": e.to_string()
                })
                .to_string(),
            }),
        }
    }
}
