//! `GOAT2_FORGE_NATIVE`: the forge provider selection a production host reads once at start.
//!
//! Every forge provider runs natively in Rust (Forge Track B Step 6B removed the Node forge
//! helper). Unset, blank, `all`, `1`, `on`, `true` or a list naming all seven providers select
//! every provider. The former escape hatch (`0`, `off`, `false`, `helper`, `none`) and a list that
//! leaves a provider out asked for the removed helper: they are refused loudly with a migration
//! error ([NativeConfigError::HelperRemoved]) instead of being ignored, and every forge request
//! answers `Unavailable` until the variable is unset.

use std::collections::BTreeSet;

/// The environment variable a production host reads once at start.
pub const FORGE_NATIVE_ENV: &str = "GOAT2_FORGE_NATIVE";

/// The forge providers GOAT serves (the retired helper's registry,
/// `apps/forge-helper/src/drivers/registry.ts` `kinds` @ 82fda87602), named by the same slug
/// `CredentialIdentity::provider` carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NativeProvider {
    Github,
    Gitlab,
    AzureDevops,
    Bitbucket,
    Forgejo,
    Gitcafe,
    CursorOrigin,
}

impl NativeProvider {
    pub const ALL: [Self; 7] = [
        Self::Github,
        Self::Gitlab,
        Self::AzureDevops,
        Self::Bitbucket,
        Self::Forgejo,
        Self::Gitcafe,
        Self::CursorOrigin,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Gitlab => "gitlab",
            Self::AzureDevops => "azure-devops",
            Self::Bitbucket => "bitbucket",
            Self::Forgejo => "forgejo",
            Self::Gitcafe => "gitcafe",
            Self::CursorOrigin => "cursor-origin",
        }
    }

    /// Exact match only: the credential layer already emits these lowercase slugs.
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|provider| provider.slug() == slug)
    }
}

/// Which providers the router serves. A production host always serves all of them
/// ([NativeSelection::parse] accepts nothing else); a narrower set is only built by tests and
/// provider lanes through [NativeSelection::of], and a provider outside it is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeSelection {
    native: BTreeSet<NativeProvider>,
}

impl NativeSelection {
    /// Every provider native: the only production selection.
    pub fn all() -> Self {
        Self {
            native: NativeProvider::ALL.into_iter().collect(),
        }
    }

    /// Exactly these providers (tests and provider lanes); every other provider is refused.
    pub fn of(providers: impl IntoIterator<Item = NativeProvider>) -> Self {
        Self {
            native: providers.into_iter().collect(),
        }
    }

    pub fn is_native(&self, provider: NativeProvider) -> bool {
        self.native.contains(&provider)
    }

    pub fn providers(&self) -> impl Iterator<Item = NativeProvider> + '_ {
        self.native.iter().copied()
    }

    /// Parse the variable's value. `None` (unset), empty, blank, `all`, `1`, `on` and `true` mean
    /// every provider native; so does a comma-separated list of distinct provider slugs naming all
    /// seven. `0`, `off`, `false`, `helper`, `none` and a list that leaves a provider out asked for
    /// the removed Node forge helper: [NativeConfigError::HelperRemoved]. Case and spaces around
    /// items are ignored. Anything else is an error too: the caller must refuse, never guess.
    pub fn parse(value: Option<&str>) -> Result<Self, NativeConfigError> {
        let Some(value) = value else {
            return Ok(Self::all());
        };
        if value.len() > MAX_VALUE_BYTES {
            return Err(NativeConfigError::TooLong);
        }
        let value = value.trim().to_ascii_lowercase();
        match value.as_str() {
            "" | "all" | "1" | "on" | "true" => return Ok(Self::all()),
            "0" | "off" | "false" | "helper" | "none" => {
                return Err(NativeConfigError::HelperRemoved);
            }
            _ => {}
        }
        let mut native = BTreeSet::new();
        for item in value.split(',').map(str::trim) {
            if item.is_empty() {
                return Err(NativeConfigError::EmptyItem);
            }
            if is_keyword(item) {
                return Err(NativeConfigError::MixedKeyword);
            }
            let provider = NativeProvider::from_slug(item)
                .ok_or_else(|| NativeConfigError::UnknownProvider(printable(item)))?;
            if !native.insert(provider) {
                return Err(NativeConfigError::Duplicate(provider.slug()));
            }
        }
        let selection = Self { native };
        if selection != Self::all() {
            // The providers left out would have gone to the removed helper.
            return Err(NativeConfigError::HelperRemoved);
        }
        Ok(selection)
    }

    /// Read [FORGE_NATIVE_ENV] from this process. A value that is not Unicode is an error.
    pub fn from_env() -> Result<Self, NativeConfigError> {
        match std::env::var(FORGE_NATIVE_ENV) {
            Ok(value) => Self::parse(Some(&value)),
            Err(std::env::VarError::NotPresent) => Self::parse(None),
            Err(std::env::VarError::NotUnicode(_)) => Err(NativeConfigError::NotUnicode),
        }
    }
}

const MAX_VALUE_BYTES: usize = 256;
const MAX_ECHO_CHARS: usize = 32;

fn is_keyword(item: &str) -> bool {
    matches!(
        item,
        "all" | "1" | "on" | "true" | "0" | "off" | "false" | "helper" | "none"
    )
}

/// Why `GOAT2_FORGE_NATIVE` was refused. Echoed items are cut and limited to slug characters.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NativeConfigError {
    #[error(
        "{FORGE_NATIVE_ENV} asks for the Node forge helper, which was removed; unset it (every forge provider runs natively)"
    )]
    HelperRemoved,
    #[error("{FORGE_NATIVE_ENV} names an unknown forge provider \"{0}\"")]
    UnknownProvider(String),
    #[error("{FORGE_NATIVE_ENV} names the provider \"{0}\" twice")]
    Duplicate(&'static str),
    #[error("{FORGE_NATIVE_ENV} has an empty item")]
    EmptyItem,
    #[error(
        "{FORGE_NATIVE_ENV} mixes a keyword (\"all\", \"0\", \"helper\", ...) with provider names"
    )]
    MixedKeyword,
    #[error("{FORGE_NATIVE_ENV} is too long")]
    TooLong,
    #[error("{FORGE_NATIVE_ENV} is not valid Unicode")]
    NotUnicode,
}

fn printable(item: &str) -> String {
    item.chars()
        .take(MAX_ECHO_CHARS)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '?'
            }
        })
        .collect()
}
