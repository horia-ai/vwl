const FRIENDLY_CODES: [(&str, &str); 7] = [
    (
        "STALE_FENCE",
        "That work used an older claim fence. Another or newer execution already owns this task now. Refresh the task state, claim it again if needed, then retry with the current fence.",
    ),
    (
        "STALE_PARENT",
        "That candidate was built on an older canonical parent. Fetch the current canonical state, re-execute on top of the newer parent, then submit again.",
    ),
    (
        "SECRET_DETECTED",
        "VWL stopped here because the text appears to contain secret material. Remove or redact the sensitive content, then retry with sanitized input.",
    ),
    (
        "CLAIM_CONFLICT",
        "This work is already claimed by another active execution. Wait for that lease to finish, release it, or choose a different task before retrying.",
    ),
    (
        "UNKNOWN_EFFECT_HOLD",
        "VWL paused because an external effect still has an unknown outcome. Reconcile that effect first, then resume or hand off the work unit.",
    ),
    (
        "ISOLATION_REQUIRED",
        "This action requires a stricter isolation mode for the selected harness and role. Re-run it in the required isolated environment, then continue.",
    ),
    (
        "REPORT_DIGEST_MISMATCH",
        "That report changed after preview, so VWL will not trust it yet. Generate a fresh preview and verify the new report before sharing it.",
    ),
];

pub fn friendly_message(error_text: &str) -> Option<&'static str> {
    FRIENDLY_CODES
        .iter()
        .find_map(|(code, message)| error_text.contains(code).then_some(*message))
}

#[cfg(test)]
mod tests {
    use super::friendly_message;

    #[test]
    fn maps_known_error_codes() {
        assert!(friendly_message("Ledger error: STALE_FENCE: stale").is_some());
        assert!(friendly_message("Verification failed: REPORT_DIGEST_MISMATCH").is_some());
        assert!(friendly_message("plain unknown error").is_none());
    }
}
