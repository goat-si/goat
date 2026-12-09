//! `phone.fillSecret` with a host secret ref, end to end through a screen cell: the ref the person
//! saved is typed on an unlocked phone's secure field, once, and its value never reaches the cell.

use std::sync::Arc;

use goat2_contracts::{
    RequestId, SecretRequest, SecretRequestAnswer, SecretRequestAnswerInput, SecretRequestKind,
    SecretRequestStatus, ThreadId,
};
use goat2_phone::{BoundingBox, ElementRef, Goat2PhoneAdapter, MockPhoneDriver, ObservedElement};
use serde_json::{Value, json};

use super::*;
use crate::screen::child::CellRequest;
use crate::screen::supervisor::Supervisor;
use crate::secrets::{
    FileSecretStore, LedgerError, LedgerRequest, SecretRef, SecretRequestLedger, SecretRequests,
    system_clock,
};

const CANARY: &str = "phone-canary-58213";
const THREAD: &str = "t-fill";

struct MemLedger(std::sync::Mutex<std::collections::HashMap<String, SecretRequest>>);

#[async_trait::async_trait]
impl SecretRequestLedger for MemLedger {
    async fn load(
        &self,
        _thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<LedgerRequest>, LedgerError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(request_id.as_str())
            .cloned()
            .map(|request| LedgerRequest {
                request,
                asker_active: true,
            }))
    }
    async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
        Ok("proj-1".into())
    }
    async fn record(
        &self,
        _thread_id: &ThreadId,
        request: &SecretRequest,
    ) -> Result<(), LedgerError> {
        self.0
            .lock()
            .unwrap()
            .insert(request.request_id.as_str().to_owned(), request.clone());
        Ok(())
    }
}

struct Vault {
    secrets: Arc<SecretRequests>,
    ledger: Arc<MemLedger>,
    _dir: tempfile::TempDir,
}

impl Vault {
    fn new() -> Self {
        let scratch = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(".cache/goat2/scratch/r3-phone-fill-secret");
        std::fs::create_dir_all(&scratch).unwrap();
        let dir = tempfile::tempdir_in(&scratch).unwrap();
        let store = Arc::new(FileSecretStore::open(dir.path()).unwrap());
        let ledger = Arc::new(MemLedger(std::sync::Mutex::new(
            std::collections::HashMap::new(),
        )));
        let secrets =
            Arc::new(SecretRequests::new(store, ledger.clone(), None, system_clock()).unwrap());
        Self {
            secrets,
            ledger,
            _dir: dir,
        }
    }

    async fn save(&self, id: &str, secret: &str, site_origin: Option<&str>) -> SecretRef {
        let tid = ThreadId::new(THREAD);
        self.ledger.0.lock().unwrap().insert(
            id.to_owned(),
            SecretRequest {
                request_id: RequestId::from(id),
                kind: SecretRequestKind::Secret,
                label: "app password".into(),
                reason: "sign in to the app".into(),
                placeholder: None,
                delivery: None,
                status: SecretRequestStatus::Pending,
                site_origin: site_origin.map(Into::into),
                requested_by: tid.clone(),
                device: None,
            },
        );
        self.secrets
            .answer(SecretRequestAnswerInput {
                thread_id: tid.clone(),
                request_id: RequestId::from(id),
                answer: SecretRequestAnswer::Save {
                    secret: secret.into(),
                },
            })
            .await
            .unwrap();
        self.secrets.saved_ref(&tid, &RequestId::from(id)).unwrap()
    }

    async fn still_usable(&self, secret_ref: &SecretRef) -> bool {
        self.secrets
            .consume_for_device_if(secret_ref, &ThreadId::new(THREAD), |_| Ok::<(), ()>(()))
            .await
            .is_ok()
    }
}

fn phone_with_secure_field(locked: bool) -> (Arc<Goat2PhoneAdapter>, Arc<MockPhoneDriver>) {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(locked);
    driver.set_foreground_bundle(Some("com.example.bank".into()));
    driver.set_custom_elements(Some(vec![ObservedElement {
        element_ref: ElementRef::new(goat2_phone::SnapshotId("snap".into()), "@e1").unwrap(),
        role: "secure_text_field".into(),
        label: "Password".into(),
        value: None,
        bounds: BoundingBox {
            x: 20.0,
            y: 300.0,
            width: 300.0,
            height: 44.0,
        },
        enabled: true,
        is_secure: true,
    }]));
    (Arc::new(adapter), driver)
}

fn supervisor_for(adapter: Arc<Goat2PhoneAdapter>, vault: Option<&Vault>) -> Supervisor {
    supervisor_with(adapter, vault, true)
}

fn supervisor_with(
    adapter: Arc<Goat2PhoneAdapter>,
    vault: Option<&Vault>,
    host_secret_fill: bool,
) -> Supervisor {
    let engine = Arc::new(
        Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy))
            .with_host_secret_fill(host_secret_fill),
    );
    Supervisor::new(crate::screen::test_support::ensure_helper())
        .with_phone_engine(Some(engine))
        .with_secret_requests(vault.map(|v| v.secrets.clone()))
}

