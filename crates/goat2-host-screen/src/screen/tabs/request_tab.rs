//! Building the desktop request for tab lifecycle methods (`open`, `listTabs`, `claimTab`, `selectTab`).

use super::*;

fn parse_engine_opt(
    args: &Value,
    msg: &str,
    hint: &str,
) -> Result<Option<goat2_contracts::BrowserEngine>, (Value, bool)> {
    match args.get("engine") {
        None => Ok(None),
        Some(v) => match parse_browser_engine_arg(v) {
            Some(engine) => Ok(Some(engine)),
            None => Err((invalid_arg(msg, hint), false)),
        },
    }
}

fn parse_profile_opt(args: &Value) -> Result<Option<ScreenRelayShortText>, (Value, bool)> {
    match args.get("profile") {
        None => Ok(None),
        Some(v) => match v.as_str().and_then(ScreenRelayShortText::new) {
            Some(p) => Ok(Some(p)),
            None => Err((
                invalid_arg(
                    "profile must be a non-empty short string without control characters; nothing was sent.",
                    "Pass profile: \"Work\" matching a connected Chrome or Aside profile label.",
                ),
                false,
            )),
        },
    }
}

fn parse_short_tab_id_opt(
    args: &Value,
    field: &str,
    msg: &str,
    hint: &str,
) -> Result<Option<ScreenRelayTabId>, (Value, bool)> {
    match args.get(field) {
        None => Ok(None),
        Some(v) => match v.as_str().and_then(ScreenRelayTabId::new) {
            Some(id) => Ok(Some(id)),
            None => Err((invalid_arg(msg, hint), false)),
        },
    }
}

fn parse_url_opt(
    args: &Value,
    field: &str,
    bad_url: &dyn Fn() -> Value,
) -> Result<Option<ScreenRelayUrl>, (Value, bool)> {
    match args.get(field) {
        None => Ok(None),
        Some(v) => match v.as_str().and_then(ScreenRelayUrl::new) {
            Some(u) => Ok(Some(u)),
            None => Err((bad_url(), false)),
        },
    }
}

