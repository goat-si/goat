//! The 1Password accounts of this machine for its person: list, edit, test, and where each is used.

use goat2_contracts::{
    AgentSurfaceErrorCode, SecretProviderUse, SecretProviderUseKind, SecretProvidersReply,
    SecretProvidersRequest,
};

use std::sync::Arc;

use goat2_contracts::{CommandError, CommandValue, HostSettings};
use goat2_host_api::{CommandReply, Reason, command_error};
use goat2_host_secrets::{
    ProviderAccountList, ProviderAccounts, ProviderAccountsError, ReferenceReader, SecretSource,
};

use super::Projects;

fn refused(error: ProviderAccountsError) -> CommandError {
    use ProviderAccountsError as E;
    let (code, reason) = match error {
        E::InvalidId => (AgentSurfaceErrorCode::InvalidRequest, "invalid_id"),
        E::InvalidLabel => (AgentSurfaceErrorCode::InvalidRequest, "invalid_label"),
        E::InvalidAccount => (AgentSurfaceErrorCode::InvalidRequest, "invalid_account"),
        E::InvalidVault => (AgentSurfaceErrorCode::InvalidRequest, "invalid_vault"),
        E::NameTaken => (AgentSurfaceErrorCode::Conflict, "name_taken"),
        E::NotFound => (AgentSurfaceErrorCode::NotFound, "account_not_found"),
        E::Changed => (AgentSurfaceErrorCode::Conflict, "accounts_changed"),
        E::Damaged => (AgentSurfaceErrorCode::Unavailable, "accounts_damaged"),
        E::Storage => (AgentSurfaceErrorCode::Internal, "internal"),
    };
    CommandError {
        code,
        reason: reason.to_owned(),
        message: error.to_string(),
        retryable: false,
        details: None,
    }
}

async fn on_disk(
    accounts: &Arc<ProviderAccounts>,
    action: impl FnOnce(&ProviderAccounts) -> Result<ProviderAccountList, ProviderAccountsError>
    + Send
    + 'static,
) -> Result<ProviderAccountList, CommandError> {
    let accounts = accounts.clone();
    tokio::task::spawn_blocking(move || action(&accounts))
        .await
        .map_err(|_| command_error(Reason::Internal, "the accounts task failed"))?
        .map_err(refused)
}

/// What a request reads besides the accounts.
pub struct Users<'a> {
    pub projects: Option<&'a Projects>,
    pub settings: &'a HostSettings,
    pub reader: &'a dyn ReferenceReader,
}

/// The caller has checked that a person sent the request.
pub async fn answer(
    accounts: &Arc<ProviderAccounts>,
    users: Users<'_>,
    request: SecretProvidersRequest,
) -> CommandReply {
    let mut uses = None;
    let mut test = None;
    let list = match request {
        SecretProvidersRequest::List => on_disk(accounts, ProviderAccounts::list).await?,
        SecretProvidersRequest::Set { account, revision } => {
            let list = on_disk(accounts, move |accounts| accounts.set(&account, &revision)).await?;
            users.reader.forget_cached_values();
            list
        }
        SecretProvidersRequest::Remove {
            id,
            revision,
            in_use_confirmed,
        } => {
            let list = on_disk(accounts, ProviderAccounts::list).await?;
            let found = uses_of(&users, &list, &id)?;
            if !found.is_empty() && !in_use_confirmed {
                uses = Some(found);
                list
            } else {
                let list =
                    on_disk(accounts, move |accounts| accounts.remove(&id, &revision)).await?;
                users.reader.forget_cached_values();
                list
            }
        }
        SecretProvidersRequest::Test { id } => {
            test = Some(accounts.test(&id).await.map_err(refused)?);
            on_disk(accounts, ProviderAccounts::list).await?
        }
        SecretProvidersRequest::WhereUsed { id } => {
            let list = on_disk(accounts, ProviderAccounts::list).await?;
            uses = Some(uses_of(&users, &list, &id)?);
            list
        }
    };
    Ok(CommandValue {
        secret_providers: Some(Box::new(SecretProvidersReply {
            revision: list.revision,
            accounts: list.accounts,
            uses,
            test,
        })),
        ..CommandValue::default()
    })
}

/// Projects name the 1Password account itself. MCP servers name the entry, or no entry in particular.
#[allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type
fn uses_of(
    users: &Users<'_>,
    list: &ProviderAccountList,
    id: &str,
) -> Result<Vec<SecretProviderUse>, CommandError> {
    let account = (list.accounts.iter())
        .find(|account| account.id == id)
        .ok_or_else(|| refused(ProviderAccountsError::NotFound))?;
    let is_only = list.accounts.len() == 1;
    let named = |kind: &SecretProviderUseKind, name: &str| SecretProviderUse {
        kind: kind.clone(),
        name: name.to_owned(),
    };
    let mut uses = Vec::new();
    if let Some(projects) = users.projects {
        for project in projects.list(false) {
            let members = project.member_roots.iter();
            let own = project.secrets.as_ref();
            let reads = std::iter::once(None)
                .chain(members.map(|member| member.secrets.as_ref()))
                .filter_map(|member| super::task_folder::merged_secrets(own, member))
                .any(|secrets| {
                    secrets.one_password_account.as_deref() == Some(account.account.as_str())
                        && (secrets.env.iter()).any(|binding| {
                            SecretSource::of(&binding.reference) == SecretSource::OnePassword
                        })
                });
            if reads {
                uses.push(named(
                    &SecretProviderUseKind::Project,
                    project.title.as_str(),
                ));
            }
        }
    }
    for (name, server) in &users.settings.mcp_servers {
        use goat2_contracts::McpServerConfig as Server;
        let slots = match server {
            Server::Stdio { env, .. } => env,
            Server::Http { headers, .. } => headers,
        };
        let reads = (slots.values())
            .filter_map(|slot| slot.reference_provider.as_deref())
            .any(|provider| {
                provider == id || (is_only && provider == goat2_host_secrets::UNNAMED_PROVIDER)
            });
        if reads {
            uses.push(named(&SecretProviderUseKind::McpServer, name));
        }
    }
    Ok(uses)
}
