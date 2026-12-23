//! Which actions the host will accept for an app. A button for anything else would fail.

use super::query::ConnectAppLocalState;
use super::state::{HostState, was_signed_in};
use super::types::{
    ConnectAppAction as Action, ConnectAppSetup, ConnectAppSetupKind, ConnectAppState as State,
    ConnectAppStateReason as Reason,
};
use super::wire::{CatalogEntry, Connector};

/// An installed connector, or a catalog app that is not installed.
pub(super) struct AppFacts<'a> {
    pub entry: Option<&'a CatalogEntry>,
    pub connector: Option<&'a Connector>,
    pub host: HostState,
    pub oauth: bool,
    pub phone_can_install: bool,
    pub client_configured: bool,
    pub has_approval: bool,
    pub local: Option<ConnectAppLocalState>,
}

impl AppFacts<'_> {
    /// The host replaces the record of a failed or declined install when the app is installed again.
    fn needs_install(&self) -> bool {
        self.connector.is_none()
            || matches!(
                self.host.reason,
                Some(Reason::InstallFailed | Reason::InstallDeclined)
            )
    }

    /// The host says nobody can connect this app yet.
    fn unavailable(&self) -> bool {
        self.entry.is_some_and(|entry| entry.unavailable.is_some())
    }

    /// The phone may install and remove catalog apps, except those that run a program on the computer.
    fn phone_installable(&self) -> bool {
        self.phone_can_install
            && self
                .entry
                .is_some_and(|entry| entry.transport == "http" && entry.auth_mode != "local_stdio")
    }

    /// Whether the person's own OAuth client signs this app in.
    fn own_client(&self) -> bool {
        self.entry.is_some_and(|entry| {
            !entry.managed_oauth_client
                && (entry.requires_app_registration || entry.auth_mode == "oauth_byo_client_id")
        })
    }

    /// What a person has to enter first. `None` once a sign-in has worked or the app says the client ID is saved.
    pub fn setup(&self) -> Option<ConnectAppSetup> {
        let ready = !self.own_client()
            || self.unavailable()
            || self.client_configured
            || self.connector.is_some_and(was_signed_in);
        (!ready).then(|| self.client(ConnectAppSetupKind::NeedsClientSetup))
    }

    /// Where the person's own OAuth client goes.
    pub fn client(&self, kind: ConnectAppSetupKind) -> ConnectAppSetup {
        ConnectAppSetup {
            kind,
            provider: self.entry.filter(|entry| entry.google).map(|_| "google"),
            required_secret_slots: vec!["oauth_client_id"],
            optional_secret_slots: vec!["oauth_client_secret"],
            install_first: self.needs_install(),
        }
    }

    /// `ready` once the client is set up. A saved client ID can be wrong, so it can be replaced.
    fn with_client(&self, ready: Action) -> Vec<Action> {
        if self.setup().is_some() {
            vec![Action::SetUpClient]
        } else if self.own_client() {
            vec![ready, Action::ChangeClient]
        } else {
            vec![ready]
        }
    }

    fn install(&self) -> Vec<Action> {
        if !self.phone_installable() || self.unavailable() {
            vec![if self.connector.is_some() {
                Action::ManageOnComputer
            } else {
                Action::AddOnComputer
            }]
        } else if self.entry.is_some_and(|entry| entry.oauth_supported) {
            // Installing replaces the record, so the catalog entry decides here.
            self.with_client(Action::Connect)
        } else {
            vec![Action::Install]
        }
    }

    pub fn actions(&self) -> Vec<Action> {
        let mut out = self.open_actions();
        if self.unavailable() {
            // The provider or GOAT has not opened the app, so every way in would fail.
            out.retain(|action| {
                !matches!(
                    action,
                    Action::Connect
                        | Action::Install
                        | Action::AddOnComputer
                        | Action::SetUpClient
                        | Action::ChangeClient
                        | Action::SignIn
                        | Action::PasteCallback
                )
            });
        }
        out
    }

    /// Actions of an app that anyone may connect.
    fn open_actions(&self) -> Vec<Action> {
        let signing_in = self.oauth && self.local == Some(ConnectAppLocalState::Connecting);
        if self.host.state == State::PendingApproval {
            return vec![if self.has_approval {
                Action::ReviewApproval
            } else {
                // The preview expires, and the phone has no other way to decide.
                Action::ManageOnComputer
            }];
        }
        let stays = matches!(self.host.state, State::Connected | State::NeedsReconsent);
        if self.local == Some(ConnectAppLocalState::Connecting) && !stays {
            return if signing_in {
                vec![Action::PasteCallback]
            } else {
                Vec::new()
            };
        }
        if self.connector.is_none() && self.unavailable() {
            return Vec::new();
        }
        let Some(connector) = self.connector.filter(|_| !self.needs_install()) else {
            return self.install();
        };

        let mut out = Vec::new();
        if signing_in {
            out.push(Action::PasteCallback);
        }
        if !connector.enabled {
            out.push(Action::Enable);
            self.push_sign_out(connector, &mut out);
        } else {
            self.push_running(connector, &mut out);
            out.push(Action::Disable);
        }
        if self.phone_installable() {
            out.push(Action::Remove);
        }
        out
    }

    /// For an app that does not work now and still has a signed-in account.
    fn push_sign_out(&self, connector: &Connector, out: &mut Vec<Action>) {
        if self.oauth && connector.accounts.iter().any(|a| !a.needs_sign_in) {
            out.push(Action::SignOut);
        }
    }

    /// Actions of an app that is switched on.
    fn push_running(&self, connector: &Connector, out: &mut Vec<Action>) {
        match self.host.state {
            State::NeedsReconsent => {
                if reconsent_hash(connector).is_some() {
                    out.push(Action::ReviewConsent);
                } else {
                    out.push(Action::ManageOnComputer);
                }
                if self.oauth {
                    out.push(Action::SignOut);
                }
            }
            State::Connected => {
                // The host keeps an expired session in its token store, so signing in again is offered to every app.
                // It leads only when the record itself asks for it.
                match (self.oauth, self.host.needs_reauth) {
                    (true, true) => out.extend([Action::SignIn, Action::SignOut]),
                    (true, false) => out.extend([Action::SignOut, Action::SignIn]),
                    (false, _) => {}
                }
            }
            State::Failed => {
                if self.oauth {
                    out.extend(self.with_client(Action::SignIn));
                }
                out.push(Action::ManageOnComputer);
                self.push_sign_out(connector, out);
            }
            State::Connecting => {}
            _ if self.host.needs_reauth => out.extend(self.with_client(Action::SignIn)),
            _ => out.push(Action::ManageOnComputer),
        }
    }
}

/// The hash the host asks for. It accepts consent only in this setup state.
pub(super) fn reconsent_hash(connector: &Connector) -> Option<&str> {
    connector
        .surface_hash
        .as_deref()
        .filter(|_| connector.onboarding == "needs_reconsent")
}

pub(super) fn channel_action(platform: &str) -> Action {
    match platform {
        "github" => Action::OpenSourceControl,
        "slack" | "discord" | "telegram" => Action::OpenChannel,
        _ => Action::ManageOnComputer,
    }
}
