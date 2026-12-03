use std::fs;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::observability::{
    CustomerCapability, CustomerPrincipal, CustomerRole, LedgerProjector, LedgerTarget,
};
use vwl_core::pages::{
    BridgeRequest, GithubAuthResolver, PagesBridge, PagesInstallOptions, PagesInstaller,
};
use vwl_core::{
    AutonomyMode, Decision, DecisionOutcome, GitHubPrincipal, InitOptions, InitPipeline,
    LocalLedger, Proof, ProofType, Task, Verdict, WorkUnit,
};

fn setup_repo_with_existing_pages(dir: &std::path::Path, now: u64) -> String {
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "pages@vwl.local"][..],
        &["config", "user.name", "VWL Pages"][..],
    ] {
        Command::new("git")
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .current_dir(dir)
            .output()
            .unwrap();
    }
    fs::create_dir_all(dir.join("docs/api")).unwrap();
    fs::write(dir.join("docs/index.html"), "<html>CUSTOMER HOME</html>\n").unwrap();
    fs::write(
        dir.join("docs/api/spec.html"),
        "<html>CUSTOMER API</html>\n",
    )
    .unwrap();
    Command::new("git")
        .args(["add", "."])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "customer pages"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(dir)
        .output()
        .unwrap();

    InitPipeline::run(
        dir,
        &InitOptions {
            org_name: Some("horia-ai".into()),
            repo_name: Some("vwl-pages".into()),
            principal: GitHubPrincipal {
                github_user_id: 777,
                login: "alice-admin".into(),
                role: "ADMIN".into(),
                recorded_at: now,
            },
            autonomy_mode: AutonomyMode::Assisted,
            force: false,
            install_hooks: false,
            now,
        },
    )
    .unwrap();

    String::from_utf8_lossy(
        &Command::new("git")
            .args(["rev-parse", "HEAD"])
            .env_remove("GIT_DIR")
            .current_dir(dir)
            .output()
            .unwrap()
            .stdout,
    )
    .trim()
    .to_string()
}

