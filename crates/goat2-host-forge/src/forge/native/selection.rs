//! `GOAT2_FORGE_NATIVE`: which forge providers run natively in Rust instead of the forge helper.
//!
//! Native is the default (Forge Track B Step 6A): unset or blank routes every provider natively.
//! `0`, `off`, `false`, `helper` or `none` is the escape hatch back to the Node forge helper
//! for the one release soak before Step 6B deletes it.

use std::collections::BTreeSet;

/// The environment variable a production host reads once at start.
pub const FORGE_NATIVE_ENV: &str = "GOAT2_FORGE_NATIVE";

/// The providers the forge helper serves (`apps/forge-helper/src/drivers/registry.ts` `kinds`),
/// named by the same slug `CredentialIdentity::provider` carries.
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

/// Which providers are native. Everything else stays on the forge helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeSelection {
    native: BTreeSet<NativeProvider>,
}

impl NativeSelection {
    /// Every provider on the forge helper: the escape hatch (`GOAT2_FORGE_NATIVE=0`).
    pub fn helper_only() -> Self {
        Self {
            native: BTreeSet::new(),
        }
    }

    /// Every provider native: the default when the variable is unset.
    pub fn all() -> Self {
        Self {
            native: NativeProvider::ALL.into_iter().collect(),
        }
    }

    pub fn of(providers: impl IntoIterator<Item = NativeProvider>) -> Self {
        Self {
            native: providers.into_iter().collect(),
        }
    }

    pub fn is_native(&self, provider: NativeProvider) -> bool {
        self.native.contains(&provider)
    }

    pub fn is_helper_only(&self) -> bool {
        self.native.is_empty()
    }

    /// True when some call can still reach the forge helper: a provider left on it, or a provider
    /// slug the router does not know (outside `all` it goes to the helper, which refuses it).
    /// A selection of every provider never needs the helper, so the host does not build one.
    pub fn uses_helper(&self) -> bool {
        *self != Self::all()
    }

    pub fn providers(&self) -> impl Iterator<Item = NativeProvider> + '_ {
        self.native.iter().copied()
    }

    /// Parse the variable's value. `None` (unset), empty, blank, `all`, `1`, `on` and `true`
    /// mean every provider native (the default); `0`, `off`, `false`, `helper` and `none` mean
    /// helper only (the escape hatch); otherwise a comma-separated list of distinct provider slugs
    /// (those native, the rest on the helper). Case and spaces around items are ignored. Anything
    /// else is an error: the caller must refuse, never guess.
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
            "0" | "off" | "false" | "helper" | "none" => return Ok(Self::helper_only()),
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
        Ok(Self { native })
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
