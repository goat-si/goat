//! What a failed prompt says about the account: a refused sign-in, a used-up limit, or nothing.

use super::shared_prompt::format_prompt_rpc_error;
use super::*;
use crate::agents::antigravity_recovery::quotes_a_tool;

/// What a failed prompt says about the account ([Shared::read_account_failure]).
pub(super) struct AccountFailure {
    /// The flavor's own words for a refused sign-in.
    pub(super) sign_in: Option<String>,
    /// The shared reading found a refused sign-in.
    refused: bool,
    /// The usage limit and the reset it named.
    pub(super) usage_limit: Option<(String, Option<String>)>,
    /// The error repeats what a tool or an MCP server met, so it says nothing about the account.
    quoted: bool,
}

impl AccountFailure {
    fn is_sign_in(&self) -> bool {
        self.sign_in.is_some() || self.refused
    }
    /// What to ask the person, when the sign-in was refused.
    pub(super) fn sign_in_request(&self) -> Option<String> {
        self.sign_in.clone().or_else(|| {
            self.refused
                .then(|| "Sign in to the agent to continue.".to_owned())
        })
    }
}

impl Shared {
    /// Reads a failed prompt for a refused sign-in or a used-up limit. The flavor's reading comes
    /// first. An agent whose flavor has none ([AcpFlavor::reads_account_failures]) is read by what ACP
    /// and HTTP define and by the error's words, but not where these repeat what a tool or an MCP
    /// server met. Quota words win over ACP's sign-in code, as in the account signal
    /// ([crate::usage_limit::prompt_account_signal]): servers also use it for errors of any kind.
    pub(super) fn read_account_failure(&self, error: &PromptError) -> AccountFailure {
        const UNAUTHORIZED: i32 = 401;
        const TOO_MANY_REQUESTS: i32 = 429;
        const MAX_DATA_NODES: usize = 64;
        let mut read = AccountFailure {
            sign_in: self.flavor.is_prompt_auth_error(error),
            refused: false,
            usage_limit: self.flavor.prompt_usage_limit(error, &self.extra_secrets),
            quoted: false,
        };
        if read.is_sign_in() || read.usage_limit.is_some() || self.flavor.reads_account_failures() {
            return read;
        }
        if error.code == UNAUTHORIZED || self.states_refused_sign_in(&error.message) {
            read.refused = true;
            return read;
        }
        let mut texts = vec![error.message.clone()];
        if let Some(data) = &error.data {
            crate::usage_limit::collect_json_strings(data, 0, &mut { MAX_DATA_NODES }, &mut texts);
        }
        let quoted = quotes_a_tool(&texts.join("\n").to_ascii_lowercase());
        if error.code == TOO_MANY_REQUESTS || !quoted {
            let agent = match self.flavor.engine_driver() {
                goat2_contracts::EngineDriver::AcpRegistry { .. } => "ACP agent",
                _ => self.flavor.driver(),
            };
            read.usage_limit =
                crate::usage_limit::classify_prompt_usage_limit(agent, error, &self.extra_secrets);
        }
        read.refused = read.usage_limit.is_none()
            && error.code == i32::from(agent_client_protocol::ErrorCode::AUTH_REQUIRED);
        read.quoted = quoted && read.usage_limit.is_none() && !read.refused;
        read
    }

    /// Whether the message itself says that the sign-in was refused or has ended for good. The error's
    /// data does not count: it can hold the status of a request some tool made.
    fn states_refused_sign_in(&self, message: &str) -> bool {
        const INTERNAL_ERROR: i32 = -32603;
        if quotes_a_tool(&message.to_ascii_lowercase()) {
            return false;
        }
        // What follows the first sentence can name another condition, which the signal would put first.
        let first = message.split(['.', ',', '\n']).next().unwrap_or_default();
        [first, message].into_iter().any(|text| {
            let error = PromptError {
                code: INTERNAL_ERROR,
                message: text.to_owned(),
                data: None,
            };
            crate::usage_limit::prompt_account_signal(
                self.flavor.driver(),
                &error,
                true,
                None,
                goat2_engine_api::now_ms(),
            )
            .is_some_and(|signal| {
                signal.http_status == Some(401)
                    || signal.code == Some(goat2_engine_api::AccountErrorCode::CredentialsRevoked)
            })
        })
    }

    /// What a failed prompt tells the host about the account.
    pub(super) fn report_account_signal(&self, error: &PromptError, failure: &AccountFailure) {
        if failure.quoted {
            return;
        }
        if let Some(signal) = crate::usage_limit::prompt_account_signal(
            self.flavor.driver(),
            error,
            failure.is_sign_in(),
            failure.usage_limit.as_ref(),
            goat2_engine_api::now_ms(),
        ) {
            emit(self, EngineEvent::AccountSignal { signal });
        }
    }

    /// A failure the stop reason hid ([AcpFlavor::watch_prompt_outcome]) says as much about the
    /// account as a `session/prompt` error: it asks for the sign-in and reports the account signal.
    /// Returns the turn's failure reason, and the usage limit for the settlement to report. Only its
    /// text is known here ([Self::read_account_failure]). The agent's own name stays out of
    /// what GOAT says: it is as untrusted as any other text of the agent, and the reason is cleaned
    /// as that of a prompt error is.
    pub(super) fn report_hidden_failure(
        &self,
        message: String,
    ) -> (String, Option<(String, Option<String>)>) {
        const INTERNAL_ERROR: i32 = -32603;
        let error = PromptError {
            code: INTERNAL_ERROR,
            message,
            data: None,
        };
        let failure = self.read_account_failure(&error);
        if let Some(ask) = failure.sign_in_request() {
            self.auth_required(None, Some(ask));
        }
        self.report_account_signal(&error, &failure);
        let reason = failure
            .sign_in
            .unwrap_or_else(|| format_prompt_rpc_error(&error.message, None, &self.extra_secrets));
        (reason, failure.usage_limit)
    }
}
