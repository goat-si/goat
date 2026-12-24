//! Cloud agent steps (`cloud_agent`), run with this machine's accounts by the runtime the facade installs.

use super::*;

pub(super) async fn run(host: &Host, request: &goat2_contracts::CloudAgentRequest) -> CommandReply {
    let call = goat2_host_ports::cloud::CloudCall {
        accounts: &*host.inner.providers,
        holder: crate::api::WsHost::this_machine(host),
    };
    goat2_host_ports::cloud::answer(host.inner.opts.cloud_runtime.as_ref(), call, request).await
}
