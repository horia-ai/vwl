use std::fs;
use std::path::Path;
use tempfile::tempdir;
use vwl_core::regression_chain::{
    CrossReference, Regression, RegressionIntake, RegressionSignal, RegressionSignalSource,
    RegressionStatus, TriageDecision,
};
use vwl_core::LocalLedger;

fn mk_signal(
    source: RegressionSignalSource,
    reporter: &str,
    symptom: &str,
    evidence: &[&str],
    suspected: Option<&str>,
    created_at: u64,
) -> RegressionSignal {
    RegressionSignal::new(
        source,
        reporter,
        Some("agent-main".to_string()),
        suspected.map(str::to_string),
        symptom,
        evidence.iter().map(|item| item.to_string()).collect(),
        Some("high".to_string()),
        created_at,
    )
}

fn count_yaml(dir: &Path) -> usize {
    if !dir.exists() {
        return 0;
    }
    fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "yaml"))
        .count()
}

#[test]
fn human_and_ci_signal_for_same_event_dedupe_to_one_signal() {
    let dir = tempdir().unwrap();

    let human = mk_signal(
        RegressionSignalSource::Human,
        "alice",
        "  Customer login fails after deploy  ",
        &["evidence://deploy-log", "evidence://ci-run"],
        Some("WU-17"),
        1_700_000_001,
    );

    let first = RegressionIntake::submit_signal(dir.path(), human).unwrap();
    assert_eq!(first.signal_id, "RS-1");
    assert_eq!(first.deduplicated_into, None);

    let ci = mk_signal(
        RegressionSignalSource::Ci,
        "ci-bot",
        "customer login fails after deploy",
        &["evidence://ci-run", "evidence://deploy-log"],
        Some("WU-17"),
        1_700_000_002,
    );

    let second = RegressionIntake::submit_signal(dir.path(), ci).unwrap();
    assert_eq!(second.signal_id, "RS-1");
    assert_eq!(second.deduplicated_into, Some("RS-1".to_string()));

    let signals = RegressionIntake::list_signals(dir.path()).unwrap();
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].id, "RS-1");
    assert_eq!(signals[0].source, RegressionSignalSource::Human);
}

#[test]
fn admit_creates_r1_and_matching_repair_task_and_keeps_suspected_origin_as_claim() {
    let dir = tempdir().unwrap();

    let submitted = RegressionIntake::submit_signal(
        dir.path(),
        mk_signal(
            RegressionSignalSource::Test,
            "cargo-test",
            "checkout crashes on empty cart",
            &["test://checkout_empty_cart"],
            Some("WU-902"),
            1_700_000_010,
        ),
    )
    .unwrap();

    let triaged = RegressionIntake::triage(
        dir.path(),
        &submitted.signal_id,
        TriageDecision::Admit {
            severity: "critical".to_string(),
        },
    )
    .unwrap();

    assert_eq!(triaged.regression_id.as_deref(), Some("R-1"));
    assert_eq!(triaged.repair_task_id.as_deref(), Some("REPAIR-R-1"));

    let regression_yaml = fs::read_to_string(
        dir.path()
            .join(".vwl/ledger/regression_chain/regressions/R-1.yaml"),
    )
    .unwrap();
    assert!(regression_yaml.contains("suspected_origin: WU-902"));
    assert!(regression_yaml.contains("status: OPEN"));
    assert!(!regression_yaml.contains("repair_task: REPAIR-R-1"));

    let repair_yaml = fs::read_to_string(
        dir.path()
            .join(".vwl/ledger/regression_chain/repairs/REPAIR-R-1.yaml"),
    )
    .unwrap();
    assert!(repair_yaml.contains("task_id: REPAIR-R-1"));
    assert!(repair_yaml.contains("priority: 255"));

    let ledger = LocalLedger::new(dir.path()).unwrap();
    let tasks = ledger.get_tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id, "REPAIR-R-1");
    assert!(tasks[0].objective.contains("R-1"));
}

#[test]
fn non_admit_triage_paths_create_no_regression_or_repair() {
    let decisions = vec![
        TriageDecision::NotActionable {
            reason: "user error".to_string(),
        },
        TriageDecision::Duplicate {
            of: "RS-1".to_string(),
        },
        TriageDecision::NeedsMoreEvidence {
            what: "need reproducer".to_string(),
        },
        TriageDecision::NeedsHuman {
            why: "policy decision".to_string(),
        },
    ];

    for (idx, decision) in decisions.into_iter().enumerate() {
        let dir = tempdir().unwrap();
        let submitted = RegressionIntake::submit_signal(
            dir.path(),
            mk_signal(
                RegressionSignalSource::Validator,
                "validator",
                &format!("symptom-{idx}"),
                &["evidence://validator"],
                Some("commit:deadbeef"),
                1_700_000_100 + idx as u64,
            ),
        )
        .unwrap();

        let triaged = RegressionIntake::triage(dir.path(), &submitted.signal_id, decision).unwrap();
        assert_eq!(triaged.regression_id, None);
        assert_eq!(triaged.repair_task_id, None);
        assert_eq!(
            count_yaml(&dir.path().join(".vwl/ledger/regression_chain/regressions")),
            0
        );
        assert_eq!(
            count_yaml(&dir.path().join(".vwl/ledger/regression_chain/repairs")),
            0
        );
        assert!(LocalLedger::new(dir.path())
            .unwrap()
            .get_tasks()
            .unwrap()
            .is_empty());
    }
}

