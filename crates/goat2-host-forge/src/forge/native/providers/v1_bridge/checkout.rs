//! Checkout information (`apps/forge-helper/src/drivers/pr-reads.ts:17-22`).

use std::num::NonZeroU32;

use super::{Call, ProviderKind, V1Provider, V1Result, mapping};
use crate::forge::{ForgeError, checkout_info::CheckoutInfo};

/// Forgejo is the only provider in this bridge with a supported pull request head ref.
pub(crate) async fn checkout<P: V1Provider>(
    provider: &P,
    call: &Call,
    number: NonZeroU32,
) -> V1Result<CheckoutInfo> {
    if provider.kind() != ProviderKind::Forgejo {
        return Err(ForgeError::CheckoutUnsupported.into());
    }
    let detail = provider.change_request(call, number.get()).await?;
    let info = mapping::checkout_info(
        &call.repository,
        number.get(),
        &detail,
        &format!("refs/pull/{number}/head"),
    )?;
    let info: CheckoutInfo = serde_json::from_value(info).map_err(|_| ForgeError::Transport)?;
    if !info.valid_for(number) {
        return Err(ForgeError::Transport.into());
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::providers::v1_bridge::timeline::tests::{Fake, call};
    use serde_json::json;

    #[tokio::test]
    async fn validates_checkout_identity_and_head_ref() {
        let mut provider = Fake {
            first: json!({"number":1, "title":"A", "url":"https://example/a/b/pulls/1", "baseBranch":"main", "headBranch":"feature", "headSha":"abc"}),
            page: json!({}),
        };
        let number = NonZeroU32::new(1).unwrap();
        let result = checkout(&provider, &call(), number).await.unwrap();
        assert_eq!(result.head_ref, "refs/pull/1/head");
        provider.first["number"] = json!(2);
        assert!(matches!(
            checkout(&provider, &call(), number).await,
            Err(super::super::V1Error::Forge(ForgeError::Transport))
        ));
    }
}
