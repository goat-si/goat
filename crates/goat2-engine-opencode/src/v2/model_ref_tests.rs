use std::collections::HashSet;

use super::{model_ref, same_model};
use goat2_contracts::ModelSelection;
use serde_json::json;

fn selection(model: &str, variant: &str) -> ModelSelection {
    serde_json::from_value(
        json!({"instanceId":"instance","model":model,"options":[{"id":"variant","value":variant}]}),
    )
    .unwrap()
}

#[test]
fn parses_provider_model_and_filters_variants() {
    let selection = selection(" provider/model/sub ", "high");
    let parsed = model_ref(&selection, None).unwrap();
    assert_eq!(
        serde_json::to_value(&parsed).unwrap(),
        json!({"providerID":"provider","id":"model/sub","variant":"high"})
    );
    let listed = HashSet::from(["low".to_owned()]);
    assert_eq!(model_ref(&selection, Some(&listed)).unwrap().variant, None);
    assert!(
        model_ref(&super::tests::selection("p/m", "goat:default"), None)
            .unwrap()
            .variant
            .is_none()
    );
    for invalid in ["provider", "/model", "provider/"] {
        assert!(model_ref(&super::tests::selection(invalid, "high"), None).is_none());
    }
}

#[test]
fn default_variant_matches_absent_variant() {
    let absent = model_ref(&selection("p/m", "goat:default"), None).unwrap();
    let default = model_ref(&selection("p/m", "default"), None).unwrap();
    assert!(same_model(&absent, Some(&default)));
    assert!(!same_model(&absent, None));
}
