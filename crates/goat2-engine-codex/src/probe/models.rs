//! The model catalog: model/list paging, the pinned `Model` shape and the mapping into GOAT's
//! provider models (labels, reasoning, service tiers and cyber access).

use super::*;

/// The catalog within the deadline: `None` when it passed; an error when Codex refused or
/// answered unreadably (v1 propagates it to the failure path; only the deadline makes the
/// catalog absent).
pub(super) struct ListedCatalog {
    pub(super) models: Vec<ServerProviderModel>,
    pub(super) hidden_slugs: std::collections::HashSet<String>,
}

pub(super) async fn deadline_models(
    conn: &Connection,
    deadline: Instant,
    redact: &Redactor,
) -> Result<Option<ListedCatalog>, String> {
    match timeout_at(deadline, all_models(conn, redact)).await {
        Ok(result) => result.map(Some),
        Err(_) => Ok(None),
    }
}

/// Read every model/list page against ModelListResponse.json. Allow extra fields, but reject the
/// whole catalog on a malformed entry, unknown enum or empty reasoning effort (client.ts:276-288).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub(super) struct ModelShape {
    id: String,
    model: String,
    display_name: String,
    description: String,
    hidden: bool,
    is_default: bool,
    default_reasoning_effort: ReasoningEffort,
    supported_reasoning_efforts: Vec<Obj<ReasoningEffortOptionShape>>,
    #[serde(default)]
    additional_speed_tiers: Vec<String>,
    availability_nux: Option<Obj<AvailabilityNuxShape>>,
    available_access_programs: Option<Obj<AccessProgramsShape>>,
    default_service_tier: Option<String>,
    #[serde(default)]
    input_modalities: Vec<InputModalityShape>,
    model_specialty: Option<String>,
    multi_agent_version: Option<MultiAgentVersionShape>,
    #[serde(default)]
    service_tiers: Vec<Obj<ServiceTierShape>>,
    #[serde(default)]
    supports_personality: bool,
    upgrade: Option<String>,
    upgrade_info: Option<Obj<UpgradeInfoShape>>,
}

/// `ReasoningEffort`: a non-empty string.
#[derive(Deserialize)]
#[serde(try_from = "String")]
pub(super) struct ReasoningEffort;

