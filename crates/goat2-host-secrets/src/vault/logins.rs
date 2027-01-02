//! Saving the login a person just used on a page. Nothing here says which entry it is or gives a value back.

use goat2_contracts::{SecretScope, VaultLoginSaved, VaultLoginState, VaultPageLogin};

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::envelope::Format;
use super::items::{LoginPayload, VaultItem, VaultPayload, listed_kind};
use super::records::Held;
use super::*;

/// How often a page login may be compared with the Vault, so that nobody tries passwords this way: ten times at once, then
/// once every six seconds. For every window together.
#[derive(Default)]
pub(crate) struct LoginChecks(Mutex<Option<Instant>>);

impl LoginChecks {
    const EVERY: Duration = Duration::from_secs(6);
    const AT_ONCE: u32 = 10;

    fn take(&self, now: Instant) -> Result<(), VaultError> {
        let mut used_until = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let next = used_until.map_or(now, |until| until.max(now)) + Self::EVERY;
        if next > now + Self::EVERY * Self::AT_ONCE {
            return Err(VaultError::TryLater);
        }
        *used_until = Some(next);
        Ok(())
    }
}

/// The site of a page login that can be saved. A page without an origin of its own has none.
fn page_site(login: &VaultPageLogin) -> Result<String, VaultError> {
    validate_plaintext(&login.password)?;
    if login.username.as_str().len() > MAX_MANAGED_SECRET_VALUE_BYTES {
        return Err(VaultError::ValueTooLarge);
    }
    let site = normalize_secret_origin(&login.origin).ok_or(VaultError::InvalidDomain)?;
    validate_domain(Some(&site))?;
    Ok(site)
}