#[test]
fn test_additive_pages_install_preserves_customer_docs_and_cli_parity() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let now = 1_735_600_000u64;
    let base_sha = setup_repo_with_existing_pages(dir, now);

    // Seed verified WU + Decision so CLI /ledger, /why, and Repo Pages share identical authoritative state
    let ledger = LocalLedger::new(dir).unwrap();
    let task = Task::new(
        "WU-PG-1",
        "Render telemetry cleanly",
        vec!["echo ok".into()],
        &base_sha,
    )
    .unwrap();
    ledger.append_task(&task).unwrap();
    let wu = WorkUnit::new("WU-PG-1", &base_sha, &base_sha).unwrap();
    ledger.append_work_unit(&wu).unwrap();
    ledger
        .append_proof(
            &Proof::new(&base_sha, ProofType::Work, Verdict::Pass, "echo ok", None).unwrap(),
        )
        .unwrap();
    ledger
        .append_decision(&Decision {
            subject: base_sha.clone(),
            outcome: DecisionOutcome::Confirmed,
            reason: "verified ok".into(),
        })
        .unwrap();

    // 1. Existing customer docs occupied under custom namespace `/occupied/` -> detected cleanly without overwrite
    fs::create_dir_all(dir.join("docs/occupied")).unwrap();
    fs::write(
        dir.join("docs/occupied/index.html"),
        "<html>DO NOT TOUCH</html>\n",
    )
    .unwrap();
    let conflict = PagesInstaller::install(
        dir,
        &PagesInstallOptions {
            docs_dir: "docs".into(),
            namespace: "occupied".into(),
            with_workflow: false,
            force: false,
            now,
        },
    );
    assert!(conflict.is_err());
    assert_eq!(
        fs::read_to_string(dir.join("docs/occupied/index.html")).unwrap(),
        "<html>DO NOT TOUCH</html>\n"
    );

    // 2. Additive install under `/vwl/` preserves customer `docs/index.html` and `docs/api/spec.html` completely intact!
    let res = PagesInstaller::install(
        dir,
        &PagesInstallOptions {
            docs_dir: "docs".into(),
            namespace: "vwl".into(),
            with_workflow: true,
            force: false,
            now,
        },
    )
    .unwrap();
    assert_eq!(res.namespace, "vwl");
    assert_eq!(
        fs::read_to_string(dir.join("docs/index.html")).unwrap(),
        "<html>CUSTOMER HOME</html>\n"
    );
    assert_eq!(
        fs::read_to_string(dir.join("docs/api/spec.html")).unwrap(),
        "<html>CUSTOMER API</html>\n"
    );
    assert!(dir.join("docs/vwl/index.html").exists());
    let html = fs::read_to_string(dir.join("docs/vwl/index.html")).unwrap();
    assert!(html.contains("READ-ONLY PROJECTION"));
    assert!(html.contains("./data/projection.json"));
    assert!(dir.join("docs/vwl/.vwl-pages-manifest.yaml").exists());
    let wf = fs::read_to_string(dir.join(".github/workflows/vwl-pages.yml")).unwrap();
    assert!(wf.contains("deploy-pages"));

    // Parity check between CLI LedgerProjector and Pages `docs/vwl/data/projection.json`
    let admin = CustomerPrincipal {
        actor_id: "alice-admin".into(),
        role: CustomerRole::ProjectAdmin,
        assigned_node_ids: vec![],
    };
    let cli_proj = LedgerProjector::project(dir, &admin, &LedgerTarget::Overview).unwrap();
    let pages_raw = fs::read_to_string(dir.join("docs/vwl/data/projection.json")).unwrap();
    let pages_json: serde_json::Value = serde_json::from_str(&pages_raw).unwrap();
    assert_eq!(pages_json["parity_digest"], cli_proj.parity_digest);
    assert_eq!(pages_json["work_units"][0]["work_unit_id"], "WU-PG-1");
    assert_eq!(pages_json["work_units"][0]["decision_outcome"], "CONFIRMED");
    assert_eq!(pages_json["open_escalations"], 0);
    assert_eq!(pages_json["read_only"], true);
}

