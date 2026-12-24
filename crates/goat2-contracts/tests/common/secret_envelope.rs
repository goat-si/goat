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
        "machine_check_request" => super::roundtrip::<MachineCheckRequest>(value),
        "machine_check_reply" => super::roundtrip::<MachineCheckReply>(value),
        "secret_providers_request" => super::roundtrip::<SecretProvidersRequest>(value),
        "secret_providers_reply" => super::roundtrip::<SecretProvidersReply>(value),
        "one_password_account" => super::roundtrip::<OnePasswordAccount>(value),
        "secret_provider_test_result" => super::roundtrip::<SecretProviderTestResult>(value),
        "secret_provider_use_kind" => super::roundtrip::<SecretProviderUseKind>(value),
        "secret_provider_use" => super::roundtrip::<SecretProviderUse>(value),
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
        "machine_check_request" => codegen::schema_value::<MachineCheckRequest>(),
        "machine_check_reply" => codegen::schema_value::<MachineCheckReply>(),
        "secret_providers_request" => codegen::schema_value::<SecretProvidersRequest>(),
        "secret_providers_reply" => codegen::schema_value::<SecretProvidersReply>(),
        "one_password_account" => codegen::schema_value::<OnePasswordAccount>(),
        "secret_provider_test_result" => codegen::schema_value::<SecretProviderTestResult>(),
        "secret_provider_use_kind" => codegen::schema_value::<SecretProviderUseKind>(),
        "secret_provider_use" => codegen::schema_value::<SecretProviderUse>(),
        _ => panic!("unknown root {root}"),
    }
}