impl TryFrom<String> for ReasoningEffort {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty() {
            Err("an empty reasoning effort")
        } else {
            Ok(ReasoningEffort)
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub(super) struct ReasoningEffortOptionShape {
    description: String,
    reasoning_effort: ReasoningEffort,
}

#[derive(Deserialize)]
#[allow(dead_code)]
pub(super) struct AvailabilityNuxShape {
    message: String,
}

/// Non-empty string wrapper for forward-compatible extensible Codex enums: rejects non-strings
/// and empty strings, while allowing unknown future values without breaking `model/list`.
#[derive(Deserialize)]
#[serde(try_from = "String")]
pub(super) struct NonEmptyEnumToken;

impl TryFrom<String> for NonEmptyEnumToken {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.trim().is_empty() {
            Err("an empty enum token")
        } else {
            Ok(NonEmptyEnumToken)
        }
    }
}

#[derive(Deserialize)]
#[allow(dead_code)]
pub(super) struct AccessProgramsShape {
    cyber: Vec<NonEmptyEnumToken>,
}

type InputModalityShape = NonEmptyEnumToken;
type MultiAgentVersionShape = NonEmptyEnumToken;

#[derive(Deserialize)]
#[allow(dead_code)]
pub(super) struct ServiceTierShape {
    description: String,
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub(super) struct UpgradeInfoShape {
    migration_markdown: Option<String>,
    model: String,
    model_link: Option<String>,
    retirement_at: Option<i64>,
    upgrade_copy: Option<String>,
}

/// Each entry is checked as Codex sent it, then has an instance's private home replaced before
/// it is mapped (names are reformatted, so a later pass would miss it); a model whose id named
/// the home keeps the marker in its slug and is left out by `without_private_home`.
pub(super) async fn all_models(
    conn: &Connection,
    redact: &Redactor,
) -> Result<ListedCatalog, String> {
    read_catalog(conn, redact, None, false).await
}

pub(crate) const CODEX_MAX_AUDIO_ATTACHMENT_BYTES: u64 = 50 * 1024 * 1024;
pub(crate) const CODEX_MAX_INLINE_AUDIO_URL_BYTES: u64 = 8 * 1024 * 1024;
pub(crate) const CODEX_AUDIO_MIME_TYPES: [&str; 5] = [
    "audio/wav",
    "audio/mpeg",
    "audio/mp4",
    "audio/webm",
    "audio/ogg",
];

fn codex_audio_input_capabilities() -> goat2_contracts::AudioInputCapabilities {
    goat2_contracts::AudioInputCapabilities {
        max_bytes: CODEX_MAX_AUDIO_ATTACHMENT_BYTES,
        max_total_bytes: CODEX_MAX_AUDIO_ATTACHMENT_BYTES,
        mime_types: CODEX_AUDIO_MIME_TYPES.map(str::to_owned).into(),
    }
}

/// Persistence is an explicit opt-in. Audio is opportunistic and an inconclusive
/// catalog must not poison the session cache with a permanent negative.
pub(crate) async fn model_turn_capabilities(
    conn: &Connection,
    redact: &Redactor,
    slug: &str,
    deadline: Instant,
    check_persistence: bool,
    check_audio: bool,
) -> (bool, Option<bool>) {
    if !check_persistence && !check_audio {
        return (true, None);
    }
    let unknown = (!check_persistence, None);
    let Ok(catalog) = read_catalog(conn, redact, Some(deadline), false).await else {
        return unknown;
    };
    let mut matching = catalog.models.iter().filter(|m| m.slug == slug);
    let Some(model) = matching.next() else {
        return unknown;
    };
    if matching.next().is_some() {
        return unknown;
    }
    let caps = model.capabilities.as_ref();
    let persistent=!check_persistence || caps.and_then(|c|c.option_descriptors.as_deref()).unwrap_or_default().iter().any(|descriptor|{
        matches!(descriptor,ProviderOptionDescriptor::Boolean{id,..} if id==goat2_contracts::PERSISTENCE_MODE_OPTION)
    });
    (
        persistent,
        check_audio.then(|| caps.is_some_and(|c| c.audio_input.is_some())),
    )
}

pub(crate) async fn supports_audio_input(
    conn: &Connection,
    redact: &Redactor,
    slug: &str,
    deadline: Instant,
) -> Option<bool> {
    model_turn_capabilities(conn, redact, slug, deadline, false, true)
        .await
        .1
}

pub(super) async fn read_catalog(
    conn: &Connection,
    redact: &Redactor,
    deadline: Option<Instant>,
    explicit_null_cursor: bool,
) -> Result<ListedCatalog, String> {
    let mut models = Vec::new();
    let mut hidden_slugs = std::collections::HashSet::new();
    let mut cursor: Option<String> = None;
    const MAX_SESSION_PAGES: usize = 32;
    let mut seen = std::collections::HashSet::new();
    loop {
        let params = match &cursor {
            Some(c) => json!({ "cursor": c }),
            None if explicit_null_cursor => json!({ "cursor": Value::Null }),
            None => json!({}),
        };
        let page = if let Some(deadline) = deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || seen.len() >= MAX_SESSION_PAGES || !seen.insert(cursor.clone()) {
                return Err("model/list did not finish within its limits".into());
            }
            conn.optional_read("model/list", &params, left).await
        } else {
            conn.request_value("model/list", &params).await
        }
        .map_err(|e| format!("model/list: {e}"))?;
        let data = page
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| "model/list answered without data".to_string())?;
        // Every entry must match the pinned schema: a partial catalog is not a catalog.
        for entry in data {
            if deadline.is_some_and(|at| Instant::now() >= at) {
                return Err("model/list exceeded its deadline".into());
            }
            decodes_as::<ModelShape>(entry)
                .map_err(|e| format!("model/list answered an unreadable model: {e}"))?;
            let is_hidden = entry.get("hidden").and_then(Value::as_bool) == Some(true);
            let entry = redact.value(entry.clone());
            let parsed = model_from_codex(&entry)
                .ok_or_else(|| "model/list answered an unreadable model".to_string())?;
            if is_hidden {
                hidden_slugs.insert(parsed.slug.clone());
            }
            models.push(parsed);
        }
        cursor = match page.get("nextCursor") {
            None | Some(Value::Null) => None,
            Some(Value::String(c)) => (!c.is_empty()).then(|| c.clone()),
            Some(_) => return Err("model/list answered an unreadable nextCursor".into()),
        };
        if cursor.is_none() {
            return Ok(ListedCatalog {
                models,
                hidden_slugs,
            });
        }
    }
}

