//! `phone.type` for text the iOS Simulator driver has to paste, while the keyboard is closed.
//!
//! The driver taps the field, which opens the keyboard and may move the field. When its paste shows
//! no effect it holds the place it stored before that, where the keyboard's language key can be by
//! then: the hold opens the language menu, and nothing is typed. So GOAT has the field tapped first,
//! reads the screen again and hands over the field at its new place.

use std::time::Duration;

use goat2_phone::{FieldIdentity, RefoundField};

use super::*;

/// How long the keyboard gets to open before each look.
const KEYBOARD_SETTLE: Duration = Duration::from_millis(500);
const MAX_LOOKS: usize = 4;

/// A refusal after the field was tapped: the tap was sent, the text was not. The code and the next
/// step stay. The message does not, because it would say that nothing was sent.
fn after_tap(err: PhoneError) -> PhoneError {
    if err.effect() == Effect::Unknown {
        return err;
    }
    err.with_sanitized_message("The field was tapped, but no text was typed.".to_owned())
        .with_effect(Effect::Started)
}

fn field_lost() -> PhoneError {
    let token = SafeRefusalCode::parse_or_unknown("field_not_ready");
    PhoneError::new(
        "field_not_ready",
        "The field was tapped, but no text was typed: GOAT could not find it clear of the keyboard.",
        Effect::Started,
    )
    .with_next_step(
        "Call phone.observe(), then phone.type on the field's new ref. If the keyboard's language menu is open, tap outside it first.",
    )
    .with_raw_code(token.clone())
    .with_detail(token)
}

impl Goat2PhoneEngine {
    /// Types into the field `ref_id` of `snapshot_id` after a tap of its own. `None` when the driver
    /// refused that tap unsent: then the usual way decides.
    pub(super) async fn type_after_focus(
        &self,
        binding: &PhoneBinding,
        ref_id: &str,
        snapshot_id: Option<&SnapshotId>,
        field: &FieldIdentity,
        text: &str,
    ) -> Result<Option<PhoneReply>, PhoneError> {
        // By ref, so the driver checks that the element is still there.
        let tap = PhoneCommand::Tap {
            ref_id: ref_id.to_owned(),
            snapshot_id: snapshot_id.cloned(),
        };
        let tapped = self.adapter.act(Self::command_target(binding), tap).await;
        if tapped.verdict == CommandVerdict::Refused && tapped.effect == ActionEffect::NotSent {
            return Ok(None);
        }
        map_receipt(tapped, true)?;
        let (ref_id, snapshot_id) = self.field_after_tap(binding, field).await?;
        // A person or a curtain may have come in between.
        self.require_collab(&binding.device_id).map_err(after_tap)?;
        self.check_privacy_curtain(&binding.device_id)
            .map_err(after_tap)?;
        let mut reply = self
            .fill_ref(binding, &ref_id, Some(snapshot_id.clone()), text)
            .await
            .map_err(after_tap)?;
        // Nested, because a top-level snapshotId would become the one that plain refs belong to, and
        // the agent never saw this one.
        if let Some(obj) = reply.value.as_object_mut() {
            obj.remove("snapshotId");
            obj.insert(
                "typedInto".into(),
                json!({ "refId": ref_id, "snapshotId": snapshot_id.as_str() }),
            );
        }
        Ok(Some(reply))
    }

    /// Reads the screen until the tapped field is clear of the keyboard and stays in its place.
    async fn field_after_tap(
        &self,
        binding: &PhoneBinding,
        field: &FieldIdentity,
    ) -> Result<(String, SnapshotId), PhoneError> {
        let mut last_bounds = None;
        for _ in 0..MAX_LOOKS {
            tokio::time::sleep(KEYBOARD_SETTLE).await;
            let seen = self
                .adapter
                .observe_unshown(Self::command_target(binding))
                .await;
            let snapshot_id = seen.snapshot_id.clone();
            map_receipt(seen, false).map_err(after_tap)?;
            let place = self
                .adapter
                .refind_field(&binding.device_id, snapshot_id.as_ref(), field);
            match (place, snapshot_id) {
                (RefoundField::Clear { ref_id }, Some(snapshot)) => {
                    return Ok((ref_id, snapshot));
                }
                (RefoundField::LookAgain { ref_id, bounds }, Some(snapshot)) => {
                    if last_bounds == Some(bounds) {
                        return Ok((ref_id, snapshot));
                    }
                    last_bounds = Some(bounds);
                }
                (RefoundField::OtherApp, _) => {
                    return Err(after_tap(refusal("foreground_changed")));
                }
                _ => last_bounds = None,
            }
        }
        Err(field_lost())
    }
}
