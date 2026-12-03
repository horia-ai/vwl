use crate::error::{Result, VwlError};
use crate::provenance::{ModelProvenance, ProviderProvenance, ReasoningProvenance};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const ASSOCIATION_DISCLAIMER: &str = "ASSOCIATION_ONLY_NOT_CAUSATION";

const SECRET_PREFIXES: &[&str] = &[
    "sk-",
    "sk_live_",
    "sk_test_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "github_pat_",
    "AKIA",
    "xoxb-",
    "xoxp-",
    "eyJ",
    "BEGIN PRIVATE KEY",
    "BEGIN RSA PRIVATE KEY",
];

const SENSITIVE_KEY_MARKERS: &[&str] = &[
    "API_KEY",
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "TOKEN",
    "CREDENTIAL",
    "AUTH",
    "BEARER",
    "PRIVATE_KEY",
];

fn serialize_u64_or_unknown<S>(
    val: Option<u64>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    match val {
        Some(v) => serializer.serialize_u64(v),
        None => serializer.serialize_str("unknown"),
    }
}

fn deserialize_u64_or_unknown<'de, D>(
    deserializer: D,
    label: &'static str,
) -> std::result::Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct U64OrUnknownVisitor(&'static str);
    impl<'de> serde::de::Visitor<'de> for U64OrUnknownVisitor {
        type Value = Option<u64>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            write!(f, "non-negative integer or \"unknown\" for {}", self.0)
        }
        fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Self::Value, E> {
            Ok(Some(v))
        }
        fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Self::Value, E> {
            u64::try_from(v)
                .map(Some)
                .map_err(|_| E::custom(format!("negative value for {}", self.0)))
        }
        fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Self::Value, E> {
            if v.eq_ignore_ascii_case("unknown") {
                Ok(None)
            } else {
                Err(E::custom(format!("unexpected {} '{}'", self.0, v)))
            }
        }
    }
    deserializer.deserialize_any(U64OrUnknownVisitor(label))
}

/// Quantitative token count or unavailable when provider does not expose it (`unknown`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelemetryValue {
    Known(u64),
    Unknown,
}

impl Serialize for TelemetryValue {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serialize_u64_or_unknown(self.known(), serializer)
    }
}

impl<'de> Deserialize<'de> for TelemetryValue {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Ok(
            match deserialize_u64_or_unknown(deserializer, "TelemetryValue")? {
                Some(v) => Self::Known(v),
                None => Self::Unknown,
            },
        )
    }
}

impl TelemetryValue {
    pub fn is_unknown(self) -> bool {
        matches!(self, Self::Unknown)
    }

    pub fn known(self) -> Option<u64> {
        match self {
            Self::Known(v) => Some(v),
            Self::Unknown => None,
        }
    }
}

/// Monetary cost in USD micro-dollars (`1_000_000 == $1.00`) or `unknown` when unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostValue {
    UsdMicros(u64),
    Unknown,
}

impl Serialize for CostValue {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serialize_u64_or_unknown(self.micros(), serializer)
    }
}

impl<'de> Deserialize<'de> for CostValue {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Ok(
            match deserialize_u64_or_unknown(deserializer, "CostValue")? {
                Some(m) => Self::UsdMicros(m),
                None => Self::Unknown,
            },
        )
    }
}

impl CostValue {
    pub fn is_unknown(self) -> bool {
        matches!(self, Self::Unknown)
    }