impl ManagedSecretsVault {
    /// Saves a login, or gives the one with this site and user name a new password. Without `replace` another password
    /// stays, whatever [Self::check_login] said before: another window may have saved it since.
    pub fn save_login(
        &self,
        login: VaultPageLogin,
        replace: bool,
    ) -> Result<VaultLoginSaved, VaultError> {
        let site = page_site(&login)?;
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            let held = self.core.hold()?;
            if self.is_locked() {
                return Ok(VaultLoginSaved::Locked);
            }
            self.core.login_checks().take(Instant::now())?;
            match self.find_login(&held, &site, &login)? {
                Some((_, true)) => Ok(VaultLoginSaved::Unchanged),
                Some(_) if !replace => Ok(VaultLoginSaved::Exists),
                Some((id, false)) => {
                    self.replace_held(&held, &id, login.password, true)?;
                    Ok(VaultLoginSaved::Updated)
                }
                None => {
                    let host = site
                        .split_once("://")
                        .map_or(site.as_str(), |(_, host)| host);
                    let item = VaultItem {
                        name: host.chars().take(MAX_MANAGED_SECRET_NAME_UTF16).collect(),
                        domain: Some(site.clone()),
                        access: None,
                        payload: VaultPayload::Login(LoginPayload {
                            username: login.username,
                            password: login.password,
                            totp: None,
                            previous_passwords: Vec::new(),
                            custom_fields: Vec::new(),
                        }),
                    };
                    let item = item.checked()?;
                    let (name, domain) = (item.name.clone(), item.domain.clone());
                    self.add_held(
                        &held,
                        name,
                        SecretScope::Global,
                        domain,
                        None,
                        Content::Item(item),
                    )?;
                    Ok(VaultLoginSaved::Created)
                }
            }
        })
    }

    /// What [Self::save_login] would find.
    pub fn check_login(&self, login: &VaultPageLogin) -> Result<VaultLoginState, VaultError> {
        let site = page_site(login)?;
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            let held = self.core.hold()?;
            if self.is_locked() {
                return Ok(VaultLoginState::Locked);
            }
            self.core.login_checks().take(Instant::now())?;
            Ok(match self.find_login(&held, &site, login)? {
                None => VaultLoginState::New,
                Some((_, true)) => VaultLoginState::Same,
                Some((_, false)) => VaultLoginState::Changed,
            })
        })
    }

    /// The login with this site and user name, and whether it has this password. A damaged one of this site may be it.
    fn find_login(
        &self,
        held: &Held<'_>,
        site: &str,
        login: &VaultPageLogin,
    ) -> Result<Option<(String, bool)>, VaultError> {
        // Opened also when the list is empty, so that a Vault that cannot be used is never one without this login.
        let unlocked = self.core.unlock_to_read(held)?;
        for entry in self.read_index()?.entries {
            let record = managed_record(&entry);
            let opened = match self.core.format_of(&record)? {
                Some(Format::Value) => continue,
                Some(Format::Item) => {
                    let alone = self.core.refuse_plaintext_beside(&record);
                    let vault = unlocked.as_ref().ok_or(VaultError::Storage);
                    alone.and_then(|()| vault?.open_item(&record))
                }
                None if listed_kind(&entry) != VaultItemKind::Login => continue,
                None => Err(VaultError::Storage),
            };
            let item = match opened {
                Ok(item) => item,
                Err(error) if saved_site(entry.domain.as_deref()).as_deref() == Some(site) => {
                    return Err(error);
                }
                Err(VaultError::Storage) => continue,
                Err(error) => return Err(error),
            };
            if let VaultPayload::Login(saved) = &item.payload
                && saved_site(item.domain.as_deref()).as_deref() == Some(site)
                && saved
                    .username
                    .as_str()
                    .eq_ignore_ascii_case(login.username.as_str())
            {
                return Ok(Some((entry.id, saved.password == login.password)));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{NewVaultItem, VaultLoginSaved as Saved, VaultLoginState as State};
    use serde_json::json;

    use super::super::tests::{fixed_clock, open_env_key};
    use super::*;

    fn page(origin: &str, username: &str, password: &str) -> VaultPageLogin {
        VaultPageLogin {
            origin: origin.into(),
            username: username.into(),
            password: password.into(),
        }
    }

    #[test]
    fn a_page_login_is_saved_once_and_replaced_only_when_the_person_agreed() {
        let dir = tempfile::tempdir().unwrap();
        let vault = open_env_key(dir.path(), fixed_clock(1_764_637_200_000).0);
        let site = "https://a.example";
        let check = |name, password| vault.check_login(&page(site, name, password)).unwrap();
        let save = |name, password, replace| {
            let login = page(site, name, password);
            vault.save_login(login, replace).unwrap()
        };
        assert_eq!(check("Ann", " one "), State::New);
        // Two windows both saw a new login. The second one does not overwrite the first.
        assert_eq!(save("Ann", " one ", false), Saved::Created);
        assert_eq!(save("ann", "two", false), Saved::Exists);
        assert_eq!(check("ANN", " one "), State::Same);
        assert_eq!(check("ann", "one"), State::Changed);
        assert_eq!(save("ann", " one ", true), Saved::Unchanged);
        assert_eq!(save("ann", "two", true), Saved::Updated);
        let list = vault.list().unwrap();
        assert_eq!(list.len(), 1);
        let saved = vault.read_item(&list[0]).unwrap();
        assert_eq!(saved.access, None);
        let VaultPayload::Login(login) = saved.payload else {
            panic!("a login");
        };
        assert_eq!(login.password.as_str(), "two");
        assert_eq!(login.previous_passwords, [" one ".into()]);
        // Another user name, port or scheme is another login.
        assert_eq!(save("bob", "two", false), Saved::Created);
        for origin in ["https://a.example:8443", "http://localhost:3000"] {
            let state = vault.check_login(&page(origin, "ann", "two"));
            assert_eq!(state.unwrap(), State::New, "{origin}");
        }
        // Checks and saves share the limit. It is used up in the future here, however slow this machine is.
        let later = Instant::now() + Duration::from_secs(3600);
        while vault.core.login_checks().take(later).is_ok() {}
        let more = vault.check_login(&page(site, "ann", "two"));
        assert_eq!(more, Err(VaultError::TryLater));
        let more = vault.save_login(page(site, "ann", "guess"), false);
        assert_eq!(more, Err(VaultError::TryLater));
        for origin in ["null", "a.example", "http://a.example"] {
            let nowhere = vault.save_login(page(origin, "ann", "x"), true);
            assert_eq!(nowhere, Err(VaultError::InvalidDomain), "{origin}");
        }

        let (checks, start) = (LoginChecks::default(), Instant::now());
        let after = |seconds| checks.take(start + Duration::from_secs(seconds));
        assert!((0..10).all(|_| after(0).is_ok()));
        assert_eq!((after(5), after(6)), (Err(VaultError::TryLater), Ok(())));
        assert_eq!(after(11), Err(VaultError::TryLater));
    }

    #[test]
    fn two_windows_that_save_at_once_make_one_login_and_an_unreadable_vault_is_no_new_login() {
        let dir = tempfile::tempdir().unwrap();
        let open = || open_env_key(dir.path(), fixed_clock(1_764_637_200_000).0);
        let site = "https://a.example";
        let start = std::sync::Barrier::new(2);
        let save = |password| {
            let vault = open();
            start.wait();
            vault
                .save_login(page(site, "ann", password), false)
                .unwrap()
        };
        let both = std::thread::scope(|scope| {
            let other = scope.spawn(|| save("one"));
            [save("two"), other.join().unwrap()]
        });
        assert!(
            both.contains(&Saved::Created) && both.contains(&Saved::Exists),
            "{both:?}"
        );
        assert_eq!(open().list().unwrap().len(), 1);

        // With another key nothing opens, and no site counts as new.
        let key = crate::keyring::VaultBackend::EnvKey(HostSecret::new([8; 32]));
        let clock = fixed_clock(1_764_637_200_000).0;
        let unreadable = ManagedSecretsVault::open_with_backend(dir.path(), clock, key).unwrap();
        for origin in [site, "https://b.example"] {
            let state = unreadable.check_login(&page(origin, "ann", "one"));
            assert_eq!(state, Err(VaultError::Unavailable), "{origin}");
        }
        // A damaged login may be the one of its site.
        let record = managed_record(&open().list().unwrap()[0]).name;
        let file = dir.path().join(format!("{record}.vault"));
        let mut sealed = std::fs::read(&file).unwrap();
        *sealed.last_mut().unwrap() ^= 1;
        std::fs::write(&file, sealed).unwrap();
        let state = |origin| open().check_login(&page(origin, "ann", "one"));
        assert_eq!(state(site), Err(VaultError::Storage));
        std::fs::write(&file, b"no header").unwrap();
        assert_eq!(state(site), Err(VaultError::Storage));
        // Only the list is left.
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_file(dir.path().join("vault-state.json")).unwrap();
        assert_eq!(state(site), Err(VaultError::Storage));
        assert_eq!(state("https://b.example"), Ok(State::New));
    }

    #[test]
    fn each_kind_is_saved_from_what_a_person_typed_and_a_card_always_asks() {
        let dir = tempfile::tempdir().unwrap();
        let vault = open_env_key(dir.path(), fixed_clock(1_764_637_200_000).0);
        let key = "JBSWY3DPEHPK3PXP";
        let card = |number| json!({"type": "payment_card", "number": number, "expiryMonth": "7", "expiryYear": "31", "name": "A"});
        let good = card("4242 4242 4242 4242");
        let login = json!({"type": "login", "username": "ann", "password": " p ", "authenticatorSetupKey": key});
        let api_key = json!({"type": "api_key", "value": "sk", "allowedHosts": ["b.example"]});
        let codes = json!({"type": "totp_only", "authenticatorSetupKey": key});
        let bad_codes = json!({"type": "totp_only", "authenticatorSetupKey": "invalid1"});
        let new = |content: &serde_json::Value, rule: Option<&str>| {
            let item = json!({"name": "Item", "domain": "a.example", "content": content, "agentAccess": rule});
            serde_json::from_value::<NewVaultItem>(item)
        };
        for content in [&login, &api_key, &codes, &good] {
            let saved = vault.create_typed(new(content, None).unwrap()).unwrap();
            let summary = serde_json::to_value(saved.vault.unwrap()).unwrap();
            assert_eq!(summary["itemKind"], content["type"]);
            let rule = (content == &good).then_some("ask_every_time");
            assert_eq!(summary["agentAccess"].as_str(), rule, "{summary}");
            let has_codes = content.get("authenticatorSetupKey").is_some();
            assert_eq!(summary["hasTotp"].as_bool().unwrap_or_default(), has_codes);
        }
        let mut with_code = good.clone();
        with_code["cvc"] = "123".into();
        assert!(new(&with_code, None).is_err());
        for (content, rule) in [
            (good, Some("auto_use")),
            (card("1234"), None),
            (bad_codes, None),
        ] {
            let refused = vault.create_typed(new(&content, rule).unwrap());
            assert_eq!(refused.unwrap_err(), VaultError::Refused);
        }
        assert_eq!(vault.list().unwrap().len(), 4);
    }
}