#[test]
fn test_github_login_capability_mapping_and_readonly_bridge_guards() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let now = 1_735_600_100u64;
    let base_sha = setup_repo_with_existing_pages(dir, now);

    // 1. Login resolves GitHubPrincipal -> mapped CustomerPrincipal WITHOUT persisting raw token/PDK!
    let session_admin = GithubAuthResolver::login_with_principal(
        dir,
        GitHubPrincipal {
            github_user_id: 777,
            login: "alice-admin".into(),
            role: "ADMIN".into(),
            recorded_at: now,
        },
        false,
        now,
    )
    .unwrap();
    assert_eq!(session_admin.customer_role, CustomerRole::ProjectAdmin);
    assert!(session_admin
        .capabilities
        .contains(&CustomerCapability::ProjectLedgerRead));
    // Verify `.vwl/session.yaml` stores ZERO secret tokens or PDKs
    let session_yaml = fs::read_to_string(dir.join(".vwl/session.yaml")).unwrap();
    assert!(!session_yaml.contains("ghp_"));
    assert!(!session_yaml.contains("pdk"));

    // Unrelated GitHub user NOT bound as repo maintainer gets read-only Node/Visitor view unless explicitly delegated (Section 275 #10!)
    let session_ext = GithubAuthResolver::login_with_principal(
        dir,
        GitHubPrincipal {
            github_user_id: 999,
            login: "random-github-user".into(),
            role: "READ".into(),
            recorded_at: now + 1,
        },
        false,
        now + 1,
    )
    .unwrap();
    assert_eq!(session_ext.customer_role, CustomerRole::VendorSupport);
    assert!(session_ext.capabilities.is_empty());

    // 2. Read-only localhost PagesBridge blocks mutations, bad origins/CSRF nonces, and unauthorized principals
    let nonce = "bridge-nonce-xyz";
    let admin_principal = CustomerPrincipal {
        actor_id: "alice-admin".into(),
        role: CustomerRole::ProjectAdmin,
        assigned_node_ids: vec![],
    };

    // Mutation attempt via POST MUST return 405 Method Not Allowed & NEVER alter canonical ledger
    let post_resp = PagesBridge::handle_request(
        dir,
        nonce,
        &admin_principal,
        &BridgeRequest {
            method: "POST".into(),
            path: "/api/decision".into(),
            origin: "http://127.0.0.1:8787".into(),
            bridge_nonce: nonce.into(),
        },
    )
    .unwrap();
    assert_eq!(post_resp.status_code, 405);
    assert!(post_resp
        .body_json
        .contains("PAGES_CANNOT_MUTATE_CANONICAL_AUTHORITY"));

    // Bad Origin / missing nonce blocked cleanly (403)
    let bad_csrf = PagesBridge::handle_request(
        dir,
        nonce,
        &admin_principal,
        &BridgeRequest {
            method: "GET".into(),
            path: "/api/projection".into(),
            origin: "https://evil.example.com".into(),
            bridge_nonce: nonce.into(),
        },
    )
    .unwrap();
    assert_eq!(bad_csrf.status_code, 403);

    // Valid authorized GET `/api/why/<sha>` returns parity-identical JSON projection
    let why_resp = PagesBridge::handle_request(
        dir,
        nonce,
        &admin_principal,
        &BridgeRequest {
            method: "GET".into(),
            path: format!("/api/why/{}", base_sha),
            origin: "http://localhost:8787".into(),
            bridge_nonce: nonce.into(),
        },
    )
    .unwrap();
    assert_eq!(why_resp.status_code, 200);
    assert!(why_resp.body_json.contains(&base_sha));
    assert!(why_resp.body_json.contains("Git=what, VWL=why"));

    // Unauthorized role denied 403 on private `/api/projection`
    let denied = PagesBridge::handle_request(
        dir,
        nonce,
        &CustomerPrincipal {
            actor_id: "random-github-user".into(),
            role: CustomerRole::VendorSupport,
            assigned_node_ids: vec![],
        },
        &BridgeRequest {
            method: "GET".into(),
            path: "/api/projection".into(),
            origin: "http://localhost:8787".into(),
            bridge_nonce: nonce.into(),
        },
    )
    .unwrap();
    assert_eq!(denied.status_code, 403);
}

