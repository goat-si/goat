//! Host-side viewport QR decoding and zero-knowledge TOTP enrollment into Vault logins.
//!
//! Decodes `otpauth://totp/...` QR codes directly from host-captured viewport image bytes and seals
//! the resulting [AuthenticatorSetup] into a new or existing Vault login (or `TotpOnly` item)
//! without ever exposing the QR image, `otpauth://` URI, or base32 seed to agent transcripts.

use goat2_contracts::{
    ManagedSecretEntry, SecretPlaintext, SecretScope, VaultAgentAccessPolicy, VaultAuditAction,
    VaultItemKind,
};
use zeroize::{Zeroize, Zeroizing};

use super::envelope::Format;
use super::for_agent::AgentVaultError;
use super::items::{LoginPayload, VaultItem, VaultPayload};
use super::password_gen::{PasswordGenerationSpec, generate_password};
use super::{
    Content, MAX_MANAGED_SECRET_NAME_UTF16, ManagedSecretsVault, NewEntry, SealedEntry, VaultError,
    blocking, managed_record, saved_for_origin, saved_site, validate_domain, validate_id,
    validate_name,
};
use crate::authenticator::{Algorithm, AuthenticatorSetup, Digits, parse_setup_key};
use crate::requests::normalize_secret_origin;

/// Maximum encoded viewport image size accepted for host-side QR decoding (16 MiB).
pub const MAX_VIEWPORT_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum pixel dimension along either axis to prevent memory exhaustion on malformed images.
pub const MAX_VIEWPORT_DIMENSION: u32 = 8192;

/// Fixed-message errors for viewport QR TOTP enrollment. Never quotes QR payloads or seeds.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TotpEnrollError<E = std::convert::Infallible> {
    #[error("Viewport image is empty or exceeds the maximum supported size.")]
    ImageTooLarge,
    #[error("Viewport image could not be decoded.")]
    InvalidImage,
    #[error("No valid otpauth://totp QR code was found in the viewport.")]
    NoTotpQrFound,
    #[error("Multiple distinct otpauth://totp QR codes were found in the viewport.")]
    MultipleTotpQrFound,
    #[error("TOTP is already configured on this Vault login; pass replace: true to overwrite it.")]
    AlreadyConfigured,
    #[error("A valid https or localhost site origin is required for TOTP enrollment.")]
    InvalidOrigin,
    #[error("Target login is bound to a different site than the current browser tab.")]
    OriginMismatch,
    #[error("The owner never shares this Vault item with agents.")]
    NeverShared,
    #[error("TOTP enrollment only applies to login or totp_only Vault items.")]
    UnsupportedKind,
    #[error("Multiple saved logins match that site; pass id or name to select one.")]
    AmbiguousLogin,
    #[error("{0}")]
    InvalidRequest(&'static str),
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error("Operation aborted before commit.")]
    Aborted(E),
}

impl<E> TotpEnrollError<E> {
    pub fn code(&self) -> &'static str {
        match self {
            Self::ImageTooLarge => "image_too_large",
            Self::InvalidImage => "invalid_image",
            Self::NoTotpQrFound => "no_totp_qr_found",
            Self::MultipleTotpQrFound => "multiple_totp_qr_found",
            Self::AlreadyConfigured => "totp_already_configured",
            Self::InvalidOrigin => "invalid_origin",
            Self::OriginMismatch => "site_mismatch",
            Self::NeverShared => "secret_never_shared",
            Self::UnsupportedKind => "vault_item_refused",
            Self::AmbiguousLogin => "ambiguous_login",
            Self::InvalidRequest(_) => "invalid_totp_enroll_request",
            Self::Vault(err) => err.kind(),
            Self::Aborted(_) => "aborted",
        }
    }
}

/// Target selection for host-side viewport QR TOTP enrollment.
#[derive(Debug, Clone, Default)]
pub struct TotpEnrollTarget {
    /// Existing Vault item id (when enrolling into an existing login by id).
    pub id: Option<String>,
    /// Existing or new Vault item name.
    pub name: Option<String>,
    /// Live canonical origin of the browser tab whose viewport was captured.
    pub site_origin: String,
    /// Optional username when creating a new login on enrollment.
    pub username: Option<String>,
    /// Optional declarative password generation spec when creating a new login on enrollment.
    pub generate_password: Option<PasswordGenerationSpec>,
    /// Must be explicitly `true` to overwrite an already-configured TOTP setup.
    pub replace: bool,
}

