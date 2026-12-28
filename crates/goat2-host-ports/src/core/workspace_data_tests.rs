//! A person turns the check on while data is on its way into a chat in full access.

use std::cell::Cell;

use goat2_host_store::LaneAStore;
use serde_json::json;

use super::*;

/// A host whose person turns the check on right after the next mark is written. No AI account here
/// may have the data.
struct TurnedOn {
    _dir: tempfile::TempDir,
    store: LaneAStore,
    is_on: Cell<bool>,
    turns_on: bool,
}

impl WorkspaceData for TurnedOn {
    fn threads(&self) -> &dyn ThreadStore {
        &self.store
    }
    fn connector_service(&self) -> Option<&ConnectorService> {
        None
    }
    fn host_settings(&self) -> HostSettings {
        HostSettings {
            enforce_workspace_transfer_in_full_access: self.is_on.get(),
            ..HostSettings::default()
        }
    }
    fn write_lines(&self, id: &ThreadId, lines: Vec<LogEvent>) -> StoreResult<()> {
        self.store.append(id, lines)?;
        self.is_on.set(self.turns_on);
        Ok(())
    }
    fn write_lines_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        lines: Vec<LogEvent>,
    ) -> StoreResult<bool> {
        Ok(self.store.append_if(id, expected, lines)?.is_some())
    }
    fn data_refusal(&self, data: &WorkspaceSet, _: &ModelSelection) -> Option<TransferRefusal> {
        (!data.is_empty()).then_some(TransferRefusal::Unavailable)
    }
}

fn host(turns_on: bool) -> (TurnedOn, [ThreadId; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let ids = [("thr_mail", vec!["gmail"]), ("thr_reader", vec![])].map(|(id, connectors)| {
        let created = json!({
            "kind": "user", "title": "A chat", "projectId": null, "botId": null, "parent": null,
            "engine": {
                "providerInstanceId": "codex",
                "modelSelection": {"instanceId": "codex", "model": "a-model"},
                "runtimeMode": "full-access", "cwd": "/tmp"
            },
            "followUpMode": "steer", "googleWorkspaceConnectors": connectors
        });
        let id = ThreadId::from(id);
        (store.create(&id, serde_json::from_value(created).unwrap())).unwrap();
        id
    });
    let host = TurnedOn {
        _dir: dir,
        store,
        is_on: Cell::new(false),
        turns_on,
    };
    (host, ids)
}

#[test]
fn full_access_lets_data_in_and_marks_the_reader() {
    let (host, [mail, reader]) = host(false);
    assert_eq!(host.admit_into_thread(&reader, [&mail]), Ok(()));
    assert!(!host.withholds_from(&mail, &reader));
    let held = host.workspace_data_of(&reader).unwrap();
    assert_eq!(held, WorkspaceSet::from(["gmail".to_owned()]));
}

#[test]
fn data_does_not_pass_when_the_check_is_turned_on_while_it_is_marked() {
    let refused = Err(TransferRefusal::Unavailable);
    let (h, [mail, reader]) = host(true);
    assert_eq!(h.admit_into_thread(&reader, [&mail]), refused);
    let (h, [mail, reader]) = host(true);
    assert_eq!(h.admit_from_senders(&reader, [&mail]), refused);
    let (h, [_, reader]) = host(true);
    assert_eq!(h.admit_server_data(&reader, "gmail"), refused);
    let (h, [mail, reader]) = host(true);
    assert!(h.withholds_from(&mail, &reader));
}
