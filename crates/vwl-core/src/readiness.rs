use crate::canonicalizer::GitPublicationPolicy;
use crate::claim_lease::ClaimLeaseStore;
use crate::context_builder::PdkSession;
use crate::error::{Result, VwlError};
use crate::escalation::EscalationStore;
use crate::factory::GatesManifest;
use crate::git::GitInspector;
use crate::host_provenance::HostProvenance;
use crate::protocol_profile::{NodeProtocolCapabilities, ProtocolProfile};
use crate::provenance::HarnessCapabilityMatrix;
use crate::queues::{QueueKind, TypedQueueStore};
use crate::role_plan::RolePlan;
use crate::runtime_crypto::{EncryptionKeypair, KeyDomain, KeyEnvelope, ProjectDataKey};
use crate::runtime_ledger::{RuntimeLedgerStore, SegmentEventInput};
use crate::taxonomy::{Mode, NodeRegistryStore, ValidatorRole};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

/// Canonical human principal identifier bridging GitHub identity and VWL authority (v6.3 Section 276).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubPrincipal {
    pub github_user_id: u64,
    pub login: String,
    pub role: String,
    pub recorded_at: u64,
}

/// Scope-aware authority capability enum (v6.3 Section 276).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CapabilityScope {
    OrgAdmin,
    RepoConfigure,
    ProjectWork,
    CanonicalPublish,
    HumanPromote,
    EconomicSettlement,
}

/// Execution autonomy mode explicitly decoupled from cryptographic Node eligibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AutonomyMode {
    Manual,
    Assisted,
    Autonomous,
}

/// Auditable confirmation record required for security-sensitive administrative actions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityConfirmation {
    pub action: String,
    pub confirmed_by: GitHubPrincipal,
    pub confirmed_at: u64,
}

/// Prepared non-funding economic topology created during `/init` (Wiki Section 209.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EconomicProfile {
    pub org_treasury_mode: String,
    pub repo_allocation_mode: String,
    pub project_allocation_mode: String,
    pub funds_moved: u64,
}

impl Default for EconomicProfile {
    fn default() -> Self {
        Self {
            org_treasury_mode: "org_prepared_unfunded".to_string(),
            repo_allocation_mode: "accounting_allocation".to_string(),
            project_allocation_mode: "accounting_allocation".to_string(),
            funds_moved: 0,
        }
    }
}

/// Hierarchical Org -> Repo -> Project bindings and v6.3 governance schema saved at `.vwl/bindings.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectBindings {
    pub org_id: String,
    pub repo_id: String,
    pub project_id: String,
    pub principal: GitHubPrincipal,
    pub autonomy_mode: AutonomyMode,
    pub node_eligible: bool,
    pub capability_scopes: Vec<CapabilityScope>,
    pub economic_profile: EconomicProfile,
    /// Strict v6.3 invariant: GitHub projections/labels are NEVER VWL ledger authority.
    pub github_projection_is_authority: bool,
}

impl ProjectBindings {
    pub fn path(repo_root: &Path) -> PathBuf {
        repo_root.join(".vwl").join("bindings.yaml")
    }

    pub fn load(repo_root: &Path) -> Result<Self> {
        let p = Self::path(repo_root);
        let raw = fs::read_to_string(p)?;
        serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))
    }

    pub fn save(&self, repo_root: &Path) -> Result<()> {
        let p = Self::path(repo_root);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let yaml =
            serde_yaml::to_string(self).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(p, yaml)?;
        Ok(())
    }
}