    pub fn micros(self) -> Option<u64> {
        match self {
            Self::UsdMicros(m) => Some(m),
            Self::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillUseRecord {
    pub skill_id: String,
    pub version: String,
    pub content_digest: String,
    pub invocations: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpUseRecord {
    pub server_name: String,
    pub tool_name: String,
    pub schema_digest: String,
    pub invocations: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolUseRecord {
    pub tool_id: String,
    pub version: String,
    pub command_class: String,
    pub invocations: u64,
}

/// Immutable M0 ExecutionRecipe provenance bound to a WorkUnit + ExecutionID (v6.5 Section 317).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionRecipe {
    pub recipe_id: String,
    pub execution_id: String,
    pub work_unit_id: String,
    pub node_id: String,
    pub role_plan_id: String,
    pub role_plan_digest: String,
    pub harness: String,
    pub provider: ProviderProvenance,
    pub model: ModelProvenance,
    pub reasoning: ReasoningProvenance,
    #[serde(default)]
    pub skills: Vec<SkillUseRecord>,
    #[serde(default)]
    pub mcps: Vec<McpUseRecord>,
    #[serde(default)]
    pub tools: Vec<ToolUseRecord>,
    pub duration_ms: u64,
    pub input_tokens: TelemetryValue,
    pub output_tokens: TelemetryValue,
    pub cost: CostValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<bool>,
    pub recorded_at: u64,
    pub recipe_digest: String,
}

impl ExecutionRecipe {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        recipe_id: impl Into<String>,
        execution_id: impl Into<String>,
        work_unit_id: impl Into<String>,
        node_id: impl Into<String>,
        role_plan_id: impl Into<String>,
        role_plan_digest: impl Into<String>,
        harness: impl Into<String>,
        provider: ProviderProvenance,
        model: ModelProvenance,
        reasoning: ReasoningProvenance,
        skills: Vec<SkillUseRecord>,
        mcps: Vec<McpUseRecord>,
        tools: Vec<ToolUseRecord>,
        duration_ms: u64,
        input_tokens: TelemetryValue,
        output_tokens: TelemetryValue,
        cost: CostValue,
        confirmed: Option<bool>,
        recorded_at: u64,
    ) -> Result<Self> {
        let recipe_id = recipe_id.into();
        let execution_id = execution_id.into();
        let work_unit_id = work_unit_id.into();
        let node_id = node_id.into();
        let role_plan_id = role_plan_id.into();
        if recipe_id.trim().is_empty()
            || execution_id.trim().is_empty()
            || work_unit_id.trim().is_empty()
            || node_id.trim().is_empty()
            || role_plan_id.trim().is_empty()
        {
            return Err(VwlError::InvalidTask(
                "ExecutionRecipe IDs (recipe, execution, work_unit, node, role_plan) cannot be empty"
                    .to_string(),
            ));
        }

        let mut recipe = Self {
            recipe_id,
            execution_id,
            work_unit_id,
            node_id,
            role_plan_id,
            role_plan_digest: role_plan_digest.into(),
            harness: harness.into(),
            provider,
            model,
            reasoning,
            skills,
            mcps,
            tools,
            duration_ms,
            input_tokens,
            output_tokens,
            cost,
            confirmed,
            recorded_at,
            recipe_digest: String::new(),
        };
        recipe.recipe_digest = recipe.compute_digest();
        Ok(recipe)
    }

    pub fn compute_digest(&self) -> String {
        let mut clone = self.clone();
        clone.recipe_digest.clear();
        let json = serde_json::to_vec(&clone).unwrap_or_default();
        format!("sha256:{}", hex::encode(Sha256::digest(&json)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CapabilityKind {
    Skill,
    Mcp,
    Tool,
    Model,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CapabilityOutcome {
    Succeeded,
    Failed,
    Denied,
}

/// Idempotent, secret-safe capability invocation event (v6.5 Sections 318-319).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityUse {
    pub event_id: String,
    pub execution_id: String,
    pub work_unit_id: String,
    pub node_id: String,
    pub role_plan_id: String,
    pub kind: CapabilityKind,
    pub capability_id: String,
    pub version: String,
    pub target_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_class: Option<String>,
    #[serde(default)]
    pub sanitized_args: Vec<String>,
    pub args_digest: String,
    pub duration_ms: u64,
    pub outcome: CapabilityOutcome,
    pub recorded_at: u64,
}

/// Returns `true` if a raw string appears to contain unredacted secret/token patterns.
pub fn contains_raw_secret(raw: &str) -> bool {
    if raw.contains("[REDACTED]") {
        // Still verify no secondary unredacted token leaks alongside a marker
        for pat in SECRET_PREFIXES {
            if raw.contains(pat) {
                return true;
            }
        }
        return false;
    }
    for pat in SECRET_PREFIXES {
        if raw.contains(pat) {
            return true;
        }
    }
    let upper = raw.to_ascii_uppercase();
    SENSITIVE_KEY_MARKERS
        .iter()
        .any(|k| upper.contains(&format!("{}=", k)) || upper.contains(&format!("{}:", k)))
}

/// Deterministically scrubs sensitive tokens, headers, and key=value assignments before persistence.
pub fn sanitize_telemetry_arg(raw: &str) -> String {
    for pat in SECRET_PREFIXES {
        if raw.contains(pat) {
            if let Some(eq_idx) = raw.find('=') {
                return format!("{}=[REDACTED]", &raw[..eq_idx]);
            }
            if let Some(colon_idx) = raw.find(':') {
                return format!("{}: [REDACTED]", &raw[..colon_idx]);
            }
            return "[REDACTED]".to_string();
        }
    }

    let upper = raw.to_ascii_uppercase();
    if let Some(eq_idx) = raw.find('=') {
        let key_upper = upper[..eq_idx].trim();
        if SENSITIVE_KEY_MARKERS.iter().any(|m| key_upper.contains(m)) {
            return format!("{}=[REDACTED]", &raw[..eq_idx]);
        }
    }
    if let Some(colon_idx) = raw.find(':') {
        let key_upper = upper[..colon_idx].trim();
        if SENSITIVE_KEY_MARKERS.iter().any(|m| key_upper.contains(m)) {
            return format!("{}: [REDACTED]", &raw[..colon_idx]);
        }
    }
    raw.to_string()
}

impl CapabilityUse {
    #[allow(clippy::too_many_arguments)]
    pub fn new_redacted(
        event_id: impl Into<String>,
        execution_id: impl Into<String>,
        work_unit_id: impl Into<String>,
        node_id: impl Into<String>,
        role_plan_id: impl Into<String>,
        kind: CapabilityKind,
        capability_id: impl Into<String>,
        version: impl Into<String>,
        target_digest: impl Into<String>,
        command_class: Option<String>,
        raw_args: &[String],
        duration_ms: u64,
        outcome: CapabilityOutcome,
        recorded_at: u64,
    ) -> Result<Self> {
        let event_id = event_id.into();
        let execution_id = execution_id.into();
        let work_unit_id = work_unit_id.into();
        let node_id = node_id.into();
        let role_plan_id = role_plan_id.into();
        let capability_id = capability_id.into();
        if event_id.trim().is_empty()
            || execution_id.trim().is_empty()
            || work_unit_id.trim().is_empty()
            || node_id.trim().is_empty()
            || capability_id.trim().is_empty()
        {
            return Err(VwlError::InvalidTask(
                "CapabilityUse identifiers cannot be empty".to_string(),
            ));
        }

        let sanitized_args: Vec<String> = raw_args
            .iter()
            .map(|arg| sanitize_telemetry_arg(arg))
            .collect();
        let mut hasher = Sha256::new();
        for arg in raw_args {
            hasher.update(arg.as_bytes());
            hasher.update(b"\0");
        }
        let args_digest = format!("sha256:{}", hex::encode(hasher.finalize()));

        Ok(Self {
            event_id,
            execution_id,
            work_unit_id,
            node_id,
            role_plan_id,
            kind,
            capability_id,
            version: version.into(),
            target_digest: target_digest.into(),
            command_class,
            sanitized_args,
            args_digest,
            duration_ms,
            outcome,
            recorded_at,
        })
    }
}

/// Persistent ledger store for M0 capability telemetry (`.vwl/ledger/telemetry/`).
pub struct TelemetryStore {
    recipes_dir: PathBuf,
    uses_dir: PathBuf,
}

impl TelemetryStore {
    pub fn new(repo_root: &Path) -> Self {
        let base = repo_root.join(".vwl").join("ledger").join("telemetry");
        Self {
            recipes_dir: base.join("recipes"),
            uses_dir: base.join("uses"),
        }
    }

    pub fn save_recipe(&self, recipe: &ExecutionRecipe) -> Result<()> {
        if contains_raw_secret(&recipe.harness)
            || contains_raw_secret(&recipe.provider.requested)
            || contains_raw_secret(&recipe.model.requested)
        {
            return Err(VwlError::VerificationFailed(
                "TELEMETRY_SECRET_REJECTED: ExecutionRecipe contains raw secret material"
                    .to_string(),
            ));
        }
        if recipe.compute_digest() != recipe.recipe_digest {
            return Err(VwlError::VerificationFailed(
                "TELEMETRY_DIGEST_MISMATCH: ExecutionRecipe recipe_digest does not match contents"
                    .to_string(),
            ));
        }
        fs::create_dir_all(&self.recipes_dir)?;
        let path = self.recipes_dir.join(format!("{}.yaml", recipe.recipe_id));
        let yaml = serde_yaml::to_string(recipe)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn list_recipes(&self) -> Result<Vec<ExecutionRecipe>> {
        let mut out = Vec::new();
        if self.recipes_dir.exists() {
            for entry in fs::read_dir(&self.recipes_dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let r: ExecutionRecipe = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    out.push(r);
                }
            }
        }
        out.sort_by(|a, b| a.recipe_id.cmp(&b.recipe_id));
        Ok(out)
    }

    /// Persists a `CapabilityUse` idempotently by `event_id`.
    /// Returns `Ok(true)` if newly written, `Ok(false)` if an identical event already exists,
    /// or `Err` on secret contamination or conflicting payload for the same `event_id`.
    pub fn record_use(&self, event: &CapabilityUse) -> Result<bool> {
        if event.sanitized_args.iter().any(|a| contains_raw_secret(a)) {
            return Err(VwlError::VerificationFailed(
                "TELEMETRY_SECRET_REJECTED: CapabilityUse contains unredacted secret".to_string(),
            ));
        }
        fs::create_dir_all(&self.uses_dir)?;
        let path = self.uses_dir.join(format!("{}.yaml", event.event_id));
        if path.exists() {
            let existing_raw = fs::read_to_string(&path)?;
            let existing: CapabilityUse = serde_yaml::from_str(&existing_raw)
                .map_err(|e| VwlError::SerializationError(e.to_string()))?;
            if &existing == event {
                return Ok(false);
            }
            return Err(VwlError::VerificationFailed(format!(
                "TELEMETRY_CONFLICT: CapabilityUse '{}' already recorded with different payload",
                event.event_id
            )));
        }
        let yaml = serde_yaml::to_string(event)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(true)
    }

    pub fn list_uses(&self) -> Result<Vec<CapabilityUse>> {
        let mut out = Vec::new();
        if self.uses_dir.exists() {
            for entry in fs::read_dir(&self.uses_dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let u: CapabilityUse = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    out.push(u);
                }
            }
        }
        out.sort_by(|a, b| a.event_id.cmp(&b.event_id));
        Ok(out)
    }
}

/// Strictly non-causal association relation (v6.5 Section 322).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AssociationRelation {
    UsedIn,
    AssociatedWith,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TelemetryScope {
    All,
    Node,
    Wu,
    Skill,
    Mcp,
    Tool,
    Model,
    Roleplan,
}

impl TelemetryScope {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "all" => Ok(Self::All),
            "node" => Ok(Self::Node),
            "wu" => Ok(Self::Wu),
            "skill" => Ok(Self::Skill),
            "mcp" => Ok(Self::Mcp),
            "tool" => Ok(Self::Tool),
            "model" => Ok(Self::Model),
            "roleplan" => Ok(Self::Roleplan),
            other => Err(VwlError::InvalidTask(format!(
                "Unknown metrics scope '{}'. Expected one of: all, node, wu, skill, mcp, tool, model, roleplan",
                other
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DimensionMetric {
    pub key: String,
    pub relation: AssociationRelation,
    pub recipes_count: usize,
    pub invocations: u64,
    pub confirmed_count: usize,
    pub failed_count: usize,
    pub total_duration_ms: u64,
    pub known_cost_micros: u64,
    pub unknown_cost_count: usize,
    pub unknown_token_count: usize,
    pub disclaimer: String,
}

#[derive(Default)]
struct DimAccumulator {
    recipe_ids: BTreeSet<String>,
    invocations: u64,
    confirmed_count: usize,
    failed_count: usize,
    total_duration_ms: u64,
    known_cost_micros: u64,
    unknown_cost_count: usize,
    unknown_token_count: usize,
}

impl DimAccumulator {
    fn observe_recipe(&mut self, recipe: &ExecutionRecipe, invocations_override: Option<u64>) {
        let is_new = self.recipe_ids.insert(recipe.recipe_id.clone());
        self.invocations += invocations_override.unwrap_or(1);
        if is_new {
            match recipe.confirmed {
                Some(true) => self.confirmed_count += 1,
                Some(false) => self.failed_count += 1,
                None => {}
            }
            self.total_duration_ms += recipe.duration_ms;
            match recipe.cost.micros() {
                Some(m) => self.known_cost_micros += m,
                None => self.unknown_cost_count += 1,
            }
            if recipe.input_tokens.is_unknown() || recipe.output_tokens.is_unknown() {
                self.unknown_token_count += 1;
            }
        }
    }

    fn observe_use(&mut self, cap_use: &CapabilityUse) {
        self.invocations += 1;
        self.total_duration_ms += cap_use.duration_ms;
        if cap_use.outcome != CapabilityOutcome::Succeeded {
            self.failed_count += 1;
        }
    }

    fn finalize(self, key: String, relation: AssociationRelation) -> DimensionMetric {
        DimensionMetric {
            key,
            relation,
            recipes_count: self.recipe_ids.len(),
            invocations: self.invocations,
            confirmed_count: self.confirmed_count,
            failed_count: self.failed_count,
            total_duration_ms: self.total_duration_ms,
            known_cost_micros: self.known_cost_micros,
            unknown_cost_count: self.unknown_cost_count,
            unknown_token_count: self.unknown_token_count,
            disclaimer: ASSOCIATION_DISCLAIMER.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryMetricsSummary {
    pub total_recipes: usize,
    pub total_capability_uses: usize,
    pub known_cost_micros: u64,
    pub unknown_cost_recipes: usize,
    pub unknown_token_recipes: usize,
    pub by_node: Vec<DimensionMetric>,
    pub by_wu: Vec<DimensionMetric>,
    pub by_skill: Vec<DimensionMetric>,
    pub by_mcp: Vec<DimensionMetric>,
    pub by_tool: Vec<DimensionMetric>,
    pub by_model: Vec<DimensionMetric>,
    pub by_roleplan: Vec<DimensionMetric>,
}

/// Zero-backend deterministic projector over `.vwl/ledger/telemetry/` (v6.5 Section 320).
pub struct TelemetryProjector;

impl TelemetryProjector {
    pub fn project(repo_root: &Path) -> Result<TelemetryMetricsSummary> {
        let store = TelemetryStore::new(repo_root);
        let recipes = store.list_recipes()?;
        let uses = store.list_uses()?;

        let mut nodes: BTreeMap<String, DimAccumulator> = BTreeMap::new();
        let mut wus: BTreeMap<String, DimAccumulator> = BTreeMap::new();
        let mut skills: BTreeMap<String, DimAccumulator> = BTreeMap::new();
        let mut mcps: BTreeMap<String, DimAccumulator> = BTreeMap::new();
        let mut tools: BTreeMap<String, DimAccumulator> = BTreeMap::new();
        let mut models: BTreeMap<String, DimAccumulator> = BTreeMap::new();
        let mut roleplans: BTreeMap<String, DimAccumulator> = BTreeMap::new();

        let mut known_cost_micros = 0u64;
        let mut unknown_cost_recipes = 0usize;
        let mut unknown_token_recipes = 0usize;

        for r in &recipes {
            match r.cost.micros() {
                Some(m) => known_cost_micros += m,
                None => unknown_cost_recipes += 1,
            }
            if r.input_tokens.is_unknown() || r.output_tokens.is_unknown() {
                unknown_token_recipes += 1;
            }
            nodes
                .entry(r.node_id.clone())
                .or_default()
                .observe_recipe(r, None);
            wus.entry(r.work_unit_id.clone())
                .or_default()
                .observe_recipe(r, None);
            models
                .entry(r.model.resolved.clone())
                .or_default()
                .observe_recipe(r, None);
            roleplans
                .entry(r.role_plan_id.clone())
                .or_default()
                .observe_recipe(r, None);

            for s in &r.skills {
                skills
                    .entry(s.skill_id.clone())
                    .or_default()
                    .observe_recipe(r, Some(s.invocations));
            }
            for m in &r.mcps {
                mcps.entry(format!("{}:{}", m.server_name, m.tool_name))
                    .or_default()
                    .observe_recipe(r, Some(m.invocations));
            }
            for t in &r.tools {
                tools
                    .entry(t.tool_id.clone())
                    .or_default()
                    .observe_recipe(r, Some(t.invocations));
            }
        }

        for u in &uses {
            match u.kind {
                CapabilityKind::Skill => {
                    skills
                        .entry(u.capability_id.clone())
                        .or_default()
                        .observe_use(u);
                }
                CapabilityKind::Mcp => {
                    mcps.entry(u.capability_id.clone())
                        .or_default()
                        .observe_use(u);
                }
                CapabilityKind::Tool => {
                    tools
                        .entry(u.capability_id.clone())
                        .or_default()
                        .observe_use(u);
                }
                CapabilityKind::Model => {
                    models
                        .entry(u.capability_id.clone())
                        .or_default()
                        .observe_use(u);
                }
            }
        }

        let finalize_map = |map: BTreeMap<String, DimAccumulator>, rel: AssociationRelation| {
            map.into_iter()
                .map(|(k, acc)| acc.finalize(k, rel))
                .collect::<Vec<_>>()
        };

        Ok(TelemetryMetricsSummary {
            total_recipes: recipes.len(),
            total_capability_uses: uses.len(),
            known_cost_micros,
            unknown_cost_recipes,
            unknown_token_recipes,
            by_node: finalize_map(nodes, AssociationRelation::AssociatedWith),
            by_wu: finalize_map(wus, AssociationRelation::UsedIn),
            by_skill: finalize_map(skills, AssociationRelation::UsedIn),
            by_mcp: finalize_map(mcps, AssociationRelation::UsedIn),
            by_tool: finalize_map(tools, AssociationRelation::UsedIn),
            by_model: finalize_map(models, AssociationRelation::AssociatedWith),
            by_roleplan: finalize_map(roleplans, AssociationRelation::AssociatedWith),
        })
    }

    pub fn filter(
        repo_root: &Path,
        scope: TelemetryScope,
        id_filter: Option<&str>,
    ) -> Result<Vec<DimensionMetric>> {
        let summary = Self::project(repo_root)?;
        let list = match scope {
            TelemetryScope::All => summary
                .by_node
                .into_iter()
                .chain(summary.by_wu)
                .chain(summary.by_skill)
                .chain(summary.by_mcp)
                .chain(summary.by_tool)
                .chain(summary.by_model)
                .chain(summary.by_roleplan)
                .collect(),
            TelemetryScope::Node => summary.by_node,
            TelemetryScope::Wu => summary.by_wu,
            TelemetryScope::Skill => summary.by_skill,
            TelemetryScope::Mcp => summary.by_mcp,
            TelemetryScope::Tool => summary.by_tool,
            TelemetryScope::Model => summary.by_model,
            TelemetryScope::Roleplan => summary.by_roleplan,
        };
        Ok(match id_filter {
            Some(target) => list.into_iter().filter(|m| m.key == target).collect(),
            None => list,
        })
    }
}
