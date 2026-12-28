//! `phone.type` for text the iOS Simulator driver cannot confirm in one go (#7409, `keyed_text` in
//! `goat2-phone`).
//!
//! The driver fills in the first piece, which replaces what the field holds. Every further piece is
//! typed behind it, and only after a look that shows all text so far in the same field of the same app.
//! A piece never goes out on the word of the previous call alone: the field may have lost the focus,
//! or the app may keep less text.

use std::time::Duration;

use goat2_phone::{TypedField, find_typed_text};

use super::*;

/// The cell time one more piece takes: a look at the screen and its keys.
const PIECE_TIME: Duration = Duration::from_secs(1);
/// How long a field gets to show what was typed before the next look.
const TEXT_SETTLE: Duration = Duration::from_millis(250);
const MAX_LOOKS: usize = 4;

/// A refusal after the first piece. The code and the next step stay. The message does not, because it
/// would say that nothing was sent.
fn after_first_piece(err: PhoneError) -> PhoneError {
    if err.effect() == Effect::Unknown {
        return err;
    }
    err.with_sanitized_message("Only the beginning of the text was typed.".to_owned())
        .with_effect(Effect::Started)
}

fn not_confirmed() -> PhoneError {
    let token = SafeRefusalCode::parse_or_unknown("text_not_confirmed");
    PhoneError::new(
        "text_not_confirmed",
        "Text was typed, but the field does not show it as typed, so GOAT stopped.",
        Effect::Started,
    )
    .with_next_step(
        "Call phone.observe() and compare the field: the app may shorten, format or correct text, or the field lost the focus. phone.type on its new ref replaces what it holds.",
    )
    .with_raw_code(token.clone())
    .with_detail(token)
}

impl Goat2PhoneEngine {
    /// The pieces to type `text` in on this device, or `None` when one fill does.
    pub(super) fn long_text_pieces<'a>(
        &self,
        device_id: &str,
        text: &'a str,
    ) -> Option<Vec<&'a str>> {
        let platform = self.adapter.cached_device_platform(device_id);
        (platform == Some(goat2_phone::Platform::IosSimulator))
            .then(|| goat2_phone::keyed_pieces(text))
            .flatten()
    }

    pub(super) async fn type_long_text(
        &self,
        binding: &PhoneBinding,
        ref_id: &str,
        snapshot_id: Option<SnapshotId>,
        text: &str,
        pieces: &[&str],
    ) -> Result<PhoneReply, PhoneError> {
        let (Some(epoch), Some((first, rest))) = (binding.control_epoch, pieces.split_first())
        else {
            return self.fill_ref(binding, ref_id, snapshot_id, text).await;
        };
        let device_id = &binding.device_id;
        let more = u32::try_from(rest.len()).unwrap_or(u32::MAX);
        let needed = super::budget::VIRTUAL_INPUT_BUDGET + PIECE_TIME.saturating_mul(more);
        if goat2_phone::input_time_left().is_some_and(|left| left < needed) {
            return Err(refusal("deadline_exceeded").with_next_step(
                "Nothing was typed: long text takes about one second for every 24 characters. Type it in a cell of its own with a higher limits.cellWallMs.",
            ));
        }
        // The app the field was seen in. The text goes to this one or stops.
        let app = self
            .adapter
            .last_foreground_bundle(device_id)
            .ok_or_else(|| refusal("no_active_snapshot"))?;
        self.fill_ref(binding, ref_id, snapshot_id, first).await?;

        let mut field = None;
        let mut typed = first.len();
        for piece in rest {
            let seen = self.typed_so_far(binding, &text[..typed], &app, field.as_ref());
            let seen = seen.await?;
            if !seen.exact {
                return Err(not_confirmed());
            }
            field = Some(seen);
            let sent = self
                .adapter
                .send_text_to_app(device_id, epoch, piece, &app)
                .await
                .map_err(|err| after_first_piece(map_adapter_error(&err, Effect::NotSent)))?;
            match sent {
                ActionEffect::Done => typed += piece.len(),
                ActionEffect::NotSent => return Err(not_confirmed()),
                ActionEffect::Unknown => return Err(unknown_phone_error("unknown_action_effect")),
            }
        }
        let verified = self
            .typed_so_far(binding, text, &app, field.as_ref())
            .await?
            .exact;
        Ok(PhoneReply {
            value: json!({
                "method": "phone.type",
                "verdict": if verified { "confirmed" } else { "delivered" },
                "refId": ref_id,
                "screenVerified": verified,
                "pieces": pieces.len(),
            }),
            effect: Effect::Started,
            image: None,
        })
    }

    /// Reads the screen until `field` of `app` shows `typed`. The first look, right after the driver
    /// filled the field, finds out which one it is.
    async fn typed_so_far(
        &self,
        binding: &PhoneBinding,
        typed: &str,
        app: &str,
        field: Option<&TypedField>,
    ) -> Result<TypedField, PhoneError> {
        let device_id = &binding.device_id;
        for look in 0..MAX_LOOKS {
            if look > 0 {
                tokio::time::sleep(TEXT_SETTLE).await;
            }
            let seen = self
                .adapter
                .observe_unshown(Self::command_target(binding))
                .await;
            let seen = map_receipt(seen, false).map_err(after_first_piece)?.value;
            // A person or a curtain may have come in between.
            self.require_collab(device_id).map_err(after_first_piece)?;
            self.check_privacy_curtain(device_id)
                .map_err(after_first_piece)?;
            if self.adapter.last_foreground_bundle(device_id).as_deref() != Some(app) {
                return Err(after_first_piece(refusal("foreground_changed")));
            }
            if let Some(shown) = find_typed_text(&seen, typed, field) {
                return Ok(shown);
            }
        }
        Err(not_confirmed())
    }
}