/// v1 `requestCodexChatGptModels`: Codex tailors the catalog to its client and refreshes it
/// online at startup; wait (bounded) for a `models_cache.json` newer than this process, then list
/// again.
pub(super) async fn chatgpt_models(
    conn: &Connection,
    codex_home: Option<&str>,
    spawned_at_ms: i64,
    deadline: Instant,
    redact: &Redactor,
) -> Result<Option<ListedCatalog>, String> {
    let Some(models) = deadline_models(conn, deadline, redact).await? else {
        return Ok(None);
    };
    let Some(home) = codex_home.filter(|h| !h.trim().is_empty()) else {
        return Ok(Some(models));
    };
    let cache = Path::new(home).join("models_cache.json");
    let refresh_until = deadline.min(Instant::now() + CATALOG_REFRESH_TIMEOUT);
    let mut last_stamp: Option<(Option<std::time::SystemTime>, u64)> = None;
    loop {
        let stamp = tokio::fs::metadata(&cache)
            .await
            .ok()
            .filter(|m| m.is_file())
            .map(|m| (m.modified().ok(), m.len()));
        if stamp.is_some() && stamp != last_stamp {
            last_stamp = stamp;
            let cache_path = cache.clone();
            let fetched = tokio::task::spawn_blocking(move || cache_fetched_at_ms(&cache_path))
                .await
                .ok()
                .flatten();
            if fetched.is_some_and(|at| at >= spawned_at_ms) {
                break;
            }
        }
        if Instant::now() + CATALOG_REFRESH_POLL > refresh_until {
            // v1: "Codex did not refresh its model catalog in time; using the cached catalog."
            return Ok(Some(models));
        }
        tokio::time::sleep(CATALOG_REFRESH_POLL).await;
    }
    Ok(Some(
        deadline_models(conn, deadline, redact)
            .await?
            .unwrap_or(models),
    ))
}