pub(super) fn lifecycle_request(
    method: TabMethod,
    args: &Value,
    ctx: &TabCallCtx<'_>,
    tabs: &Mutex<super::super::child::Bindings>,
    url: &dyn Fn() -> Option<ScreenRelayUrl>,
    bad_url: &dyn Fn() -> Value,
) -> Result<ScreenTabRequest, (Value, bool)> {
    Ok(match method {
        TabMethod::Open => {
            let requested_engine = parse_engine_opt(
                args,
                "engine must be one of \"builtin\", \"chrome\", \"aside\", or \"ego\"; nothing was sent.",
                "Pass engine: \"chrome\", \"aside\" or \"builtin\" (or omit engine to use host routing).",
            )?;
            let requested_profile = parse_profile_opt(args)?;
            match (url(), open_profile(args), requested_engine) {
                (_, Err(refusal), _) => return Err((refusal, false)),
                (None, _, _) => return Err((bad_url(), false)),
                (Some(url), Ok(Some(profile)), Some(goat2_contracts::BrowserEngine::Builtin)) => {
                    ScreenTabRequest::OpenWithProfile { url, profile }
                }
                (Some(_), Ok(Some(_)), Some(goat2_contracts::BrowserEngine::Chrome)) => {
                    return Err((
                        refused(
                            "restricted_url",
                            "Chrome MV3 extension forbids incognito/profileId launches; use `profile` to pick a connected Chrome profile; nothing was sent.",
                            refusal_step("restricted_url"),
                        ),
                        false,
                    ));
                }
                (Some(_), Ok(Some(_)), Some(_)) => {
                    return Err((
                        invalid_arg(
                            "incognito and profileId are only supported on engine: \"builtin\"; nothing was sent.",
                            "Pass engine: \"builtin\" (or omit engine) when using incognito or profileId.",
                        ),
                        false,
                    ));
                }
                (Some(url), Ok(None), Some(engine)) => ScreenTabRequest::OpenInEngine {
                    url,
                    engine,
                    profile: requested_profile,
                },
                (Some(url), Ok(Some(profile)), None) => {
                    ScreenTabRequest::OpenWithProfile { url, profile }
                }
                (Some(url), Ok(None), None) => ScreenTabRequest::Open { url },
            }
        }
        TabMethod::ListTabs => {
            let requested_engine = parse_engine_opt(
                args,
                "engine must be one of \"builtin\", \"chrome\", \"aside\", or \"ego\"; nothing was sent.",
                "Pass engine: \"chrome\", \"aside\" or \"builtin\" (or omit engine).",
            )?;
            let requested_profile = parse_profile_opt(args)?;
            match requested_engine {
                Some(engine) => ScreenTabRequest::ListEngineTabs {
                    engine,
                    profile: requested_profile,
                },
                None => ScreenTabRequest::ListTabs {},
            }
        }
        TabMethod::ClaimExternalTab => {
            let raw_tab_id = args.get("tabId").and_then(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            });
            let Some(tab_id) = raw_tab_id.as_deref().and_then(ScreenRelayTabId::new) else {
                return Err((
                    invalid_arg(
                        "claimTab requires a valid tabId (string or positive integer); nothing was sent.",
                        "Pass a tabId from screen.listTabs(), or from screen.listTabs({ engine: \"chrome\" }) for Chrome.",
                    ),
                    false,
                ));
            };
            // Without an engine the id says where the tab is: only Chrome's ids are "chrome:..." or a number.
            let engine = match args.get("engine") {
                None if super::super::engines::chrome::parse_external_tab_id(tab_id.as_str())
                    .is_some() =>
                {
                    goat2_contracts::BrowserEngine::Chrome
                }
                None => goat2_contracts::BrowserEngine::Builtin,
                Some(v) => match parse_browser_engine_arg(v) {
                    Some(engine) => engine,
                    None => {
                        return Err((
                            invalid_arg(
                                "claimTab engine must be \"builtin\", \"chrome\" or \"aside\"; nothing was sent.",
                                "Pass the engine and tabId of an entry from screen.listTabs() or screen.listTabs({ engine: \"chrome\" }).",
                            ),
                            false,
                        ));
                    }
                },
            };
            let mention_id = (engine == goat2_contracts::BrowserEngine::Builtin)
                .then(|| ctx.binding_hints.consented_tab(tab_id.as_str()))
                .flatten()
                .and_then(|hint| ScreenRelayTabId::new(&hint.mention_id));
            let profile = parse_profile_opt(args)?;
            let expected_origin = parse_url_opt(args, "expectedOrigin", bad_url)?;
            let expected_url = parse_url_opt(args, "expectedUrl", bad_url)?;
            ScreenTabRequest::ClaimExternalTab {
                engine,
                tab_id,
                profile,
                expected_origin,
                expected_url,
                mention_id,
            }
        }
        TabMethod::SelectTab => {
            let mut tab_id = parse_short_tab_id_opt(
                args,
                "tabId",
                "tabId must be a non-empty string without control characters; nothing was sent.",
                "Pass a tabId from screen.listTabs().",
            )?;
            let mut url = parse_url_opt(args, "url", bad_url)?;
            let mut mention_id = parse_short_tab_id_opt(
                args,
                "mentionId",
                "mentionId must be a non-empty string without control characters; nothing was sent.",
                "Pass a valid mentionId string.",
            )?;
            let identity = parse_short_tab_id_opt(
                args,
                "identity",
                "identity must be a non-empty string without control characters; nothing was sent.",
                "Pass a valid tab identity string.",
            )?;
            if let Some(ref mention) = mention_id {
                // Every message numbers its mentions from one, so a steer can reuse an id. The tabId then decides.
                let hints = ctx.binding_hints;
                let meant = (hints.tabs.iter().chain(&hints.clashing_tabs))
                    .filter(|t| t.mention_id == mention.as_str());
                let named = tab_id
                    .as_ref()
                    .and_then(|id| meant.clone().find(|t| t.tab_id == id.as_str()));
                if named.is_none() && hints.is_clashing(mention.as_str()) {
                    let ids: Vec<&str> = meant.map(|t| t.tab_id.as_str()).collect();
                    return Err((
                        refused(
                            "unsupported",
                            "Two messages of this turn use this mentionId for different targets; nothing was sent.",
                            &format!("Pass the tabId of the one you mean: {}.", ids.join(", ")),
                        ),
                        false,
                    ));
                }
                let Some(hint) = named.or_else(|| hints.tab_by_mention_id(mention.as_str())) else {
                    return Err((
                        refused(
                            "unsupported",
                            "The current turn has no matching server-provided tab mention; nothing was sent.",
                            "Pass a mentionId from the turn's @tab context or use tabId/url from screen.listTabs().",
                        ),
                        false,
                    ));
                };
                if let Some(ref existing) = tab_id
                    && existing.as_str() != hint.tab_id.as_str()
                {
                    return Err((
                        invalid_arg(
                            "tabId does not match the server-provided tab mention; nothing was sent.",
                            "Pass either mentionId or its matching tabId.",
                        ),
                        false,
                    ));
                }
                let Some(resolved_tab_id) = ScreenRelayTabId::new(&hint.tab_id) else {
                    return Err((
                        invalid_arg(
                            "The server-provided tab mention has an invalid tabId; nothing was sent.",
                            "Use tabId or url from screen.listTabs().",
                        ),
                        false,
                    ));
                };
                tab_id = Some(resolved_tab_id);
                url = None;
            }
            if tab_id.is_none()
                && let Some(ref ident) = identity
            {
                let table = tabs.lock().unwrap();
                if table.turn == ctx.turn_id
                    && let Some(stored) = table.tabs.get(ident.as_str())
                {
                    tab_id = Some(stored.tab.tab_id.clone());
                }
            }
            // The host alone says whether this answers the person's own mention, which lets the browser bind a tab
            // they opened. It holds however the agent named the tab, and never for a mention an agent wrote.
            mention_id = tab_id
                .as_ref()
                .and_then(|id| ctx.binding_hints.consented_tab(id.as_str()))
                .and_then(|hint| ScreenRelayTabId::new(&hint.mention_id));
            ScreenTabRequest::SelectTab {
                tab_id,
                url,
                mention_id,
                identity,
            }
        }
        _ => unreachable!("non-lifecycle method passed to lifecycle_request"),
    })
}
