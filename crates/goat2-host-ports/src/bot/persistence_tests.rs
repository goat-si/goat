use super::*;
use serde_json::json;

fn provider() -> ServerProviderEntry {
    let mut entry: ServerProviderEntry = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/server_provider_entry/codex.json"
    ))
    .unwrap();
    entry.instance_id = "custom".into();
    entry.probe.models[0].slug = "chosen".into();
    let capabilities = entry.probe.models[0].capabilities.as_mut().unwrap();
    capabilities.option_descriptors = Some(
        serde_json::from_value(json!([
            {"type":"boolean","id":"persistenceMode","label":"Persistence"}
        ]))
        .unwrap(),
    );
    entry
}

fn pick(mode: bool) -> ModelSelection {
    serde_json::from_value(json!({"instanceId":"custom","model":"chosen","options":[
        {"id":"reasoningEffort","value":"high"},{"id":"persistenceMode","value":mode}
    ]}))
    .unwrap()
}

#[test]
fn persistence_disable_retains_ordinary_effort_with_stale_descriptors() {
    let mut entry = provider();
    entry.probe.models[0]
        .capabilities
        .as_mut()
        .unwrap()
        .option_descriptors = Some(vec![]);
    let off = pick(false);
    let list = std::slice::from_ref(&entry);
    assert_eq!(
        sanitize_selection_options_reporting_with(Some(list), &off, false),
        (off.clone(), vec![])
    );
    assert_eq!(
        resolve_selection(&entry.probe.models, &entry.driver, &off, false),
        Ok(off)
    );
}

#[test]
fn persistence_never_carries_a_disable_to_another_driver() {
    let mut entry = provider();
    entry.driver = "other".into();
    let (out, _) = sanitize_selection_options_reporting_with(Some(&[entry]), &pick(false), true);
    assert!(
        out.options
            .unwrap_or_default()
            .iter()
            .all(|o| o.id != "persistenceMode")
    );
}

#[test]
fn persistence_requires_exact_driver_instance_slug_and_boolean() {
    let mut entry = provider();
    let mut requested = pick(true);
    let check = |entry: &ServerProviderEntry, requested: &ModelSelection| {
        validate_persistence(Some(std::slice::from_ref(entry)), requested)
    };
    assert!(check(&entry, &requested).is_ok());
    assert!(validate_persistence(None, &requested).is_err());
    assert!(validate_persistence(None, &pick(false)).is_ok());
    requested.instance_id = "different".into();
    assert!(check(&entry, &requested).is_err());
    requested = pick(true);
    let original = entry.driver.clone();
    entry.driver = "other".into();
    assert!(check(&entry, &requested).is_err());
    entry.driver = original;
    entry.probe.models[0].aliases = Some(vec!["alias".into()]);
    requested.model = "alias".into();
    assert!(check(&entry, &requested).is_err());
    requested = pick(true);
    let mut malformed = requested.clone();
    malformed.options.as_mut().unwrap()[1].value =
        ProviderOptionSelectionValue::Text("true".into());
    assert!(check(&entry, &malformed).is_err());
    let mut duplicate = requested.clone();
    duplicate
        .options
        .as_mut()
        .unwrap()
        .push(pick(false).options.unwrap().pop().unwrap());
    assert!(check(&entry, &duplicate).is_err());
    let mut legacy = requested.clone();
    legacy.options = Some(vec![ProviderOptionSelection {
        id: "reasoningEffort".into(),
        value: ProviderOptionSelectionValue::Text("persistent".into()),
    }]);
    assert!(check(&entry, &legacy).is_ok());
    let capabilities = entry.probe.models[0].capabilities.as_mut().unwrap();
    capabilities.option_descriptors = Some(
        serde_json::from_value(json!([
            {"type":"select","id":"persistenceMode","label":"Persistence","options":[]}
        ]))
        .unwrap(),
    );
    assert!(check(&entry, &requested).is_err());
    assert!(check(&entry, &legacy).is_err());
}

#[test]
fn persistence_disable_overrides_legacy_effort_without_catalog() {
    let mut disabled = pick(false);
    disabled.options.as_mut().unwrap()[0].value =
        ProviderOptionSelectionValue::Text("persistent".into());
    assert_eq!(disabled.persistence_mode(), Some(false));
    assert_eq!(validate_persistence(None, &disabled), Ok(()));
}

#[test]
fn persistent_resolution_never_substitutes_or_trusts_stale_capabilities() {
    let mut entry = provider();
    let requested = pick(true);
    let resolve = |entry: &ServerProviderEntry| {
        resolve_selection(&entry.probe.models, &entry.driver, &requested, false)
    };
    assert_eq!(resolve(&entry), Ok(requested.clone()));
    entry.probe.models[0].slug = "different".into();
    entry.probe.models[0].aliases = Some(vec!["chosen".into()]);
    assert!(resolve(&entry).is_err());
    entry.probe.models[0].slug = "chosen".into();
    entry.probe.models[0].capabilities = None;
    assert!(resolve(&entry).is_err());
}