/// Safe metadata-only summary returned after enrolling TOTP. Contains zero secret material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TotpEnrollmentSummary {
    pub entry: ManagedSecretEntry,
    pub created: bool,
    pub replaced: bool,
    pub algorithm: Algorithm,
    pub digits: Digits,
    pub period: u64,
    pub generated_password: bool,
}

/// Decoded TOTP configuration extracted from a viewport QR image. `Debug` is redacted.
pub struct DecodedTotpQr {
    pub setup: AuthenticatorSetup,
}

impl std::fmt::Debug for DecodedTotpQr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DecodedTotpQr(<redacted>)")
    }
}

fn zeroize_dynamic_image(img: &mut image::DynamicImage) {
    match img {
        image::DynamicImage::ImageLuma8(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageLumaA8(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageRgb8(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageRgba8(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageLuma16(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageLumaA16(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageRgb16(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageRgba16(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageRgb32F(buf) => {
            for sample in buf.as_mut().iter_mut() {
                *sample = 0.0;
            }
        }
        image::DynamicImage::ImageRgba32F(buf) => {
            for sample in buf.as_mut().iter_mut() {
                *sample = 0.0;
            }
        }
        _ => {}
    }
}

/// Decodes an `otpauth://totp/...` QR code from raw PNG/JPEG/WebP viewport image bytes.
///
/// Intermediate grayscale pixel buffers and decoded QR payload strings are explicitly zeroized
/// before returning. Fails closed if zero or multiple distinct `otpauth://totp/...` setups appear.
pub fn decode_totp_qr_from_image(
    image_bytes: &[u8],
) -> Result<DecodedTotpQr, TotpEnrollError<std::convert::Infallible>> {
    if image_bytes.is_empty() || image_bytes.len() > MAX_VIEWPORT_IMAGE_BYTES {
        return Err(TotpEnrollError::ImageTooLarge);
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(image_bytes))
        .with_guessed_format()
        .map_err(|_| TotpEnrollError::InvalidImage)?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| TotpEnrollError::InvalidImage)?;
    if width == 0
        || height == 0
        || width > MAX_VIEWPORT_DIMENSION
        || height > MAX_VIEWPORT_DIMENSION
    {
        return Err(TotpEnrollError::InvalidImage);
    }
    let mut decoded = image::ImageReader::new(std::io::Cursor::new(image_bytes))
        .with_guessed_format()
        .map_err(|_| TotpEnrollError::InvalidImage)?
        .decode()
        .map_err(|_| TotpEnrollError::InvalidImage)?;

    let luma = decoded.to_luma8();
    zeroize_dynamic_image(&mut decoded);
    drop(decoded);
    let (w, h) = (luma.width() as usize, luma.height() as usize);
    let raw_pixels = Zeroizing::new(luma.into_raw());
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| {
        raw_pixels.get(y * w + x).copied().unwrap_or(255)
    });
    let grids = prepared.detect_grids();

    let mut found: Option<AuthenticatorSetup> = None;
    for grid in grids {
        let mut content = Zeroizing::new(Vec::<u8>::new());
        if grid.decode_to(&mut *content).is_err() {
            continue;
        }
        let Ok(decoded_text) = std::str::from_utf8(&content) else {
            continue;
        };
        let trimmed = decoded_text.trim();
        if !trimmed
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("otpauth:"))
        {
            continue;
        }
        let Some(setup) = parse_setup_key(trimmed) else {
            continue;
        };
        match &found {
            None => found = Some(setup),
            Some(existing) if *existing == setup => {}
            Some(_) => return Err(TotpEnrollError::MultipleTotpQrFound),
        }
    }

    let setup = found.ok_or(TotpEnrollError::NoTotpQrFound)?;
    Ok(DecodedTotpQr { setup })
}

impl ManagedSecretsVault {
    /// Decodes an `otpauth://totp/...` QR code from host-captured viewport image bytes and enrolls
    /// it atomically into an existing or new Vault login under a single vault lock.
    pub fn enroll_totp_from_viewport_for_agent<E>(
        &self,
        image_bytes: &[u8],
        target: TotpEnrollTarget,
        before_commit: impl Fn() -> Result<(), E>,
    ) -> Result<TotpEnrollmentSummary, TotpEnrollError<E>> {
        let origin =
            normalize_secret_origin(&target.site_origin).ok_or(TotpEnrollError::InvalidOrigin)?;
        let decoded = decode_totp_qr_from_image(image_bytes).map_err(|err| match err {
            TotpEnrollError::ImageTooLarge => TotpEnrollError::ImageTooLarge,
            TotpEnrollError::InvalidImage => TotpEnrollError::InvalidImage,
            TotpEnrollError::NoTotpQrFound => TotpEnrollError::NoTotpQrFound,
            TotpEnrollError::MultipleTotpQrFound => TotpEnrollError::MultipleTotpQrFound,
            TotpEnrollError::AlreadyConfigured => TotpEnrollError::AlreadyConfigured,
            TotpEnrollError::InvalidOrigin => TotpEnrollError::InvalidOrigin,
            TotpEnrollError::OriginMismatch => TotpEnrollError::OriginMismatch,
            TotpEnrollError::NeverShared => TotpEnrollError::NeverShared,
            TotpEnrollError::UnsupportedKind => TotpEnrollError::UnsupportedKind,
            TotpEnrollError::AmbiguousLogin => TotpEnrollError::AmbiguousLogin,
            TotpEnrollError::InvalidRequest(msg) => TotpEnrollError::InvalidRequest(msg),
            TotpEnrollError::Vault(v) => TotpEnrollError::Vault(v),
            TotpEnrollError::Aborted(never) => match never {},
        })?;
        self.enroll_totp_setup_for_agent(decoded.setup, origin, target, before_commit)
    }

    fn enroll_totp_setup_for_agent<E>(
        &self,
        setup: AuthenticatorSetup,
        origin: String,
        target: TotpEnrollTarget,
        before_commit: impl Fn() -> Result<(), E>,
    ) -> Result<TotpEnrollmentSummary, TotpEnrollError<E>> {
        let algorithm = setup.algorithm;
        let digits = setup.digits;
        let period = setup.period;

        let validated_id = target.id.as_deref().map(validate_id).transpose()?;
        let validated_name = target.name.as_deref().map(validate_name).transpose()?;
        validate_domain(Some(&origin))?;

        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            let held = self.core.hold()?;
            before_commit().map_err(TotpEnrollError::Aborted)?;
            let mut index = self.read_index()?;
            let existing_pos = locate_totp_target(
                &index.entries,
                validated_id.as_deref(),
                validated_name.as_deref(),
                &origin,
            )?;

            if let Some(pos) = existing_pos {
                if target.generate_password.is_some() {
                    return Err(TotpEnrollError::InvalidRequest(
                        "generate cannot be passed when enrolling TOTP into an existing Vault login; use secret.update to rotate passwords.",
                    ));
                }
                let before = index.clone();
                let entry = &mut index.entries[pos];
                let record = managed_record(entry);
                let mut unlocked = self.core.unlock_to_write(&held)?;
                let SealedEntry::Item(mut item) = self.open_entry_sealed(&unlocked, entry)? else {
                    return Err(TotpEnrollError::UnsupportedKind);
                };
                if item.access == Some(VaultAgentAccessPolicy::NeverShare) {
                    return Err(TotpEnrollError::NeverShared);
                }
                if matches!(item.access, Some(VaultAgentAccessPolicy::Unknown(_))) {
                    return Err(TotpEnrollError::UnsupportedKind);
                }
                if !saved_for_origin(item.domain.as_deref(), &origin) {
                    return Err(TotpEnrollError::OriginMismatch);
                }
                let replaced = match &mut item.payload {
                    VaultPayload::Login(login) => {
                        let had_totp = login.totp.is_some();
                        if had_totp && !target.replace {
                            return Err(TotpEnrollError::AlreadyConfigured);
                        }
                        login.totp = Some(setup);
                        had_totp
                    }
                    VaultPayload::TotpOnly(existing) => {
                        if !target.replace {
                            return Err(TotpEnrollError::AlreadyConfigured);
                        }
                        *existing = setup;
                        true
                    }
                    _ => return Err(TotpEnrollError::UnsupportedKind),
                };
                let checked = (*item).checked()?;
                before_commit().map_err(TotpEnrollError::Aborted)?;
                entry.vault = Some(checked.summary());
                entry.rotated_at = Some(goat2_engine_api::rfc3339_ms((self.clock)()));
                let plain = checked.to_plain()?;
                unlocked.allow_items()?;
                let updated = entry.clone();
                unlocked.replace_record(
                    Format::Item,
                    &record,
                    plain.as_slice(),
                    || self.write_index(&index),
                    || self.put_index_back(&before),
                )?;
                self.record_change(VaultAuditAction::Changed, &updated.id);
                return Ok(TotpEnrollmentSummary {
                    entry: updated,
                    created: false,
                    replaced,
                    algorithm,
                    digits,
                    period,
                    generated_password: false,
                });
            }

            if validated_id.is_some() {
                return Err(VaultError::NotFound.into());
            }

            let host = origin.split_once("://").map_or(origin.as_str(), |(_, h)| h);
            let name = validated_name
                .unwrap_or_else(|| host.chars().take(MAX_MANAGED_SECRET_NAME_UTF16).collect());
            let (payload, generated_password) = match (target.username, target.generate_password) {
                (username, Some(gen_spec)) => {
                    let password = generate_password(&gen_spec).map_err(|_| {
                        TotpEnrollError::InvalidRequest(
                            "generate rules are invalid or unsatisfiable.",
                        )
                    })?;
                    (
                        VaultPayload::Login(LoginPayload {
                            username: SecretPlaintext::new(username.unwrap_or_default()),
                            password,
                            totp: Some(setup),
                            previous_passwords: Vec::new(),
                            custom_fields: Vec::new(),
                        }),
                        true,
                    )
                }
                (Some(_), None) => {
                    return Err(TotpEnrollError::InvalidRequest(
                        "Creating a new login during TOTP enrollment with username requires generate; omit username to create a standalone TOTP item.",
                    ));
                }
                (None, None) => (VaultPayload::TotpOnly(setup), false),
            };

            let item = VaultItem {
                name,
                domain: Some(origin),
                access: None,
                payload,
            }
            .checked()?;
            let (item_name, item_domain) = (item.name.clone(), item.domain.clone());
            let created = self
                .add_held_checked(
                    &held,
                    NewEntry {
                        name: item_name,
                        scope: SecretScope::Global,
                        domain: item_domain,
                        description: None,
                        content: Content::Item(item),
                    },
                    before_commit,
                )
                .map_err(|err| match err {
                    AgentVaultError::Vault(v) => TotpEnrollError::Vault(v),
                    AgentVaultError::NeverShared => TotpEnrollError::NeverShared,
                    AgentVaultError::OtherSite | AgentVaultError::SiteBindingImmutable => {
                        TotpEnrollError::OriginMismatch
                    }
                    AgentVaultError::Aborted(e) => TotpEnrollError::Aborted(e),
                    _ => TotpEnrollError::Vault(VaultError::Refused),
                })?;

            Ok(TotpEnrollmentSummary {
                entry: created,
                created: true,
                replaced: false,
                algorithm,
                digits,
                period,
                generated_password,
            })
        })
    }
}

fn locate_totp_target<E>(
    entries: &[ManagedSecretEntry],
    id: Option<&str>,
    name: Option<&str>,
    origin: &str,
) -> Result<Option<usize>, TotpEnrollError<E>> {
    if let Some(id) = id {
        return Ok(entries.iter().position(|e| e.id == id));
    }
    let is_totp_capable = |entry: &ManagedSecretEntry| {
        matches!(
            entry.vault.as_ref().and_then(|v| v.item_kind.as_ref()),
            Some(VaultItemKind::Login | VaultItemKind::TotpOnly)
        )
    };
    if let Some(name) = name {
        let matches: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                is_totp_capable(e)
                    && e.name.eq_ignore_ascii_case(name)
                    && saved_site(e.domain.as_deref()).as_deref() == Some(origin)
            })
            .map(|(i, _)| i)
            .collect();
        return match matches.as_slice() {
            [] => {
                // Also detect a same-name login bound to another site so we fail with OriginMismatch
                // rather than silently creating a duplicate or leaking across origins.
                let wrong_site = entries
                    .iter()
                    .enumerate()
                    .find(|(_, e)| is_totp_capable(e) && e.name.eq_ignore_ascii_case(name))
                    .map(|(i, _)| i);
                Ok(wrong_site)
            }
            [only] => Ok(Some(*only)),
            _ => Err(TotpEnrollError::AmbiguousLogin),
        };
    }
    let site_matches: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            is_totp_capable(e) && saved_site(e.domain.as_deref()).as_deref() == Some(origin)
        })
        .map(|(i, _)| i)
        .collect();
    match site_matches.as_slice() {
        [] => Ok(None),
        [only] => Ok(Some(*only)),
        _ => Err(TotpEnrollError::AmbiguousLogin),
    }
}

