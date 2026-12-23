use goat2_contracts::*;
use serde_json::Value;

pub(super) fn decode(root: &str, value: Value) -> Result<Value, String> {
    match root {
        "secret_envelope_meta" => super::roundtrip::<SecretEnvelopeMeta>(value),
        "secret_intake_offer" => super::roundtrip::<SecretIntakeOffer>(value),
        "sealed_secret_envelope" => super::roundtrip::<SealedSecretEnvelope>(value),
        "secret_receipt_outcome" => super::roundtrip::<SecretReceiptOutcome>(value),
        "secret_receipt" => super::roundtrip::<SecretReceipt>(value),
        "secret_route_trust_kind" => super::roundtrip::<SecretRouteTrustKind>(value),
        "secret_route_trust" => super::roundtrip::<SecretRouteTrust>(value),
        "vault_skip_reason" => super::roundtrip::<VaultSkipReason>(value),
        "vault_choice_summary" => super::roundtrip::<VaultChoiceSummary>(value),
        "secret_intake_reply" => super::roundtrip::<SecretIntakeReply>(value),
        "remote_vault_item_kind" => super::roundtrip::<RemoteVaultItemKind>(value),
        "remote_vault_item" => super::roundtrip::<RemoteVaultItem>(value),
        "remote_vault_reply" => super::roundtrip::<RemoteVaultReply>(value),
        "remote_vault_action" => super::roundtrip::<RemoteVaultAction>(value),
        _ => panic!("unknown root {root}"),
    }
}

pub(super) fn schema(root: &str) -> Value {
    match root {
        "secret_envelope_meta" => codegen::schema_value::<SecretEnvelopeMeta>(),
        "secret_intake_offer" => codegen::schema_value::<SecretIntakeOffer>(),
        "sealed_secret_envelope" => codegen::schema_value::<SealedSecretEnvelope>(),
        "secret_receipt_outcome" => codegen::schema_value::<SecretReceiptOutcome>(),
        "secret_receipt" => codegen::schema_value::<SecretReceipt>(),
        "secret_route_trust_kind" => codegen::schema_value::<SecretRouteTrustKind>(),
        "secret_route_trust" => codegen::schema_value::<SecretRouteTrust>(),
        "vault_skip_reason" => codegen::schema_value::<VaultSkipReason>(),
        "vault_choice_summary" => codegen::schema_value::<VaultChoiceSummary>(),
        "secret_intake_reply" => codegen::schema_value::<SecretIntakeReply>(),
        "remote_vault_item_kind" => codegen::schema_value::<RemoteVaultItemKind>(),
        "remote_vault_item" => codegen::schema_value::<RemoteVaultItem>(),
        "remote_vault_reply" => codegen::schema_value::<RemoteVaultReply>(),
        "remote_vault_action" => codegen::schema_value::<RemoteVaultAction>(),
        _ => panic!("unknown root {root}"),
    }
}