/// Non-destructive GitHub IaC classification per Wiki Section 208.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IacDisposition {
    Keep,
    Adopt,
    Extend,
    Conflict,
    Create,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IacAction {
    pub resource_kind: String,
    pub name: String,
    pub disposition: IacDisposition,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubIacPlan {
    pub org_id: String,
    pub repo_id: String,
    pub actions: Vec<IacAction>,
}

impl GitHubIacPlan {
    pub fn path(repo_root: &Path) -> PathBuf {
        repo_root.join(".vwl").join("github_iac_plan.yaml")
    }

    pub fn save(&self, repo_root: &Path) -> Result<()> {
        let p = Self::path(repo_root);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let yaml =
            serde_yaml::to_string(self).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(p, yaml)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitOptions {
    pub org_name: Option<String>,
    pub repo_name: Option<String>,
    pub principal: GitHubPrincipal,
    pub autonomy_mode: AutonomyMode,
    pub force: bool,
    pub install_hooks: bool,
    pub now: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitResult {
    pub bindings: ProjectBindings,
    pub iac_plan: GitHubIacPlan,
    pub gates_count: usize,
    pub nodes_count: usize,
}

/// Idempotent Discover -> Plan -> Apply `/init` pipeline.
pub struct InitPipeline;

impl InitPipeline {
    fn infer_repo_name(repo_root: &Path) -> String {
        repo_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("vwl-repo")
            .to_string()
    }

    pub fn run(repo_root: &Path, opts: &InitOptions) -> Result<InitResult> {
        let vwl_dir = repo_root.join(".vwl");
        fs::create_dir_all(&vwl_dir)?;

        // Phase 1: Discover stack, gates, and repo names
        let manifest = if vwl_dir.join("gates.yaml").exists() && !opts.force {
            GatesManifest::load_or_detect(repo_root)?
        } else {
            let m = GatesManifest::detect(repo_root);
            m.save(repo_root)?;
            m
        };

        let project_yaml = vwl_dir.join("project.yaml");
        if !project_yaml.exists() {
            let content = format!(
                "name: \"{}\"\nrepository: \"\"\ndescription: \"VWL Decentralized Project\"\ntopics: [\"vwl-project\"]\nroles: []\n",
                manifest.project
            );
            fs::write(project_yaml, content)?;
        }

        if opts.install_hooks {
            let _ = GitInspector::install_precommit_hook(repo_root);
        }

        let profile = ProtocolProfile::load_or_create(repo_root)?;
        let git_policy = GitPublicationPolicy::load_or_default(repo_root)?;
        if !GitPublicationPolicy::policy_path(repo_root).exists() {
            git_policy.save(repo_root)?;
        }
        // Seed canonical_line branch (e.g. agent-main) at HEAD if HEAD exists and branch is missing
        if let Ok(head_out) = std::process::Command::new("git")
            .args(["rev-parse", "--verify", "HEAD"])
            .current_dir(repo_root)
            .output()
        {
            if head_out.status.success() {
                let canonical_ref = format!("refs/heads/{}", git_policy.canonical_line);
                let exists = std::process::Command::new("git")
                    .args(["rev-parse", "--verify", &canonical_ref])
                    .current_dir(repo_root)
                    .output()
                    .is_ok_and(|o| o.status.success());
                if !exists {
                    let _ = std::process::Command::new("git")
                        .args(["branch", &git_policy.canonical_line, "HEAD"])
                        .current_dir(repo_root)
                        .output();
                }
            }
        }

        let org_slug = opts
            .org_name
            .clone()
            .unwrap_or_else(|| "local-org".to_string());
        let repo_slug = opts
            .repo_name
            .clone()
            .unwrap_or_else(|| Self::infer_repo_name(repo_root));

        let bindings = if ProjectBindings::path(repo_root).exists() {
            ProjectBindings::load(repo_root)?
        } else {
            let mut hasher = Sha256::new();
            hasher.update(org_slug.as_bytes());
            hasher.update(b"/");
            hasher.update(repo_slug.as_bytes());
            let proj_digest = hex::encode(hasher.finalize());
            let b = ProjectBindings {
                org_id: format!("org:{}", org_slug),
                repo_id: format!("repo:{}/{}", org_slug, repo_slug),
                project_id: format!("proj:{}", &proj_digest[..12]),
                principal: opts.principal.clone(),
                autonomy_mode: opts.autonomy_mode,
                node_eligible: true,
                capability_scopes: vec![
                    CapabilityScope::OrgAdmin,
                    CapabilityScope::RepoConfigure,
                    CapabilityScope::ProjectWork,
                    CapabilityScope::CanonicalPublish,
                    CapabilityScope::HumanPromote,
                ],
                economic_profile: EconomicProfile::default(),
                github_projection_is_authority: false,
            };
            b.save(repo_root)?;
            b
        };

        // Phase 2: Ensure Org recovery encryption key & bootstrap nodes exist
        let recovery_key_path = vwl_dir.join("org").join("recovery_encryption.key");
        let recovery_kp = if recovery_key_path.exists() {
            EncryptionKeypair::load_from_path(&recovery_key_path)?
        } else {
            let kp = EncryptionKeypair::generate(KeyDomain::OrgRecovery);
            kp.save_to_path(&recovery_key_path)?;
            kp
        };

        let registry = NodeRegistryStore::new(repo_root);
        if registry.list_nodes()?.is_empty() {
            let host = HostProvenance::detect();
            registry.register_node(
                "N101",
                Mode::Developer,
                Vec::new(),
                "Bootstrap Developer",
                Some(host.host_id.clone()),
                opts.now,
            )?;
            registry.register_node(
                "N201",
                Mode::Validator,
                ValidatorRole::all(),
                "Bootstrap Validator",
                Some(host.host_id),
                opts.now,
            )?;
        }
        let nodes = registry.list_nodes()?;

        // Phase 3: Prepare PDK strictly in memory + Org recovery envelope + Node envelopes + checkpoint
        let existing_envs = KeyEnvelope::load_for_project(repo_root, &bindings.project_id)?;
        let pdk = if let Some(rec_env) = existing_envs
            .iter()
            .find(|e| e.recipient_domain == KeyDomain::OrgRecovery)
        {
            rec_env.unwrap_pdk(&recovery_kp)?
        } else {
            let new_pdk = ProjectDataKey::generate(&bindings.project_id, 1);
            let rec_env = KeyEnvelope::wrap_pdk(
                &new_pdk,
                &bindings.org_id,
                KeyDomain::OrgRecovery,
                &recovery_kp.public_key_hex(),
            )?;
            rec_env.save_to_ledger(repo_root)?;
            for node in &nodes {
                let node_env = KeyEnvelope::wrap_pdk(
                    &new_pdk,
                    &node.node_id,
                    KeyDomain::NodeEncryption,
                    &node.encryption_public_key,
                )?;
                node_env.save_to_ledger(repo_root)?;
            }
            new_pdk
        };

        let rt_store =
            RuntimeLedgerStore::new(repo_root, &bindings.project_id, profile.compute_digest())?;
        if rt_store.verify_and_read_all(&pdk, None)?.is_empty() {
            let genesis_payload = serde_json::to_vec(&bindings)
                .map_err(|e| VwlError::SerializationError(e.to_string()))?;
            let _ = rt_store.append_segment(
                &pdk,
                None,
                SegmentEventInput {
                    slot_id: "genesis".to_string(),
                    claim_fence: 0,
                    writer_node: bindings.org_id.clone(),
                    execution_id: format!("EX-INIT-{}", opts.now),
                    checkpoint_ref: None,
                    plaintext_bytes: genesis_payload.clone(),
                    compress_threshold: 256,
                },
            )?;
            let _ = rt_store.write_checkpoint(&pdk, 1, genesis_payload)?;
        }

        // Phase 4: Ensure TypedQueues & ClaimLease storage + non-destructive GitHub IaC plan exist
        let queues = TypedQueueStore::new(repo_root);
        let _ = queues.list_queue(QueueKind::TriageQueue)?;
        let leases = ClaimLeaseStore::new(repo_root);
        let _ = leases.list_leases()?;
        let _ = EscalationStore::new(repo_root).list_escalations()?;

        let iac_plan = GitHubIacPlan {
            org_id: bindings.org_id.clone(),
            repo_id: bindings.repo_id.clone(),
            actions: vec![
                IacAction {
                    resource_kind: "label".to_string(),
                    name: "vwl:needs-human".to_string(),
                    disposition: IacDisposition::Create,
                    description: "Projection label for WAITING HumanEscalations".to_string(),
                },
                IacAction {
                    resource_kind: "branch_protection".to_string(),
                    name: git_policy.base_line.clone(),
                    disposition: IacDisposition::Keep,
                    description: "Keep main protected; canonicalize linearly on agent-main"
                        .to_string(),
                },
                IacAction {
                    resource_kind: "required_check".to_string(),
                    name: "vwl-verify".to_string(),
                    disposition: IacDisposition::Extend,
                    description: "Require deterministic VWL verifier check before promotion"
                        .to_string(),
                },
            ],
        };
        if !GitHubIacPlan::path(repo_root).exists() {
            iac_plan.save(repo_root)?;
        }

        let _ = crate::kit::Kit::install(repo_root, false)?;

        // Phase 5: Wire Antigravity IDE hooks (.agents/hooks.json) & skills (.agents/skills/) cleanly
        let agents_dir = repo_root.join(".agents");
        let hooks_path = agents_dir.join("hooks.json");
        if !hooks_path.exists() {
            fs::create_dir_all(&agents_dir)?;
            let hooks_json = r#"{
  "vwl-readiness-check": {
    "SessionStart": [
      {
        "type": "command",
        "command": "cd .. && command -v vwl >/dev/null 2>&1 && vwl doctor || echo 'VWL: run cargo install --path crates/vwl-cli --force && vwl init'",
        "timeout": 15
      }
    ]
  }
}
"#;
            fs::write(hooks_path, hooks_json)?;
        }
        let _ = crate::skills::install_all_skills(repo_root, "antigravity");

        Ok(InitResult {
            bindings,
            iac_plan,
            gates_count: manifest.gates.len(),
            nodes_count: nodes.len(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadinessPredicate {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DoctorStatus {
    ReadyForGovernedWork,
    NotReady,
}

impl DoctorStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadyForGovernedWork => "READY_FOR_GOVERNED_WORK",
            Self::NotReady => "NOT_READY",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    pub status: DoctorStatus,
    pub predicates: Vec<ReadinessPredicate>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub findings: Vec<crate::kit::DoctorFinding>,
}

/// 12-predicate operational readiness diagnostic engine (`/doctor` / Wiki Section 225.1).
pub struct DoctorEngine;

impl DoctorEngine {
    /// Checks GitHub token scopes for over-privileged grants (e.g. `admin:org`, `delete_repo`).
    pub fn evaluate_token_scopes(scopes: &[String]) -> Vec<String> {
        const OVERPRIVILEGED_SCOPES: &[&str] = &[
            "admin:org",
            "delete_repo",
            "admin:enterprise",
            "write:org",
            "admin:public_key",
        ];
        scopes
            .iter()
            .filter_map(|s| {
                let norm = s.trim().to_ascii_lowercase();
                if OVERPRIVILEGED_SCOPES.iter().any(|bad| norm == *bad) {
                    Some(format!(
                        "TOKEN_SCOPE_WARNING: Over-privileged GitHub token scope '{}' detected (prefer least-privilege 'repo'/'read:org')",
                        s.trim()
                    ))
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn check(repo_root: &Path, now: u64) -> Result<DoctorReport> {
        let mut predicates = Vec::with_capacity(12);
        let mut warnings = Vec::new();
        let vwl_dir = repo_root.join(".vwl");

        // 1. Identity/ProtocolProfile
        let profile_res = ProtocolProfile::load(repo_root);
        let (p1_ok, p1_detail, profile_digest) = match profile_res {
            Ok(ref p) => {
                let compat = p.check_compatibility(&NodeProtocolCapabilities::current_binary());
                (
                    compat == crate::protocol_profile::CompatibilityVerdict::Compatible,
                    format!("epoch={}, compat={}", p.protocol_epoch, compat.label()),
                    Some(p.compute_digest()),
                )
            }
            Err(e) => (false, format!("ProtocolProfile error: {}", e), None),
        };
        predicates.push(ReadinessPredicate {
            name: "Identity/ProtocolProfile".to_string(),
            passed: p1_ok,
            detail: p1_detail,
        });

        let bindings_res = ProjectBindings::load(repo_root);
        let project_id = bindings_res
            .as_ref()
            .map(|b| b.project_id.clone())
            .unwrap_or_default();

        // 2. CryptoSuite/PDK
        let plaintext_pdk_exists = vwl_dir.join("pdk.key").exists();
        let envelopes = if project_id.is_empty() {
            Vec::new()
        } else {
            KeyEnvelope::load_for_project(repo_root, &project_id).unwrap_or_default()
        };
        let p2_ok = !plaintext_pdk_exists && !envelopes.is_empty();
        predicates.push(ReadinessPredicate {
            name: "CryptoSuite/PDK".to_string(),
            passed: p2_ok,
            detail: format!(
                "envelopes={}, plaintext_leak={}",
                envelopes.len(),
                plaintext_pdk_exists
            ),
        });

        // 3. Recovery
        let rec_path = vwl_dir.join("org").join("recovery_encryption.key");
        let rec_env = envelopes
            .iter()
            .find(|e| e.recipient_domain == KeyDomain::OrgRecovery);
        let mut recovered_pdk: Option<ProjectDataKey> = None;
        let (p3_ok, p3_detail) = match (EncryptionKeypair::load_from_path(&rec_path), rec_env) {
            (Ok(kp), Some(env)) => match PdkSession::unwrap_from_envelope(env, &kp, 1, None) {
                Ok(sess) => match env.unwrap_pdk(&kp) {
                    Ok(raw) => {
                        let _ = sess.is_active();
                        recovered_pdk = Some(raw);
                        (true, "OrgRecovery envelope unwraps cleanly".to_string())
                    }
                    Err(e) => (false, format!("OrgRecovery unwrap failed: {}", e)),
                },
                Err(e) => (false, format!("OrgRecovery session failed: {}", e)),
            },
            _ => (false, "Missing Org recovery key or envelope".to_string()),
        };
        predicates.push(ReadinessPredicate {
            name: "Recovery".to_string(),
            passed: p3_ok,
            detail: p3_detail,
        });

        // 4. Ledger authentication & 5. Checkpoint/replay
        let (p4_ok, p4_detail, p5_ok, p5_detail) = match (&recovered_pdk, profile_digest) {
            (Some(pdk), Some(digest)) => {
                match RuntimeLedgerStore::new(repo_root, &project_id, digest) {
                    Ok(rt) => {
                        let auth_ok = match rt.verify_and_read_all(pdk, None) {
                            Ok(segs) => (true, format!("segments={}", segs.len())),
                            Err(e) => (false, format!("Ledger verify error: {}", e)),
                        };
                        let ckpt_ok = match rt.recover_from_latest_checkpoint(pdk, None) {
                            Ok(rec) => (
                                rec.quarantined_files.is_empty(),
                                format!(
                                    "recovered_tail={}, quarantined={}",
                                    rec.tail_records.len(),
                                    rec.quarantined_files.len()
                                ),
                            ),
                            Err(e) => (false, format!("Checkpoint recovery failed: {}", e)),
                        };
                        (auth_ok.0, auth_ok.1, ckpt_ok.0, ckpt_ok.1)
                    }
                    Err(e) => (false, format!("{}", e), false, format!("{}", e)),
                }
            }
            _ => (
                false,
                "Cannot authenticate encrypted ledger without PDK/Profile".to_string(),
                false,
                "Cannot replay checkpoint without PDK/Profile".to_string(),
            ),
        };
        predicates.push(ReadinessPredicate {
            name: "Ledger authentication".to_string(),
            passed: p4_ok,
            detail: p4_detail,
        });
        predicates.push(ReadinessPredicate {
            name: "Checkpoint/replay".to_string(),
            passed: p5_ok,
            detail: p5_detail,
        });

        // 6. Queues/FSM
        let q_ok = TypedQueueStore::new(repo_root)
            .list_queue(QueueKind::TriageQueue)
            .is_ok();
        predicates.push(ReadinessPredicate {
            name: "Queues/FSM".to_string(),
            passed: q_ok,
            detail: "Segregated typed queues initialized".to_string(),
        });

        // 7. Claims/CAS/fencing
        let cas_ok = ClaimLeaseStore::new(repo_root).list_leases().is_ok()
            && GitPublicationPolicy::load_or_default(repo_root).is_ok();
        predicates.push(ReadinessPredicate {
            name: "Claims/CAS/fencing".to_string(),
            passed: cas_ok,
            detail: "Atomic ClaimLease CAS and Git policy healthy".to_string(),
        });

        // 8. Triage/Spec/Develop/Review
        let plans = RolePlan::base_plans();
        let gates = GatesManifest::load_or_detect(repo_root);
        let p8_ok = plans.len() == 8 && gates.is_ok();
        predicates.push(ReadinessPredicate {
            name: "Triage/Spec/Develop/Review".to_string(),
            passed: p8_ok,
            detail: format!("base_role_plans={}", plans.len()),
        });

        // 9. GitHub required checks & projection authority check
        let p9_ok = GitHubIacPlan::path(repo_root).exists()
            && bindings_res
                .as_ref()
                .is_ok_and(|b| !b.github_projection_is_authority);
        predicates.push(ReadinessPredicate {
            name: "GitHub required checks".to_string(),
            passed: p9_ok,
            detail: "IaC plan present and projection_is_authority=false".to_string(),
        });

        // 10. Human escalation
        let esc_ok = EscalationStore::new(repo_root).list_escalations().is_ok();
        predicates.push(ReadinessPredicate {
            name: "Human escalation".to_string(),
            passed: esc_ok,
            detail: "Escalation store & HUMAN_QUEUE healthy".to_string(),
        });

        // 11. Harness/provider
        let oc = HarnessCapabilityMatrix::for_harness("opencode");
        let gem = HarnessCapabilityMatrix::for_harness("gemini");
        predicates.push(ReadinessPredicate {
            name: "Harness/provider".to_string(),
            passed: !oc.harness.is_empty() && !gem.harness.is_empty(),
            detail: format!("adapters=[{}, {}]", oc.harness, gem.harness),
        });

        // 12. Node eligibility
        let registry = NodeRegistryStore::new(repo_root);
        let nodes = registry.list_nodes().unwrap_or_default();
        let valid_nodes = nodes.iter().filter(|n| n.verify().unwrap_or(false)).count();
        let node_ok = valid_nodes > 0 && bindings_res.is_ok_and(|b| b.node_eligible);
        predicates.push(ReadinessPredicate {
            name: "Node eligibility".to_string(),
            passed: node_ok,
            detail: format!("valid_nodes={}, checked_at={}", valid_nodes, now),
        });

        if vwl_dir.join("org").join("recovery_encryption.key").exists() {
            warnings.push(
                "CUSTODY_WARNING: Org recovery key '.vwl/org/recovery_encryption.key' stored locally in workspace (back up externally / KMS for production custody)".to_string(),
            );
        }
        if let Ok(raw_scopes) = std::env::var("VWL_GITHUB_TOKEN_SCOPES") {
            let scopes: Vec<String> = raw_scopes
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            warnings.extend(Self::evaluate_token_scopes(&scopes));
        }
        if ExistingGithubState::snapshot_path(repo_root).exists() {
            if let Ok(snap) = ExistingGithubState::load_or_default(repo_root) {
                if let Ok(drift) = GithubIacPlanner::detect_drift(repo_root, &snap) {
                    if !drift.is_empty() {
                        warnings.push(format!(
                            "PROJECTION_DRIFT_WARNING: {} GitHub projection resource(s) differ from .vwl/github_iac_plan.yaml (run `vwl github plan`)",
                            drift.len()
                        ));
                    }
                }
            }
        }
        if let Ok(Some(pages_cfg)) = crate::pages::PagesConfig::load(repo_root) {
            if let Ok(live) = crate::pages::PagesInstaller::build_projection(repo_root) {
                if live.parity_digest != pages_cfg.parity_digest {
                    warnings.push(format!(
                        "PAGES_PROJECTION_DRIFT: '{}/data/projection.json' differs from live ledger parity digest (run `vwl pages sync`)",
                        pages_cfg.namespace
                    ));
                }
            }
        }

        let all_passed = predicates.iter().all(|p| p.passed);
        let findings = crate::kit::doctor_findings(repo_root).unwrap_or_default();
        Ok(DoctorReport {
            status: if all_passed {
                DoctorStatus::ReadyForGovernedWork
            } else {
                DoctorStatus::NotReady
            },
            predicates,
            warnings,
            findings,
        })
    }
}

const DESIRED_GITHUB_RESOURCES: &[(&str, &str, &str)] = &[
    ("label", "vwl:triaged", "color=0e8a16"),
    ("label", "vwl:needs-human", "color=d93f0b"),
    ("label", "vwl:spec-ready", "color=1d76db"),
    ("label", "vwl:repair", "color=b60205"),
    (
        "project_field",
        "VWL Status",
        "options=READY,IMPLEMENTING,VALIDATING,CONFIRMED",
    ),
    (
        "ruleset",
        "VWL Verification Gates",
        "gates=precommit,independent",
    ),
];

/// Snapshot entry representing an existing GitHub repository resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistingGithubResource {
    pub resource_kind: String,
    pub name: String,
    pub spec: String,
    pub managed_by_vwl: bool,
    pub compatible: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistingGithubState {
    #[serde(default)]
    pub resources: Vec<ExistingGithubResource>,
}

impl ExistingGithubState {
    pub fn snapshot_path(repo_root: &Path) -> PathBuf {
        repo_root.join(".vwl").join("github_state_snapshot.yaml")
    }

    pub fn load_or_default(repo_root: &Path) -> Result<Self> {
        let p = Self::snapshot_path(repo_root);
        if !p.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(p)?;
        serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))
    }

    pub fn save(&self, repo_root: &Path) -> Result<()> {
        let p = Self::snapshot_path(repo_root);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let yaml =
            serde_yaml::to_string(self).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(p, yaml)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IacApplyReport {
    pub applied: Vec<String>,
    pub kept: Vec<String>,
    pub skipped_conflicts: Vec<String>,
    pub projection_is_authority: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IacDriftItem {
    pub resource_kind: String,
    pub name: String,
    pub disposition: IacDisposition,
    pub detail: String,
}

/// Non-destructive declarative GitHub IaC planner & applier (`vwl github plan` / `vwl github apply`).
pub struct GithubIacPlanner;

impl GithubIacPlanner {
    fn desired_spec_for(kind: &str, name: &str) -> Option<&'static str> {
        DESIRED_GITHUB_RESOURCES
            .iter()
            .find(|(k, n, _)| *k == kind && *n == name)
            .map(|(_, _, spec)| *spec)
    }

    pub fn plan(
        repo_root: &Path,
        org_id: &str,
        repo_id: &str,
        existing: &ExistingGithubState,
    ) -> Result<GitHubIacPlan> {
        let mut actions = Vec::with_capacity(DESIRED_GITHUB_RESOURCES.len());
        for (kind, name, desired_spec) in DESIRED_GITHUB_RESOURCES {
            let found = existing
                .resources
                .iter()
                .find(|r| r.resource_kind == *kind && r.name == *name);
            let (disposition, description) = match found {
                None => (
                    IacDisposition::Create,
                    format!("Create missing {} '{}' ({})", kind, name, desired_spec),
                ),
                Some(res) if !res.compatible => (
                    IacDisposition::Conflict,
                    format!(
                        "CONFLICT on {} '{}': existing spec '{}' is incompatible (manual resolution required; will not overwrite)",
                        kind, name, res.spec
                    ),
                ),
                Some(res) if res.spec == *desired_spec && res.managed_by_vwl => (
                    IacDisposition::Keep,
                    format!("Keep managed {} '{}' as-is", kind, name),
                ),
                Some(res) if res.spec == *desired_spec => (
                    IacDisposition::Adopt,
                    format!("Adopt compatible existing {} '{}'", kind, name),
                ),
                Some(res) => (
                    IacDisposition::Extend,
                    format!(
                        "Extend compatible {} '{}' from '{}' to '{}' additively",
                        kind, name, res.spec, desired_spec
                    ),
                ),
            };
            actions.push(IacAction {
                resource_kind: (*kind).to_string(),
                name: (*name).to_string(),
                disposition,
                description,
            });
        }
        let plan = GitHubIacPlan {
            org_id: org_id.to_string(),
            repo_id: repo_id.to_string(),
            actions,
        };
        plan.save(repo_root)?;
        Ok(plan)
    }

    pub fn apply(
        repo_root: &Path,
        plan: &GitHubIacPlan,
        existing: &mut ExistingGithubState,
    ) -> Result<IacApplyReport> {
        let mut applied = Vec::new();
        let mut kept = Vec::new();
        let mut skipped_conflicts = Vec::new();

        for action in &plan.actions {
            let id = format!("{}:{}", action.resource_kind, action.name);
            match action.disposition {
                IacDisposition::Keep => kept.push(id),
                IacDisposition::Conflict => skipped_conflicts.push(id),
                IacDisposition::Adopt => {
                    if let Some(res) = existing
                        .resources
                        .iter_mut()
                        .find(|r| r.resource_kind == action.resource_kind && r.name == action.name)
                    {
                        res.managed_by_vwl = true;
                    }
                    applied.push(id);
                }
                IacDisposition::Extend => {
                    let desired = Self::desired_spec_for(&action.resource_kind, &action.name)
                        .unwrap_or("")
                        .to_string();
                    if let Some(res) = existing
                        .resources
                        .iter_mut()
                        .find(|r| r.resource_kind == action.resource_kind && r.name == action.name)
                    {
                        res.spec = desired;
                        res.managed_by_vwl = true;
                    }
                    applied.push(id);
                }
                IacDisposition::Create => {
                    let desired = Self::desired_spec_for(&action.resource_kind, &action.name)
                        .unwrap_or("")
                        .to_string();
                    existing.resources.push(ExistingGithubResource {
                        resource_kind: action.resource_kind.clone(),
                        name: action.name.clone(),
                        spec: desired,
                        managed_by_vwl: true,
                        compatible: true,
                    });
                    applied.push(id);
                }
            }
        }

        existing.save(repo_root)?;
        let refreshed_plan = Self::plan(repo_root, &plan.org_id, &plan.repo_id, existing)?;
        let _ = refreshed_plan;

        if let Ok(mut bindings) = ProjectBindings::load(repo_root) {
            bindings.github_projection_is_authority = false;
            let _ = bindings.save(repo_root);
        }

        Ok(IacApplyReport {
            applied,
            kept,
            skipped_conflicts,
            projection_is_authority: false,
        })
    }

    pub fn detect_drift(
        repo_root: &Path,
        existing: &ExistingGithubState,
    ) -> Result<Vec<IacDriftItem>> {
        let bindings = ProjectBindings::load(repo_root)?;
        let plan = Self::plan(repo_root, &bindings.org_id, &bindings.repo_id, existing)?;
        Ok(plan
            .actions
            .into_iter()
            .filter(|a| a.disposition != IacDisposition::Keep)
            .map(|a| IacDriftItem {
                resource_kind: a.resource_kind,
                name: a.name,
                disposition: a.disposition,
                detail: a.description,
            })
            .collect())
    }
}