#[cfg(test)]
mod tests {
    use goat2_contracts::HostSecret;
    use image::{GrayImage, ImageFormat, Luma};
    use qrcode::QrCode;

    use super::super::tests::{fixed_clock, open_env_key};
    use super::*;

    fn render_qr_png(payload: &str) -> Vec<u8> {
        let code = QrCode::new(payload.as_bytes()).unwrap();
        let modules = code.width();
        let quiet = 4usize;
        let scale = 6usize;
        let dim = (modules + quiet * 2) * scale;
        let mut img = GrayImage::from_pixel(dim as u32, dim as u32, Luma([255u8]));
        for y in 0..modules {
            for x in 0..modules {
                if code[(x, y)] == qrcode::Color::Dark {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            img.put_pixel(
                                ((x + quiet) * scale + dx) as u32,
                                ((y + quiet) * scale + dy) as u32,
                                Luma([0u8]),
                            );
                        }
                    }
                }
            }
        }
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn enrolls_totp_from_viewport_qr_into_existing_login_and_requires_replace_on_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let vault = open_env_key(dir.path(), fixed_clock(1_764_637_200_000).0);
        let entry = vault
            .create_item(
                SecretScope::Global,
                None,
                VaultItem {
                    name: "GitHub".into(),
                    domain: Some("https://github.com".into()),
                    access: None,
                    payload: VaultPayload::Login(LoginPayload {
                        username: "alice".into(),
                        password: "initial-password-1".into(),
                        totp: None,
                        previous_passwords: Vec::new(),
                        custom_fields: Vec::new(),
                    }),
                },
            )
            .unwrap();

        let qr1 = render_qr_png(
            "otpauth://totp/GitHub:alice?secret=JBSWY3DPEHPK3PXP&issuer=GitHub&algorithm=SHA1&digits=6&period=30",
        );
        let qr2 = render_qr_png(
            "otpauth://totp/GitHub:alice?secret=GEZDGNBVGY3TQOJQ&issuer=GitHub&algorithm=SHA256&digits=8&period=60",
        );

        // Wrong origin is refused before touching the login.
        let wrong_origin = vault.enroll_totp_from_viewport_for_agent(
            &qr1,
            TotpEnrollTarget {
                id: Some(entry.id.clone()),
                site_origin: "https://evil.example".into(),
                ..Default::default()
            },
            || Ok::<(), ()>(()),
        );
        assert_eq!(wrong_origin.unwrap_err(), TotpEnrollError::OriginMismatch);

        // First enrollment succeeds without replace.
        let enrolled = vault
            .enroll_totp_from_viewport_for_agent(
                &qr1,
                TotpEnrollTarget {
                    id: Some(entry.id.clone()),
                    site_origin: "https://github.com".into(),
                    ..Default::default()
                },
                || Ok::<(), ()>(()),
            )
            .unwrap();
        assert!(!enrolled.created);
        assert!(!enrolled.replaced);
        assert_eq!(enrolled.algorithm, Algorithm::Sha1);
        assert_eq!(enrolled.digits, Digits::Six);
        assert_eq!(enrolled.period, 30);
        assert!(enrolled.entry.vault.as_ref().unwrap().has_totp);

        // Overwriting an existing TOTP without replace: true is refused.
        let refused = vault.enroll_totp_from_viewport_for_agent(
            &qr2,
            TotpEnrollTarget {
                id: Some(entry.id.clone()),
                site_origin: "https://github.com".into(),
                replace: false,
                ..Default::default()
            },
            || Ok::<(), ()>(()),
        );
        assert_eq!(refused.unwrap_err(), TotpEnrollError::AlreadyConfigured);

        // Explicit replace: true overwrites TOTP cleanly.
        let replaced = vault
            .enroll_totp_from_viewport_for_agent(
                &qr2,
                TotpEnrollTarget {
                    id: Some(entry.id.clone()),
                    site_origin: "https://github.com".into(),
                    replace: true,
                    ..Default::default()
                },
                || Ok::<(), ()>(()),
            )
            .unwrap();
        assert!(replaced.replaced);
        assert_eq!(replaced.algorithm, Algorithm::Sha256);
        assert_eq!(replaced.digits, Digits::Eight);
        assert_eq!(replaced.period, 60);

        let (code, _) = vault.current_code(&entry.id).unwrap();
        assert_eq!(code.as_str().len(), 8);
    }

    #[test]
    fn enrolls_totp_into_new_login_and_rejects_non_totp_or_never_share() {
        let dir = tempfile::tempdir().unwrap();
        let vault = open_env_key(dir.path(), fixed_clock(1_764_637_200_000).0);

        let url_qr = render_qr_png("https://example.com/not-a-totp-qr");
        assert_eq!(
            decode_totp_qr_from_image(&url_qr).unwrap_err(),
            TotpEnrollError::NoTotpQrFound
        );

        let totp_qr =
            render_qr_png("otpauth://totp/Acme:bob?secret=JBSWY3DPEHPK3PXP&digits=6&period=30");
        let created = vault
            .enroll_totp_from_viewport_for_agent(
                &totp_qr,
                TotpEnrollTarget {
                    name: Some("Acme Login".into()),
                    site_origin: "https://acme.example".into(),
                    username: Some("bob@acme.example".into()),
                    generate_password: Some(PasswordGenerationSpec {
                        length: Some(20),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                || Ok::<(), ()>(()),
            )
            .unwrap();
        assert!(created.created);
        assert!(created.generated_password);
        assert!(created.entry.vault.as_ref().unwrap().has_totp);

        // NeverShare refuses agent TOTP enrollment.
        let private = vault
            .create_item(
                SecretScope::Global,
                None,
                VaultItem {
                    name: "PrivateLogin".into(),
                    domain: Some("https://private.example".into()),
                    access: Some(VaultAgentAccessPolicy::NeverShare),
                    payload: VaultPayload::Login(LoginPayload {
                        username: "root".into(),
                        password: "pw-secret-123".into(),
                        totp: None,
                        previous_passwords: Vec::new(),
                        custom_fields: Vec::new(),
                    }),
                },
            )
            .unwrap();
        let denied = vault.enroll_totp_from_viewport_for_agent(
            &totp_qr,
            TotpEnrollTarget {
                id: Some(private.id),
                site_origin: "https://private.example".into(),
                ..Default::default()
            },
            || Ok::<(), ()>(()),
        );
        assert_eq!(denied.unwrap_err(), TotpEnrollError::NeverShared);

        // Sanity: DecodedTotpQr Debug never prints the seed.
        let decoded = decode_totp_qr_from_image(&totp_qr).unwrap();
        assert!(!format!("{decoded:?}").contains("JBSWY3DPEHPK3PXP"));
        let _ = HostSecret::new([0u8; 1]);
    }
}