/// Runs `fills` (refs) one by one after claiming control and observing; returns each outcome
/// (`"ok"` or `[code, nothingSent]`).
async fn fill_each(supervisor: &Supervisor, refs: &[&str]) -> Value {
    let code = format!(
        r#"
            const phone = await screen.phone({{ deviceId: 'auto' }});
            await phone.claimControl();
            await phone.observe();
            const out = [];
            for (const ref of {}) {{
                try {{ const r = await phone.fillSecret(ref, 'text'); out.push(['ok', r.secret]); }}
                catch (e) {{ out.push([e.code, e.nothingSent]); }}
            }}
            return out;
        "#,
        serde_json::to_string(refs).unwrap()
    );
    let request = CellRequest {
        run_id: "run-1",
        turn_id: "turn-1",
        cell_id: "cell-1",
        code: &code,
        reset: false,
        limits: json!({}),
        wall_ms: 30_000,
        mode: crate::screen::goat_port::CellMode::Screen,
        code_ctx: None,
        binding_hints: crate::screen::ScreenBindingHints::empty(),
        upload_roots: &[],
        brain_deadline: None,
    };
    let result = supervisor
        .run(supervisor.admit(THREAD).unwrap(), request)
        .await
        .unwrap();
    let frame = result.frame.to_string();
    assert!(
        !frame.contains(CANARY),
        "secret plaintext reached the cell: {frame}"
    );
    assert_eq!(result.frame["status"], "completed", "{frame}");
    result.frame["value"].clone()
}

#[tokio::test]
async fn host_ref_is_typed_once_into_an_unlocked_secure_field_and_never_echoed() {
    let vault = Vault::new();
    let app_ref = vault.save("req-app", CANARY, None).await;
    let site_ref = vault
        .save("req-site", "site-only-pw", Some("https://bank.example"))
        .await;
    let (adapter, driver) = phone_with_secure_field(false);
    let supervisor = supervisor_for(adapter, Some(&vault));

    let out = fill_each(
        &supervisor,
        &[
            app_ref.as_str(),
            app_ref.as_str(),
            site_ref.as_str(),
            "secret-ref:not-hex",
        ],
    )
    .await;
    let tag = format!("[REDACTED:secret:{}]", app_ref.as_str());
    assert_eq!(
        out,
        json!([
            ["ok", tag],
            ["credential_unavailable", true],
            ["secret_scope_mismatch", true],
            ["invalid_argument", true],
        ])
    );
    assert_eq!(
        driver.filled_secret_sha256s(),
        vec![goat2_phone::SecretValue::new(CANARY.to_owned()).sha256_hex()],
        "exactly one fill, carrying the saved value"
    );
    assert!(
        vault
            .secrets
            .consume_for_origin(&site_ref, &ThreadId::new(THREAD), "https://bank.example")
            .await
            .is_ok(),
        "a refused website ref stays usable on its site"
    );
}

#[tokio::test]
async fn locked_phone_refuses_and_keeps_the_ref() {
    let vault = Vault::new();
    let app_ref = vault.save("req-app", CANARY, None).await;
    let (adapter, driver) = phone_with_secure_field(true);
    let supervisor = supervisor_for(adapter, Some(&vault));

    let out = fill_each(&supervisor, &[app_ref.as_str()]).await;
    assert_eq!(out, json!([["device_locked", true]]));
    assert!(driver.filled_secret_sha256s().is_empty());
    assert!(
        vault.still_usable(&app_ref).await,
        "a refused fill must not spend the ref"
    );
}

#[tokio::test]
async fn without_a_host_store_a_host_ref_is_refused_before_the_device() {
    let vault = Vault::new();
    let app_ref = vault.save("req-app", CANARY, None).await;
    let (adapter, driver) = phone_with_secure_field(false);
    let supervisor = supervisor_for(adapter, None);

    let out = fill_each(&supervisor, &[app_ref.as_str()]).await;
    assert_eq!(out, json!([["credential_unavailable", true]]));
    assert!(driver.filled_secret_sha256s().is_empty());
    assert!(vault.still_usable(&app_ref).await);
}

#[tokio::test]
async fn host_refs_are_refused_unsent_while_the_switch_is_off() {
    let vault = Vault::new();
    let app_ref = vault.save("req-app", CANARY, None).await;
    let (adapter, driver) = phone_with_secure_field(false);
    let supervisor = supervisor_with(adapter, Some(&vault), false);

    let out = fill_each(&supervisor, &[app_ref.as_str()]).await;
    assert_eq!(out, json!([["secret_fill_unsupported", true]]));
    assert!(driver.filled_secret_sha256s().is_empty());
    assert!(vault.still_usable(&app_ref).await);
}

#[tokio::test]
async fn a_device_fill_refused_after_resolving_keeps_the_ref() {
    let vault = Vault::new();
    let app_ref = vault.save("req-app", CANARY, None).await;
    let (adapter, driver) = phone_with_secure_field(false);
    // The driver refuses the fill (its error text is dropped by the engine): nothing was typed.
    driver.echo_secret_in_fill_error(true);
    let supervisor = supervisor_for(adapter, Some(&vault));

    let out = fill_each(&supervisor, &[app_ref.as_str()]).await;
    assert_eq!(out, json!([["invalid_argument", true]]));
    assert!(driver.filled_secret_sha256s().is_empty());
    assert!(
        vault.still_usable(&app_ref).await,
        "a fill refused with nothing sent must not spend the ref"
    );
}