#[test]
fn test_pages_drift_sync_and_bridge_edge_cases() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let now = 1_735_600_200u64;
    let base_sha = setup_repo_with_existing_pages(dir, now);

    PagesInstaller::install(
        dir,
        &PagesInstallOptions {
            docs_dir: "docs".into(),
            namespace: "vwl".into(),
            with_workflow: false,
            force: false,
            now,
        },
    )
    .unwrap();

    // Mutate ledger (add new task) -> DoctorEngine MUST detect PAGES_PROJECTION_DRIFT, then sync clears it!
    let ledger = LocalLedger::new(dir).unwrap();
    ledger
        .append_task(
            &Task::new(
                "WU-DRIFT",
                "Add drift check",
                vec!["echo ok".into()],
                &base_sha,
            )
            .unwrap(),
        )
        .unwrap();
    let doc_drifted = vwl_core::DoctorEngine::check(dir, now + 5).unwrap();
    assert!(doc_drifted
        .warnings
        .iter()
        .any(|w| w.contains("PAGES_PROJECTION_DRIFT")));

    let synced = PagesInstaller::sync_projection(dir).unwrap().unwrap();
    assert!(!synced.parity_digest.is_empty());
    let doc_clean = vwl_core::DoctorEngine::check(dir, now + 6).unwrap();
    assert!(!doc_clean
        .warnings
        .iter()
        .any(|w| w.contains("PAGES_PROJECTION_DRIFT")));

    // Invalid namespaces rejected; force=true overrides non-empty folder; empty dir allowed cleanly
    assert!(PagesInstaller::install(
        dir,
        &PagesInstallOptions {
            docs_dir: "docs".into(),
            namespace: "../escape".into(),
            with_workflow: false,
            force: false,
            now,
        },
    )
    .is_err());
    fs::create_dir_all(dir.join("docs/empty_ns")).unwrap();
    assert!(PagesInstaller::install(
        dir,
        &PagesInstallOptions {
            docs_dir: "docs".into(),
            namespace: "empty_ns".into(),
            with_workflow: false,
            force: false,
            now,
        },
    )
    .is_ok());

    // Auditor login + GithubLoginSession::load/to_customer_principal
    let aud = GithubAuthResolver::login_with_principal(
        dir,
        GitHubPrincipal {
            github_user_id: 777,
            login: "alice-admin".into(),
            role: "AUDITOR".into(),
            recorded_at: now + 7,
        },
        false,
        now + 7,
    )
    .unwrap();
    assert_eq!(aud.customer_role, CustomerRole::ProjectAuditor);
    let loaded = vwl_core::GithubLoginSession::load(dir).unwrap().unwrap();
    assert_eq!(
        loaded.to_customer_principal().role,
        CustomerRole::ProjectAuditor
    );

    // Bridge routes: /api/metrics, /api/audit, /api/ledger/<id>, .github.io origin, bad nonce, unknown path, vendor denied metrics
    let admin = CustomerPrincipal {
        actor_id: "alice-admin".into(),
        role: CustomerRole::ProjectAdmin,
        assigned_node_ids: vec![],
    };
    let gh_pages_origin = "https://horia-ai.github.io";
    for path in [
        "/api/projection",
        "/api/ledger",
        "/api/metrics",
        "/api/audit",
        "/api/ledger/WU-DRIFT",
    ] {
        let resp = PagesBridge::handle_request(
            dir,
            "n1",
            &admin,
            &BridgeRequest {
                method: "GET".into(),
                path: path.into(),
                origin: gh_pages_origin.into(),
                bridge_nonce: "n1".into(),
            },
        )
        .unwrap();
        assert_eq!(resp.status_code, 200, "failed bridge path {}", path);
    }

    // Login matching via login alone (uid=0) OR via uid alone (renamed handle) both succeed cleanly
    let by_name = GithubAuthResolver::login_with_principal(
        dir,
        GitHubPrincipal {
            github_user_id: 0,
            login: "ALICE-ADMIN".into(),
            role: "ADMIN".into(),
            recorded_at: now + 8,
        },
        false,
        now + 8,
    )
    .unwrap();
    assert_eq!(by_name.customer_role, CustomerRole::ProjectAdmin);
    let by_uid = GithubAuthResolver::login_with_principal(
        dir,
        GitHubPrincipal {
            github_user_id: 777,
            login: "alice-renamed".into(),
            role: "ADMIN".into(),
            recorded_at: now + 9,
        },
        false,
        now + 9,
    )
    .unwrap();
    assert_eq!(by_uid.customer_role, CustomerRole::ProjectAdmin);
    let bad_nonce = PagesBridge::handle_request(
        dir,
        "n1",
        &admin,
        &BridgeRequest {
            method: "GET".into(),
            path: "/api/projection".into(),
            origin: gh_pages_origin.into(),
            bridge_nonce: "wrong".into(),
        },
    )
    .unwrap();
    assert_eq!(bad_nonce.status_code, 403);

    let unknown_ep = PagesBridge::handle_request(
        dir,
        "n1",
        &admin,
        &BridgeRequest {
            method: "GET".into(),
            path: "/api/mutate".into(),
            origin: gh_pages_origin.into(),
            bridge_nonce: "n1".into(),
        },
    )
    .unwrap();
    assert_eq!(unknown_ep.status_code, 403);

    let vendor_metrics = PagesBridge::handle_request(
        dir,
        "n1",
        &CustomerPrincipal {
            actor_id: "support".into(),
            role: CustomerRole::VendorSupport,
            assigned_node_ids: vec![],
        },
        &BridgeRequest {
            method: "GET".into(),
            path: "/api/metrics".into(),
            origin: gh_pages_origin.into(),
            bridge_nonce: "n1".into(),
        },
    )
    .unwrap();
    assert_eq!(vendor_metrics.status_code, 403);
}