const MAX_MODELS_CACHE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
struct ModelsCacheFetchedAt {
    fetched_at: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct CachedModelLimits {
    pub(super) context_window: Option<u64>,
    pub(super) auto_compact_token_limit: Option<u64>,
}

impl CachedModelLimits {
    pub(super) fn effective_context_window(self) -> Option<u64> {
        self.context_window.or(self.auto_compact_token_limit)
    }
}

fn positive_safe_token_limit(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .filter(|&n| n > 0 && n <= goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER)
}

fn read_bounded_bytes(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_MODELS_CACHE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_MODELS_CACHE_BYTES {
        return None;
    }
    Some(bytes)
}

pub(super) fn cache_fetched_at_ms(path: &Path) -> Option<i64> {
    let bytes = read_bounded_bytes(path)?;
    let parsed: ModelsCacheFetchedAt = serde_json::from_slice(&bytes).ok()?;
    parse_rfc3339_ms(parsed.fetched_at.as_deref()?)
}

/// Read per-slug `context_window` and `auto_compact_token_limit` from Codex's
/// `models_cache.json`, degrading gracefully if the file is missing, oversized, or corrupt.
pub(super) fn cache_model_limits(
    path: &Path,
) -> std::collections::HashMap<String, CachedModelLimits> {
    let Some(bytes) = read_bounded_bytes(path) else {
        return std::collections::HashMap::new();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return std::collections::HashMap::new();
    };
    let Some(models) = value.get("models").and_then(Value::as_array) else {
        return std::collections::HashMap::new();
    };
    let mut out: std::collections::HashMap<String, CachedModelLimits> =
        std::collections::HashMap::new();
    for entry in models {
        let Some(slug) = entry
            .get("slug")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let context_window = entry
            .get("context_window")
            .and_then(positive_safe_token_limit);
        let auto_compact_token_limit = entry
            .get("auto_compact_token_limit")
            .and_then(positive_safe_token_limit);
        if context_window.is_none() && auto_compact_token_limit.is_none() {
            continue;
        }
        let slot = out.entry(slug.to_owned()).or_default();
        if context_window.is_some() {
            slot.context_window = context_window;
        }
        if auto_compact_token_limit.is_some() {
            slot.auto_compact_token_limit = auto_compact_token_limit;
        }
    }
    out
}

pub(super) fn apply_cached_model_limits(
    models: &mut [ServerProviderModel],
    limits: &std::collections::HashMap<String, CachedModelLimits>,
) {
    if limits.is_empty() {
        return;
    }
    for model in models {
        if model
            .capabilities
            .as_ref()
            .and_then(|c| c.context_window_tokens)
            .is_some()
        {
            continue;
        }
        if let Some(tokens) = limits
            .get(&model.slug)
            .and_then(|l| l.effective_context_window())
        {
            model
                .capabilities
                .get_or_insert_with(ModelCapabilities::default)
                .context_window_tokens = Some(tokens);
        }
    }
}

fn is_fast_service_tier_id(id: &str) -> bool {
    let id = id.trim();
    id.eq_ignore_ascii_case("fast")
        || id.eq_ignore_ascii_case("ultrafast")
        || id.eq_ignore_ascii_case("priority")
}

fn is_fast_speed_tier_id(id: &str) -> bool {
    let id = id.trim();
    id.eq_ignore_ascii_case("fast") || id.eq_ignore_ascii_case("ultrafast")
}

pub(super) const REASONING_LABELS: [(&str, &str); 9] = [
    ("none", "None"),
    ("minimal", "Minimal"),
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra High"),
    ("max", "Max"),
    ("ultra", "Ultra"),
    ("persistent", "Persistent"),
];
pub(super) const DEFAULT_SERVICE_TIER: &str = "default";

pub(super) fn label_for(table: &[(&str, &str)], id: &str) -> String {
    table
        .iter()
        .find(|(k, _)| *k == id)
        .map_or_else(|| id.to_string(), |(_, v)| (*v).to_string())
}

pub(super) fn model_family(slug: &str) -> &str {
    if slug.starts_with("openai.gpt-") {
        &slug["openai.".len()..]
    } else {
        slug
    }
}

/// v1 `formatCodexModelName`: leading "gpt" -> "GPT", every "-x" -> "-X".
pub fn format_model_name(name: &str) -> String {
    let name = match name.get(..3) {
        Some(prefix) if prefix.eq_ignore_ascii_case("gpt") => format!("GPT{}", &name[3..]),
        _ => name.to_string(),
    };
    let mut out = String::with_capacity(name.len());
    let mut after_dash = false;
    for c in name.chars() {
        if after_dash && c.is_ascii_lowercase() {
            out.push(c.to_ascii_uppercase());
        } else {
            out.push(c);
        }
        after_dash = c == '-';
    }
    out
}

pub(super) fn choice(
    id: &str,
    label: String,
    description: Option<String>,
    is_default: bool,
) -> ProviderOptionChoice {
    ProviderOptionChoice {
        id: id.to_string(),
        label,
        description,
        is_default: is_default.then_some(true),
    }
}

pub(super) fn select(
    id: &str,
    label: &str,
    options: Vec<ProviderOptionChoice>,
    current: Option<String>,
) -> ProviderOptionDescriptor {
    ProviderOptionDescriptor::Select {
        id: id.into(),
        label: label.into(),
        description: None,
        options,
        current_value: current,
        prompt_injected_values: None,
        role: None,
    }
}

/// v1 `parseCodexModelListResponse` + `mapCodexModelCapabilities` for one model/list entry.
pub fn model_from_codex(model: &Value) -> Option<ServerProviderModel> {
    let slug = model.get("model")?.as_str()?.to_string();
    let display = model
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or(&slug)
        .to_string();
    let mut descriptors = Vec::new();
    // v1 codexDefaultReasoningEffortOverride: gpt-6-astra defaults to medium.
    let default_effort = if model_family(&slug) == "gpt-6-astra" {
        Some("medium")
    } else {
        model.get("defaultReasoningEffort").and_then(Value::as_str)
    };
    let mut efforts: Vec<&str> = model
        .get("supportedReasoningEfforts")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|e| e.get("reasoningEffort").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let persistent = efforts.contains(&"persistent");
    efforts.retain(|effort| *effort != "persistent");
    if !efforts.is_empty() {
        let current = efforts
            .iter()
            .find(|e| Some(**e) == default_effort)
            .map(|e| e.to_string());
        let options = efforts
            .iter()
            .map(|e| {
                choice(
                    e,
                    label_for(&REASONING_LABELS, e),
                    None,
                    Some(*e) == default_effort,
                )
            })
            .collect();
        descriptors.push(select("reasoningEffort", "Reasoning", options, current));
    }
    if persistent {
        descriptors.push(ProviderOptionDescriptor::Boolean {
            id: goat2_contracts::PERSISTENCE_MODE_OPTION.into(),
            label: "Persistence mode".into(),
            description: None,
            current_value: None,
        });
    }
    let tiers: Vec<(String, String, String)> =
        match model.get("serviceTiers").and_then(Value::as_array) {
            Some(t) if !t.is_empty() => t
                .iter()
                .filter_map(|t| {
                    Some((
                        t.get("id")?.as_str()?.to_string(),
                        t.get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        t.get("description")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    ))
                })
                .collect(),
            _ => model
                .get("additionalSpeedTiers")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(|id| {
                            (
                                id.to_string(),
                                if id == "fast" {
                                    "Fast".into()
                                } else {
                                    id.to_string()
                                },
                                String::new(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };
    if !tiers.is_empty() {
        let catalog_default = model
            .get("defaultServiceTier")
            .and_then(Value::as_str)
            .filter(|d| tiers.iter().any(|(id, _, _)| id == d));
        let default_tier = catalog_default.unwrap_or(DEFAULT_SERVICE_TIER).to_string();
        let mut options = vec![choice(
            DEFAULT_SERVICE_TIER,
            "Standard".into(),
            None,
            default_tier == DEFAULT_SERVICE_TIER,
        )];
        for (id, name, description) in &tiers {
            let description = if id == "ultrafast" {
                "Even faster, more expensive".to_string()
            } else {
                description.clone()
            };
            options.push(choice(
                id,
                name.clone(),
                (!description.is_empty()).then_some(description),
                *id == default_tier,
            ));
        }
        descriptors.push(select(
            "serviceTier",
            "Service Tier",
            options,
            Some(default_tier),
        ));
    }
    let programs: Vec<&str> = model
        .pointer("/availableAccessPrograms/cyber")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter(|p| matches!(*p, "standard" | "daybreakBlue" | "daybreakRed"))
                .collect()
        })
        .unwrap_or_default();
    if !programs.is_empty() {
        let has_standard = programs.contains(&"standard");
        let default_program = if has_standard {
            "standard"
        } else {
            programs[0]
        };
        let listed: Vec<&str> = if has_standard {
            programs.clone()
        } else {
            std::iter::once("standard")
                .chain(programs.iter().copied())
                .collect()
        };
        let labels = [
            ("standard", "Standard"),
            ("daybreakBlue", "Daybreak Blue"),
            ("daybreakRed", "Daybreak Red"),
        ];
        let options = listed
            .iter()
            .map(|p| choice(p, label_for(&labels, p), None, *p == default_program))
            .collect();
        descriptors.push(select(
            "cyberAccessProgram",
            "Cyber Access",
            options,
            Some(default_program.to_string()),
        ));
    }
    let input_modalities = model
        .get("inputModalities")
        .and_then(Value::as_array)
        .map(|items| {
            let mut image = None;
            let mut audio = None;
            let mut video = None;
            let mut pdf = None;
            for item in items.iter().filter_map(Value::as_str) {
                match item.to_ascii_lowercase().as_str() {
                    "image" => image = Some(true),
                    "audio" => audio = Some(true),
                    "video" => video = Some(true),
                    "pdf" => pdf = Some(true),
                    _ => {}
                }
            }
            goat2_contracts::ModelInputModalities {
                image,
                audio,
                video,
                pdf,
            }
        })
        .filter(|m| m.image.is_some() || m.audio.is_some() || m.video.is_some() || m.pdf.is_some());
    let context_window_tokens = ["contextWindow", "contextWindowTokens", "maxContextWindow"]
        .into_iter()
        .find_map(|key| model.get(key).and_then(positive_safe_token_limit));
    let max_output_tokens = ["maxOutputTokens", "maxCompletionTokens"]
        .into_iter()
        .find_map(|key| model.get(key).and_then(positive_safe_token_limit));
    let supports_multi_agent = model
        .get("multiAgentVersion")
        .and_then(Value::as_str)
        .and_then(|v| {
            let lower = v.trim().to_ascii_lowercase();
            if lower == "disabled" {
                Some(false)
            } else if let Some(num) = lower.strip_prefix('v')
                && !num.is_empty()
                && num.bytes().all(|b| b.is_ascii_digit())
                && num.parse::<u32>().is_ok_and(|n| n >= 1)
            {
                Some(true)
            } else {
                None
            }
        });
    let supports_reasoning = (!efforts.is_empty() || persistent).then_some(true);
    let has_fast_service_tier = tiers.iter().any(|(id, _, _)| is_fast_service_tier_id(id));
    let has_fast_speed_tier = model
        .get("additionalSpeedTiers")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .any(is_fast_speed_tier_id)
        });
    let supports_fast_mode = (has_fast_service_tier || has_fast_speed_tier).then_some(true);
    let upgrade_info = model.get("upgradeInfo");
    let retirement_at = upgrade_info
        .and_then(|u| u.get("retirementAt"))
        .and_then(|v| {
            v.as_str()
                .map(str::to_owned)
                .or_else(|| v.as_i64().map(|ts| ts.to_string()))
        });
    let upgrade_target_slug = upgrade_info
        .and_then(|u| u.get("model"))
        .and_then(Value::as_str)
        .or_else(|| model.get("upgrade").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mut parsed = ServerProviderModel {
        slug,
        name: format_model_name(&display),
        short_name: None,
        sub_provider: None,
        aliases: None,
        badge: None,
        is_custom: false,
        is_default: model
            .get("isDefault")
            .and_then(Value::as_bool)
            .filter(|d| *d),
        is_legacy: None,
        supports_text_generation: None,
        capabilities: Some(ModelCapabilities {
            option_descriptors: Some(descriptors),
            video_input: None,
            audio_input: input_modalities
                .as_ref()
                .filter(|m| m.audio == Some(true))
                .map(|_| codex_audio_input_capabilities()),
            context_window_tokens,
            max_output_tokens,
            input_modalities,
            output_modalities: None,
            supports_reasoning,
            supports_adaptive_thinking: None,
            supports_fast_mode,
            supports_web_search: None,
            supports_multi_agent,
            retirement_at,
            upgrade_target_slug,
        }),
    };
    goat2_engine_api::service_tier_policy::filter_provider_model(&mut parsed, DEFAULT_SERVICE_TIER);
    Some(parsed)
}

// `preferred_default` and `apply_dynamic_legacy` live in `model_selection.rs`.

pub(super) fn map_descriptors(
    models: Vec<ServerProviderModel>,
    mut update: impl FnMut(
        Vec<ProviderOptionDescriptor>,
        &ServerProviderModel,
    ) -> Vec<ProviderOptionDescriptor>,
) -> Vec<ServerProviderModel> {
    models
        .into_iter()
        .map(|mut model| {
            if let Some(descriptors) = model
                .capabilities
                .as_mut()
                .and_then(|c| c.option_descriptors.take())
            {
                let updated = update(descriptors, &model);
                if let Some(c) = model.capabilities.as_mut() {
                    c.option_descriptors = Some(updated);
                }
            }
            model
        })
        .collect()
}

pub(super) fn with_select_default(
    models: Vec<ServerProviderModel>,
    descriptor_id: &str,
    pick: impl Fn(&[ProviderOptionChoice]) -> Option<String>,
) -> Vec<ServerProviderModel> {
    map_descriptors(models, |descriptors, _| {
        descriptors
            .into_iter()
            .map(|descriptor| match descriptor {
                ProviderOptionDescriptor::Select {
                    id,
                    label,
                    description,
                    options,
                    current_value,
                    prompt_injected_values,
                    role,
                } if id == descriptor_id => {
                    let Some(value) = pick(&options) else {
                        return ProviderOptionDescriptor::Select {
                            id,
                            label,
                            description,
                            options,
                            current_value,
                            prompt_injected_values,
                            role,
                        };
                    };
                    let options = options
                        .into_iter()
                        .map(|mut o| {
                            o.is_default = (o.id == value).then_some(true);
                            o
                        })
                        .collect();
                    ProviderOptionDescriptor::Select {
                        id,
                        label,
                        description,
                        options,
                        current_value: Some(value),
                        prompt_injected_values,
                        role,
                    }
                }
                other => other,
            })
            .collect()
    })
}

pub(super) fn configured_service_tier(
    models: Vec<ServerProviderModel>,
    tier: Option<&str>,
) -> Vec<ServerProviderModel> {
    let Some(tier) = tier.filter(|t| !t.is_empty()) else {
        return models;
    };
    let models = with_select_default(models, "serviceTier", |options| {
        options
            .iter()
            .find(|o| o.id == tier || (tier == "fast" && o.id == "priority"))
            .map(|o| o.id.clone())
    });
    models
        .into_iter()
        .map(|mut model| {
            goat2_engine_api::service_tier_policy::filter_provider_model(
                &mut model,
                DEFAULT_SERVICE_TIER,
            );
            model
        })
        .collect()
}

/// v1 `CodexCyberAccessConfig` (CodexProvider.ts:97-107): `daybreak` and
/// `features.api_key_cyber_access_programs`, each absent, null or a boolean; other fields tolerated.
#[derive(Deserialize)]
pub(super) struct CyberAccessConfig {
    #[serde(default)]
    daybreak: Option<bool>,
    #[serde(default)]
    features: Option<Obj<CyberAccessFeatures>>,
}

#[derive(Deserialize)]
pub(super) struct CyberAccessFeatures {
    #[serde(default)]
    api_key_cyber_access_programs: Option<bool>,
}

/// v1 `applyConfiguredCodexCyberAccess` with the snapshot's daybreak and API-key program flags
/// (CodexProvider.ts:603-608).
pub(super) fn configured_cyber_access(
    models: Vec<ServerProviderModel>,
    account: &AccountResponse,
    config: Option<&Value>,
) -> Vec<ServerProviderModel> {
    // v1 decodeCodexCyberAccessConfig (CodexProvider.ts:97-107): the two fields are decoded
    // together; a mistyped one drops both (daybreak off, programs not ruled out), as v1 does at
    // CodexProvider.ts:603-617.
    let cyber = config.and_then(|c| {
        serde_json::from_value::<Obj<CyberAccessConfig>>(c.clone())
            .ok()
            .map(|Obj(c)| c)
    });
    let daybreak: Option<bool> =
        config.map(|_| cyber.as_ref().and_then(|c| c.daybreak) == Some(true));
    let programs_unavailable = account.account_type() == Some("apiKey")
        && (config.is_none()
            || cyber
                .as_ref()
                .and_then(|c| c.features.as_ref())
                .and_then(|Obj(f)| f.api_key_cyber_access_programs)
                == Some(false));
    let offered = map_descriptors(models, |descriptors, model| {
        descriptors
            .into_iter()
            .filter_map(|descriptor| match descriptor {
                ProviderOptionDescriptor::Select { ref id, .. } if id == "cyberAccessProgram" => {
                    if model.is_custom || programs_unavailable {
                        return None;
                    }
                    if daybreak.is_some() {
                        return Some(descriptor);
                    }
                    let ProviderOptionDescriptor::Select {
                        id,
                        label,
                        description,
                        options,
                        prompt_injected_values,
                        role,
                        ..
                    } = descriptor
                    else {
                        unreachable!()
                    };
                    let options = options
                        .into_iter()
                        .map(|mut o| {
                            o.is_default = None;
                            o
                        })
                        .collect();
                    Some(ProviderOptionDescriptor::Select {
                        id,
                        label,
                        description,
                        options,
                        current_value: None,
                        prompt_injected_values,
                        role,
                    })
                }
                other => Some(other),
            })
            .collect()
    });
    if daybreak != Some(true) {
        return offered;
    }
    with_select_default(offered, "cyberAccessProgram", |options| {
        ["daybreakBlue", "daybreakRed"]
            .iter()
            .find(|p| options.iter().any(|o| o.id == **p))
            .map(|p| (*p).to_string())
    })
}
