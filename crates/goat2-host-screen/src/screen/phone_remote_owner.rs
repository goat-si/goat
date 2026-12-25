//! Owner-side admission and execution for remote Phone Use (`serve_remote_phone_call`).

use super::*;

/// What the owning host knows about its own phones for a remote call.
#[async_trait]
pub trait RemotePhoneOwner: Send + Sync {
    /// The owner's device service's class of `device_id` (its own row; unknown fails closed).
    async fn device_class(&self, device_id: &str) -> RemoteDeviceClass;

    /// The simulator or emulator a remote `bind` without a `deviceId` (`auto`) gets: never a
    /// physical phone. None when none is booted.
    async fn default_virtual_device(&self) -> Option<String>;

    /// This host's Phone Use skill is turned off in its Settings (the cell gate of its own threads).
    fn phone_use_disabled(&self) -> bool;
}

/// Who asks: the Pen-proved peer and its calling thread there.
#[derive(Debug, Clone)]
pub struct RemotePhoneCaller {
    pub node_id: String,
    pub thread_id: ThreadId,
}

impl RemotePhoneCaller {
    /// The calling thread's id is a plain id (`[A-Za-z0-9_.-]`, 1 to 128 bytes), so the owner's lease
    /// owner `screen-cell:peer:<node>:<thread>` can never alias one of the owner's own threads.
    fn valid(&self) -> bool {
        let id = self.thread_id.as_str();
        (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    }

    /// The thread the owner's engine sees: one per remote caller, so control leases (owner
    /// `screen-cell:<thread>`) never mix with this host's threads or another caller's. No card has it,
    /// so the owner's agent device access host default applies.
    pub fn owner_thread(&self) -> ThreadId {
        ThreadId::new(format!("peer:{}:{}", self.node_id, self.thread_id.as_str()))
    }
}

fn refused(code: &str, message: &str, effect: RemotePhoneEffect) -> RemotePhoneOutcome {
    RemotePhoneOutcome::Refused {
        code: code.to_owned(),
        message: message.to_owned(),
        next_step: None,
        effect,
        raw_code: None,
        detail: None,
        recovery_action: None,
        retry_after_ms: None,
    }
}

/// Why a remote call may not use `class`; None when it may.
fn class_refusal(class: RemoteDeviceClass) -> Option<RemotePhoneOutcome> {
    match class {
        RemoteDeviceClass::Virtual
        | RemoteDeviceClass::Physical {
            remote_allowed: true,
        } => None,
        RemoteDeviceClass::Physical {
            remote_allowed: false,
        } => Some(refused(
            "remote_physical_phone_refused",
            "This machine lets agents on other machines use its simulators and emulators only; its owner has not allowed remote agents on physical phones. Pass a simulator or emulator deviceId.",
            RemotePhoneEffect::NotSent,
        )),
        RemoteDeviceClass::Unknown => Some(refused(
            "device_not_found",
            "This machine's device service does not list that phone; nothing was sent.",
            RemotePhoneEffect::NotSent,
        )),
    }
}

fn live_refusal(reason: &'static str, effect: RemotePhoneEffect) -> RemotePhoneOutcome {
    let message = match reason {
        "live_access_off" => {
            "This machine does not share its devices with other machines (Remote access: Off)."
        }
        "live_access_view_only" => {
            "This machine lets other machines watch its devices but not control them (Remote access: View)."
        }
        _ => "Remote access to this machine's devices changed during the call; observe again.",
    };
    refused(reason, message, effect)
}

/// Runs one remote phone call on the owning host. Order: shape and caller id, this host's live
/// access fence and Phone Use switch, the phone the call acts on (a remote `auto` bind picks a
/// simulator or emulator only) and the physical phone rule for every method, live access
/// (`devices` at the method's level) admitted right before this host's own engine runs (agent
/// device access, pause, read-only and emergency stop), then the ticket again for a read.
pub async fn serve_remote_phone_call(
    engine: &dyn PhoneEngine,
    owner: &dyn RemotePhoneOwner,
    fence: Option<&LiveAccessFence>,
    caller: &RemotePhoneCaller,
    mut request: RemotePhoneRequest,
) -> RemotePhoneOutcome {
    if let Err(bad) = request.validate() {
        return refused(
            bad.reason(),
            "The remote phone request is malformed; nothing was run.",
            RemotePhoneEffect::NotSent,
        );
    }
    if !caller.valid() {
        return refused(
            "remote_phone_bad_caller",
            "The calling thread id is not a plain id; nothing was run.",
            RemotePhoneEffect::NotSent,
        );
    }
    let Some(fence) = fence else {
        return refused(
            "remote_phone_unavailable",
            "This machine does not enforce remote live access, so it serves no remote phone calls.",
            RemotePhoneEffect::NotSent,
        );
    };
    if owner.phone_use_disabled() {
        return refused(
            "skill_disabled",
            "Phone Use is turned off on this machine.",
            RemotePhoneEffect::NotSent,
        );
    }
    let method = request.method;
    if let Some(need) = method.need()
        && let Err(denied) = fence.admit(LiveAccessSurface::Devices, need)
    {
        return live_refusal(denied.reason(), RemotePhoneEffect::NotSent);
    }
    let thread = caller.owner_thread();
    let own_lease_owner = format!("screen-cell:{}", thread.as_str());
    let target = if method == RemotePhoneMethod::Bind {
        match request
            .args
            .get("deviceId")
            .and_then(Value::as_str)
            .map(str::trim)
        {
            Some(id) if !id.is_empty() && id != "auto" => Some(id.to_owned()),
            _ => {
                let Some(id) = owner.default_virtual_device().await else {
                    return refused(
                        "device_not_found",
                        "No iOS Simulator or Android emulator is booted on this machine; boot one or pass its deviceId.",
                        RemotePhoneEffect::NotSent,
                    );
                };
                request.args.insert("deviceId".into(), json!(id));
                Some(id)
            }
        }
    } else {
        request.device_id.clone()
    };
    if let Some(device_id) = target.as_deref()
        && let Some(refusal) = class_refusal(owner.device_class(device_id).await)
    {
        return refusal;
    }
    let mut control_epoch = request.control_epoch;
    if needs_own_lease(method) {
        let lease = match target.as_deref() {
            Some(device_id) => engine.control_lease(device_id).await,
            None => None,
        };
        match lease {
            Some(lease)
                if lease.control_epoch > 0
                    && lease.owner.as_deref() == Some(own_lease_owner.as_str()) =>
            {
                control_epoch = Some(lease.control_epoch);
            }
            _ => {
                return refused(
                    "control_not_held",
                    "Take control of this phone first: call phone.claimControl() on it.",
                    RemotePhoneEffect::NotSent,
                );
            }
        }
    }
    let ticket = match method.need() {
        Some(need) => match fence.admit(LiveAccessSurface::Devices, need) {
            Ok(ticket) => Some(ticket),
            Err(denied) => return live_refusal(denied.reason(), RemotePhoneEffect::NotSent),
        },
        None => None,
    };
    let timeout = std::time::Duration::from_millis(u64::from(request.timeout_ms));
    let ctx = PhoneCallCtx {
        thread,
        run_id: RunId::new(format!("remote-phone:{}", caller.node_id)),
        turn_id: "remote-phone".into(),
        cell_id: "remote-phone".into(),
        call_id: 0,
        binding: request.device_id.clone().map(|device_id| PhoneBinding {
            device_id,
            control_epoch,
            host: None,
        }),
        target_ref: None,
        limits: AppLimits {
            tree_bytes: request.tree_bytes,
            return_bytes: request.return_bytes,
            image_bytes: request.image_bytes,
        },
        deadline: tokio::time::Instant::now() + timeout,
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };
    // A log and a setting that is only read are data of the phone, although they need control.
    let returns_data = match method {
        RemotePhoneMethod::Syslog => true,
        RemotePhoneMethod::Dnd | RemotePhoneMethod::Voiceover => {
            request.args.get("enabled").is_none_or(Value::is_null)
        }
        _ => !method.is_input(),
    };
    let args = Value::Object(request.args);
    let result = engine.call(ctx, cell_method(method), args).await;
    let mut reply = match result {
        Ok(reply) => reply,
        Err(error) => return error_to_wire(&error),
    };
    if method == RemotePhoneMethod::Bind {
        let bound = reply.value.get("deviceId").and_then(Value::as_str);
        let class = match bound {
            Some(id) => owner.device_class(id).await,
            None => RemoteDeviceClass::Unknown,
        };
        if let Some(refusal) = class_refusal(class) {
            return refusal;
        }
    }
    strip_foreign_leases(&mut reply.value, &own_lease_owner);
    if let Some(ticket) = ticket.as_ref()
        && let Err(denied) = ticket.check()
        && returns_data
    {
        return live_refusal(denied.reason(), RemotePhoneEffect::NotSent);
    }
    let image = reply.image.take().map(|image| RemotePhoneImage {
        image_ref: image.image_ref,
        mime_type: image.mime_type.to_owned(),
        data: base64::engine::general_purpose::STANDARD.encode(&image.bytes),
    });
    RemotePhoneOutcome::Ok {
        value: reply.value,
        effect: effect_to_wire(reply.effect),
        image,
    }
}

fn needs_own_lease(method: RemotePhoneMethod) -> bool {
    matches!(
        method,
        RemotePhoneMethod::Tap
            | RemotePhoneMethod::Type
            | RemotePhoneMethod::Swipe
            | RemotePhoneMethod::Press
            | RemotePhoneMethod::PressKey
            | RemotePhoneMethod::OpenApp
            | RemotePhoneMethod::Batch
            | RemotePhoneMethod::Dnd
            | RemotePhoneMethod::Voiceover
    )
}

fn strip_foreign_leases(value: &mut Value, own_owner: &str) {
    let strip = |entry: &mut Value| {
        if let Some(obj) = entry.as_object_mut()
            && obj.get("owner").and_then(Value::as_str) != Some(own_owner)
        {
            obj.remove("owner");
            obj.remove("controlEpoch");
            obj.remove("control_epoch");
        }
    };
    if let Some(control) = value.get_mut("control") {
        strip(control);
    }
    match value.get_mut("locks") {
        Some(Value::Array(items)) => items.iter_mut().for_each(strip),
        Some(Value::Object(map)) => map.values_mut().for_each(strip),
        _ => {}
    }
}

fn error_to_wire(error: &PhoneError) -> RemotePhoneOutcome {
    RemotePhoneOutcome::Refused {
        code: error.code().to_owned(),
        message: error.message().to_owned(),
        next_step: error.next_step().map(str::to_owned),
        effect: effect_to_wire(error.effect()),
        raw_code: error.raw_code().map(|c| c.as_str().to_owned()),
        detail: error.detail().map(|c| c.as_str().to_owned()),
        recovery_action: error.recovery_action().map(str::to_owned),
        retry_after_ms: error.retry_after_ms(),
    }
}

/// The cell reply for the owner's answer.
pub(super) fn outcome_reply(outcome: RemotePhoneOutcome) -> Result<PhoneReply, PhoneError> {
    match outcome {
        RemotePhoneOutcome::Ok {
            value,
            effect,
            image,
        } => {
            let effect = effect_from_wire(effect);
            let image = match image {
                None => None,
                Some(image) => Some(image_from_wire(image).ok_or_else(|| {
                    PhoneError::new(
                        "invalid_image",
                        "The other machine returned a screenshot this host cannot read.",
                        effect,
                    )
                })?),
            };
            Ok(PhoneReply {
                value,
                effect,
                image,
            })
        }
        RemotePhoneOutcome::Refused {
            code,
            message: _,
            next_step: _,
            effect,
            raw_code,
            detail,
            recovery_action,
            retry_after_ms,
        } => {
            let code_static = intern_token(&code).unwrap_or("remote_phone_refused");
            let (message, next_step) = refusal_text(code_static);
            let mut error = PhoneError::new(code_static, message, effect_from_wire(effect))
                .with_raw_code(SafeRefusalCode::parse_or_unknown(
                    raw_code.as_deref().unwrap_or(&code),
                ));
            if let Some(step) = next_step {
                error = error.with_next_step(step);
            }
            if let Some(detail) = detail {
                error = error.with_detail(SafeRefusalCode::parse_or_unknown(&detail));
            }
            if let Some(action) = recovery_action.as_deref().and_then(intern_token) {
                error = error.with_recovery_action(action);
            }
            if let Some(ms) = retry_after_ms {
                error = error.with_retry_after_ms(ms);
            }
            Err(error)
        }
    }
}

fn image_from_wire(image: RemotePhoneImage) -> Option<AppImage> {
    let mime_type = APP_IMAGE_MIME_TYPES
        .iter()
        .copied()
        .find(|m| *m == image.mime_type)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(image.data.as_bytes())
        .ok()?;
    let image = AppImage {
        image_ref: image.image_ref,
        mime_type,
        bytes,
    };
    image.well_formed().then_some(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_assert_keeps_the_condition_it_names_across_machines() {
        for condition in ["text", "gone", "label", "foreground_bundle"] {
            let error = PhoneError::new("assertion_failed", "Not shown.", Effect::NotSent)
                .with_detail(SafeRefusalCode::parse_or_unknown(condition));
            let local = error.detail().map(|d| d.as_str().to_owned());
            assert_eq!(local.as_deref(), Some(condition));
            let far = outcome_reply(error_to_wire(&error)).unwrap_err();
            assert_eq!(far.code(), "assertion_failed");
            assert_eq!(far.detail().map(|d| d.as_str().to_owned()), local);
            assert!(far.nothing_sent());
        }
    }
}
