//! The models in the `initialize` answer of Grok 2.0.25 (npm 1.0.116), as the provider list reads them.
//! The rest of the handshake: tests/grok_2_0_25.rs.

use crate::agents::grok_model::offered_efforts;
use serde_json::Value;

#[test]
fn the_handshake_models_keep_their_names_and_efforts() {
    let answer = include_str!("../../tests/fixtures/grok_1_0_116_initialize.json");
    let initialize: Value = serde_json::from_str(answer).unwrap();
    assert_eq!(initialize["protocolVersion"], 1);
    assert_eq!(initialize["_meta"]["agentVersion"], "1.0.116");
    let state = initialize.pointer("/_meta/modelState");
    let models = crate::probe::grok::grok_models_from_model_state(state);
    let shown: Vec<(&str, &str)> = (models.iter())
        .map(|model| (model.slug.as_str(), model.name.as_str()))
        .collect();
    assert_eq!(shown, [("grok-4.6", "Grok 4.6"), ("grok-4.5", "Grok 4.5")]);
    let offered = |index: usize| {
        let model = initialize.pointer(&format!("/_meta/modelState/availableModels/{index}"));
        let mut efforts = offered_efforts(model.unwrap().get("_meta"));
        efforts.sort();
        efforts
    };
    assert_eq!(offered(0), ["high", "low", "medium", "xhigh"]);
    assert_eq!(offered(1), ["high", "low", "medium"]);
}
