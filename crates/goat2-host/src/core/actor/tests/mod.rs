mod external_mcp_tests;
mod fork_guard_tests;
mod phase_tests;

#[cfg(test)]
mod screen_driver_tests {
    #[test]
    fn only_engines_with_trustworthy_approval_identity_get_screen() {
        for driver in ["codex", "claudeAgent"] {
            assert!(crate::core::actor::phase::screen_capable_driver(driver));
        }
        for driver in [
            "antigravity",
            "grok",
            "fx",
            "acpRegistry",
            "pi",
            "muse",
            "unknown",
        ] {
            assert!(!crate::core::actor::phase::screen_capable_driver(driver));
        }
    }
}

#[cfg(test)]
mod native_subagent_limit_tests {
    use crate::core::actor::phase::native_subagent_limit;
    use goat2_contracts::ThreadKind;

    /// v1 goatclaw maxLanes as nativeSubagentLimit (goatSessionConfig.ts:10-26 @ 916b5ccc1b2), as
    /// v1 with goatclaw on: a person's thread its child budget, a worker v1's worker profile (3,
    /// permissionProfiles.ts:43), a bot thread (v1 bot session 0) and an unknown kind none.
    #[test]
    fn the_limit_follows_v1s_profiles() {
        assert_eq!(native_subagent_limit(&ThreadKind::User, 4), 4);
        assert_eq!(native_subagent_limit(&ThreadKind::Worker, 4), 3);
        assert_eq!(native_subagent_limit(&ThreadKind::Bot, 4), 0);
        assert_eq!(
            native_subagent_limit(&ThreadKind::Unknown("team".into()), 4),
            0
        );
    }
}

#[cfg(test)]
mod switch_blocker_tests {
    use super::super::phase::switch_blocker;
    use goat2_contracts::{RequestId, RequestKind, RequestOpened, RunId};

    fn request(kind: RequestKind, run: Option<&str>, agent: bool) -> RequestOpened {
        RequestOpened {
            computer_use_app: None,
            opened_at: None,
            request_id: RequestId::new("req"),
            run_id: run.map(RunId::new),
            item_id: None,
            kind,
            summary: "s".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: agent.then_some(goat2_contracts::RequestOrigin::Agent),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        }
    }

    /// G16: the host answers the store's provider.switched in-flight rules (lane A) before
    /// writing, so a refused move never fences the thread.
    #[test]
    fn the_switch_waits_for_what_the_store_would_refuse() {
        let idle = goat2_contracts::Fold::default();
        assert_eq!(switch_blocker(&idle, true), None);
        let mut running = idle.clone();
        running.active_run_id = Some(RunId::new("run"));
        assert!(switch_blocker(&running, true).unwrap().contains("running"));
        let mut resend = idle.clone();
        resend
            .open_requests
            .push(request(RequestKind::Resend, Some("run"), false));
        assert!(
            switch_blocker(&resend, false)
                .unwrap()
                .contains("Resend or drop")
        );
        let mut signin = idle.clone();
        signin
            .open_requests
            .push(request(RequestKind::Signin, None, false));
        assert!(
            switch_blocker(&signin, true)
                .unwrap()
                .contains("open request")
        );
        // Before the old session ends, its own runless requests are not counted (ending it
        // closes them).
        assert_eq!(switch_blocker(&signin, false), None);
        // A usage limit and an agent's own runless ask do not hold the move (the store's rule).
        let mut others = idle.clone();
        others
            .open_requests
            .push(request(RequestKind::UsageLimit, None, false));
        others
            .open_requests
            .push(request(RequestKind::Question, None, true));
        assert_eq!(switch_blocker(&others, true), None);
    }
}
