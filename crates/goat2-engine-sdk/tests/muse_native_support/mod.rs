use goat2_contracts::{
    EngineConfig, InputId, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId,
};
use goat2_engine_api::{
    EngineInput, EngineInputKind, LaunchSpec, McpEndpoint, ProviderTarget, SessionSpec,
    TurnSettings,
};
use serde_json::Value;
use std::path::PathBuf;

pub struct Fixture {
    pub root: PathBuf,
}
impl Fixture {
    pub fn new(scenario: Value) -> Self {
        let root = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap()
            .join(".cache/goat2/scratch/muse-native-c2")
            .join(uuid::Uuid::now_v7().to_string());
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("scenario.json"), scenario.to_string()).unwrap();
        Self { root }
    }
    pub fn spec(&self, mode: RuntimeMode) -> SessionSpec {
        let mut spec = SessionSpec::new(
            ThreadId::from("muse-native-test"),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::from("muse"),
                model_selection: model(),
                runtime_mode: mode,
                cwd: self.root.to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "dummy".into(),
            },
        );
        spec.instance = Some(ProviderTarget {
            instance_id: "muse".into(),
            launch: Some(LaunchSpec {
                binary: Some(env!("CARGO_BIN_EXE_goat2-fake-muse").into()),
                args: vec![],
                env: [
                    (
                        "GOAT2_FAKE_MUSE_SCENARIO".into(),
                        self.root
                            .join("scenario.json")
                            .to_string_lossy()
                            .into_owned(),
                    ),
                    (
                        "GOAT2_FAKE_MUSE_LOG".into(),
                        self.root
                            .join("frames.jsonl")
                            .to_string_lossy()
                            .into_owned(),
                    ),
                ]
                .into(),
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        });
        spec
    }
    pub fn frames(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.join("frames.jsonl"))
            .unwrap()
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|frame| frame["method"] == method)
            .collect()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
pub fn model() -> ModelSelection {
    ModelSelection {
        instance_id: "muse".into(),
        model: "muse-example".into(),
        options: None,
    }
}
pub fn settings(mode: RuntimeMode) -> TurnSettings {
    TurnSettings::new(model(), mode)
}
pub fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: InputId::from("i"),
        text: text.into(),
        attachments: vec![],
    }]
}