#[test]
fn triage_is_idempotent_for_the_same_signal() {
    let dir = tempdir().unwrap();
    let submitted = RegressionIntake::submit_signal(
        dir.path(),
        mk_signal(
            RegressionSignalSource::Outcome,
            "outcome-monitor",
            "payment capture regressed",
            &["evidence://receipt-diff"],
            Some("WU-301"),
            1_700_000_200,
        ),
    )
    .unwrap();

    let first = RegressionIntake::triage(
        dir.path(),
        &submitted.signal_id,
        TriageDecision::Admit {
            severity: "high".to_string(),
        },
    )
    .unwrap();
    let second = RegressionIntake::triage(
        dir.path(),
        &submitted.signal_id,
        TriageDecision::NeedsHuman {
            why: "late override should not rewrite history".to_string(),
        },
    )
    .unwrap();

    assert_eq!(first, second);
    assert_eq!(
        count_yaml(&dir.path().join(".vwl/ledger/regression_chain/regressions")),
        1
    );
    assert_eq!(
        count_yaml(&dir.path().join(".vwl/ledger/regression_chain/repairs")),
        1
    );
    assert_eq!(
        LocalLedger::new(dir.path())
            .unwrap()
            .get_tasks()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn fingerprint_contains_no_raw_symptom_text() {
    let signal = mk_signal(
        RegressionSignalSource::Security,
        "scanner",
        "Customer token abc123 leaked in error page",
        &["evidence://security-scan", "evidence://http-log"],
        Some("commit:abc123def456"),
        1_700_000_300,
    );

    let fingerprint = signal.fingerprint.to_ascii_lowercase();
    assert!(fingerprint.starts_with("sha256:"));
    assert!(!fingerprint.contains("customer"));
    assert!(!fingerprint.contains("token"));
    assert!(!fingerprint.contains("abc123"));
    assert!(!fingerprint.contains("leaked in error page"));
}

#[test]
fn reopen_linked_preserves_prior_record_and_opens_a_new_regression() {
    let prior = Regression {
        id: "R-7".to_string(),
        signals: vec!["RS-22".to_string()],
        severity: "high".to_string(),
        status: RegressionStatus::Closed,
        suspected_origin: Some("WU-22".to_string()),
        repair_task: None,
        reopened_from: None,
    };
    let snapshot = prior.clone();

    let reopened = Regression::reopen_linked(&prior).unwrap();

    assert_eq!(prior, snapshot);
    assert_eq!(reopened.id, "R-8");
    assert_eq!(reopened.status, RegressionStatus::Open);
    assert_eq!(reopened.reopened_from.as_deref(), Some("R-7"));
    assert_eq!(reopened.suspected_origin.as_deref(), Some("WU-22"));
}

#[test]
fn cross_reference_stores_only_an_opaque_support_report_id() {
    let dir = tempdir().unwrap();
    let submitted = RegressionIntake::submit_signal(
        dir.path(),
        mk_signal(
            RegressionSignalSource::Automation,
            "auto-remediator",
            "search indexing regressed",
            &["evidence://smoke"],
            Some("WU-811"),
            1_700_000_400,
        ),
    )
    .unwrap();

    RegressionIntake::triage(
        dir.path(),
        &submitted.signal_id,
        TriageDecision::Admit {
            severity: "medium".to_string(),
        },
    )
    .unwrap();

    fs::create_dir_all(dir.path().join(".vwl/reports")).unwrap();
    fs::write(
        dir.path().join(".vwl/reports/RPT-9.json"),
        r#"{"schema":"vwl.report/v1","secret":"PAYLOAD-SHOULD-NOT-BE-HERE"}"#,
    )
    .unwrap();

    CrossReference::link_support_report(dir.path(), "R-1", "RPT-9").unwrap();

    let regression_yaml = fs::read_to_string(
        dir.path()
            .join(".vwl/ledger/regression_chain/regressions/R-1.yaml"),
    )
    .unwrap();
    assert!(regression_yaml.contains("support_report_id: RPT-9"));
    assert!(!regression_yaml.contains("PAYLOAD-SHOULD-NOT-BE-HERE"));
    assert!(!regression_yaml.contains("vwl.report/v1"));
}

#[test]
fn regression_chain_source_never_touches_network_or_support_report_envelope() {
    let source =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/regression_chain.rs"))
            .unwrap();

    for forbidden in ["report::", "ReportEnvelope", "reqwest", "TcpStream"] {
        assert!(
            !source.contains(forbidden),
            "forbidden dependency token present in regression_chain.rs: {forbidden}"
        );
    }
}
