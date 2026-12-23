use super::model_price_and_context;

#[test]
fn known_ids_carry_price_and_context_and_unknown_ids_carry_none() {
    let (price, _) = model_price_and_context("claude-sonnet-4-5@20250929");
    assert!(price.is_some_and(|usd| usd > 0.0), "dated alias is priced");
    let (_, ctx) = model_price_and_context("claude-opus-5-5");
    assert_eq!(ctx, Some(1_000_000));
    assert_eq!(model_price_and_context("no-such-model-xyz"), (None, None));
}
