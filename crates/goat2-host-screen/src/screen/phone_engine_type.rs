//! `phone.type` for text the iOS Simulator driver has to paste, while the keyboard is closed.
//!
//! The driver taps the field, which opens the keyboard and may move the field. When its paste shows
//! no effect it holds the place it stored before that, where the keyboard's language key can be by
//! then: the hold opens the language menu, and nothing is typed. So GOAT taps the field itself, reads
//! the screen again and hands over the field at its new place.

use std::time::Duration;

use goat2_phone::{FieldIdentity, RefoundField};

use super::*;

/// How long the keyboard gets to open before each look.
const KEYBOARD_SETTLE: Duration = Duration::from_millis(500);
const MAX_LOOKS: usize = 3;

/// A refusal after the field was tapped: the tap was sent, the text was not.
fn after_tap(err: PhoneError) -> PhoneError {
    if err.effect() == Effect::Unknown {
        return err;
    }
    let message = format!(
        "The field was tapped, but no text was typed. {}",
        err.message()
    );
    err.with_sanitized_message(message)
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
    pub(super) async fn type_after_focus(
        &self,
        binding: &PhoneBinding,
        x: f64,
        y: f64,
        field: &FieldIdentity,
        text: String,
    ) -> Result<PhoneReply, PhoneError> {
        self.tap_point_after_cover_recheck(binding, x, y).await?;
        let (ref_id, snapshot_id) = self.field_after_tap(binding, field).await?;
        // A person or a curtain may have come in between.
        self.require_collab(&binding.device_id).map_err(after_tap)?;
        self.check_privacy_curtain(&binding.device_id)
            .map_err(after_tap)?;
        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::Fill {
                    ref_id: ref_id.clone(),
                    text,
                    snapshot_id: snapshot_id.clone(),
                },
            )
            .await;
        let mut reply = map_receipt(receipt, true).map_err(after_tap)?;
        // The refs the caller holds are older than this snapshot.
        if let Some(obj) = reply.value.as_object_mut() {
            obj.insert("refId".into(), json!(ref_id));
            if let Some(snapshot) = &snapshot_id {
                obj.insert("snapshotId".into(), json!(snapshot.as_str()));
            }
        }
        Ok(reply)
    }

    /// Reads the screen until the tapped field is clear of the keyboard.
    async fn field_after_tap(
        &self,
        binding: &PhoneBinding,
        field: &FieldIdentity,
    ) -> Result<(String, Option<SnapshotId>), PhoneError> {
        let mut last_bounds = None;
        for _ in 0..MAX_LOOKS {
            tokio::time::sleep(KEYBOARD_SETTLE).await;
            let seen = self.adapter.observe(Self::command_target(binding)).await;
            let snapshot_id = seen.snapshot_id.clone();
            map_receipt(seen, false).map_err(after_tap)?;
            match self
                .adapter
                .refind_field(&binding.device_id, snapshot_id.as_ref(), field)
            {
                RefoundField::Clear { ref_id } => return Ok((ref_id, snapshot_id)),
                RefoundField::KeysUnknown { ref_id, bounds } => {
                    if last_bounds.as_ref() == Some(&bounds) {
                        return Ok((ref_id, snapshot_id));
                    }
                    last_bounds = Some(bounds);
                }
                RefoundField::UnderKeyboard | RefoundField::Missing => last_bounds = None,
            }
        }
        Err(field_lost())
    }
}
