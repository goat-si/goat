//! The production probe entry (`crate::v2::probe`, called by the factory's index.ts dispatch,
//! index.ts:191-198).

use std::{path::PathBuf, time::Duration};

use crate::{
    seam::ProbeParams,
    select::{Generation, Probed},
};

/// It uses the dispatch's selection and counts the budget from before it: with the 25 s spent it
/// answers the pending warning for the selected version and never runs the (missing) binary again.
#[tokio::test(start_paused = true)]
async fn the_dispatch_entry_uses_its_selection_and_start_time() {
    let started = tokio::time::Instant::now();
    tokio::time::advance(Duration::from_secs(26)).await;
    let params = ProbeParams {
        instance_id: "opencode".into(),
        cwd: None,
        launch: Some(
            goat2_engine_api::LaunchSpec {
                binary: Some(PathBuf::from("/nonexistent/goat2-opencode-probe-test")),
                ..Default::default()
            }
            .into(),
        ),
        external: None,
    };
    let selected = Probed {
        generation: Generation::V2,
        version: "2.0.28".into(),
    };
    let report = crate::v2::probe(params, selected, started).await.unwrap();
    let json = serde_json::to_value(&report.probe).unwrap();
    assert_eq!(json["status"], "warning");
    assert_eq!(json["version"], "2.0.28");
    assert_eq!(json["installed"], true);
    assert_eq!(json["message"], super::PENDING);
    assert!(report.capabilities.is_some());
}
