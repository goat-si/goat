//! Lane W2-B12: the host's tool-less classifier for connector auto review.
//!
//! It asks the host's background text-generation model (the same one-shot structured generation
//! commit messages use, outside any thread, with no tools that act, in an empty private folder)
//! for `{verdict, confidence, reason}`. The connector layer bounds it to 3 seconds and escalates on
//! any error, timeout, low confidence, unknown verdict or extra field
//! ([crate::connectors::auto_review::AutoReviewEvaluator]).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::future::BoxFuture;
use goat2_host_engines::providers::Providers;
use goat2_host_kit::settings::SettingsStore;
use serde_json::Value;

use crate::connectors::ConnectorService;
use crate::connectors::auto_review::{
    AutoReviewClassifier, AutoReviewRequest, output_schema, prompt,
};

struct HostAutoReviewClassifier {
    providers: Arc<Providers>,
    settings: Arc<SettingsStore>,
    scratch: PathBuf,
    may_review: MayReview,
}

/// Whether the arguments of a call (thread id, connector id) may go to this background model.
pub type MayReview =
    Arc<dyn Fn(&str, &str, &goat2_contracts::ModelSelection) -> bool + Send + Sync>;

/// Gives `svc` the host's classifier (the background model of Settings > Models).
pub fn install(
    svc: &ConnectorService,
    providers: &Arc<Providers>,
    settings: &Arc<SettingsStore>,
    data_dir: &Path,
    may_review: MayReview,
) {
    svc.set_auto_review_classifier(Arc::new(HostAutoReviewClassifier {
        providers: providers.clone(),
        settings: settings.clone(),
        scratch: data_dir.join("connector-auto-review"),
        may_review,
    }));
}

impl AutoReviewClassifier for HostAutoReviewClassifier {
    fn classify(&self, req: AutoReviewRequest) -> BoxFuture<'static, Result<Value, String>> {
        let (providers, settings, scratch) = (
            self.providers.clone(),
            self.settings.clone(),
            self.scratch.clone(),
        );
        let may_review = self.may_review.clone();
        Box::pin(async move {
            // Refused or unknown: the evaluator asks a person instead.
            if !super::git_text_context::text_generation_route(&providers, &settings)
                .is_some_and(|model| may_review(&req.thread_id, &req.connector_id, &model))
            {
                return Err("the background model may not see this call".to_owned());
            }
            if !super::git_text_context::providers_ready(&providers, &settings) {
                return Err("no background model is ready".to_owned());
            }
            std::fs::create_dir_all(&scratch).map_err(|_| "no private folder".to_owned())?;
            super::git_text_context::generate_git_text(
                &providers,
                &settings,
                &scratch,
                &prompt(&req),
                output_schema(),
                // A quick verdict: the lowest effort the model offers by name.
                |_| Some("low".to_owned()),
                // The evaluator parses strictly and escalates on anything else.
                |_, answer| answer.is_object(),
            )
            .await
            .map_err(|e| e.to_string())
        })
    }
}
