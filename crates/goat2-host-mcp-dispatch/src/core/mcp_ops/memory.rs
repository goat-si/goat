//! Memory MCP operations (`memory.search`, `memory.read`, `memory.edit`, `memory.remember`,
//! `memory.forget`, `memory.source`, `memory.status`).

use super::*;
use crate::memory::access::BotMemoryScope;

impl McpSurface {
    fn authorize_memory_scope(
        &self,
        caller: &Caller,
        writes_shared_memory: bool,
    ) -> Result<BotMemoryScope, Box<SurfaceResult>> {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return Err(Box::new(denied));
        }
        if writes_shared_memory && let Some(denied) = workspace_memory_denial(self, caller) {
            return Err(Box::new(denied));
        }
        Ok(caller_bot_memory_scope(self, caller))
    }

    pub(super) async fn mcp_memory_search(
        &self,
        caller: &Caller,
        args: crate::api::MemorySearchArgs,
    ) -> SurfaceResult {
        let bot_scope = match self.authorize_memory_scope(caller, false) {
            Ok(scope) => scope,
            Err(denied) => return *denied,
        };
        crate::memory::mcp::handle_search_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            &bot_scope,
        )
        .await
    }

    pub(super) async fn mcp_memory_read(
        &self,
        caller: &Caller,
        args: crate::api::MemoryReadArgs,
    ) -> SurfaceResult {
        let bot_scope = match self.authorize_memory_scope(caller, false) {
            Ok(scope) => scope,
            Err(denied) => return *denied,
        };
        crate::memory::mcp::handle_read_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            &bot_scope,
        )
        .await
    }

    pub(super) async fn mcp_memory_edit(
        &self,
        caller: &Caller,
        args: crate::api::MemoryEditArgs,
    ) -> SurfaceResult {
        let bot_scope = match self.authorize_memory_scope(caller, true) {
            Ok(scope) => scope,
            Err(denied) => return *denied,
        };
        crate::memory::mcp::handle_edit_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            &bot_scope,
        )
        .await
    }

    pub(super) async fn mcp_memory_remember(
        &self,
        caller: &Caller,
        args: crate::api::MemoryRememberArgs,
        derive_default_project: impl FnOnce() -> Option<String>,
    ) -> SurfaceResult {
        let bot_scope = match self.authorize_memory_scope(caller, true) {
            Ok(scope) => scope,
            Err(denied) => return *denied,
        };
        let default_project = derive_default_project();
        crate::memory::mcp::handle_remember_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            default_project,
            &bot_scope,
        )
        .await
    }

    pub(super) async fn mcp_memory_forget(
        &self,
        caller: &Caller,
        args: crate::api::MemoryForgetArgs,
    ) -> SurfaceResult {
        let bot_scope = match self.authorize_memory_scope(caller, false) {
            Ok(scope) => scope,
            Err(denied) => return *denied,
        };
        crate::memory::mcp::handle_forget_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            &bot_scope,
        )
        .await
    }

    pub(super) async fn mcp_memory_source(
        &self,
        caller: &Caller,
        args: crate::api::MemorySourceArgs,
    ) -> SurfaceResult {
        let bot_scope = match self.authorize_memory_scope(caller, false) {
            Ok(scope) => scope,
            Err(denied) => return *denied,
        };
        crate::memory::mcp::handle_source_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            &bot_scope,
        )
        .await
    }

    pub(super) async fn mcp_memory_status(
        &self,
        caller: &Caller,
        _args: crate::api::MemoryStatusArgs,
    ) -> SurfaceResult {
        let bot_scope = match self.authorize_memory_scope(caller, false) {
            Ok(scope) => scope,
            Err(denied) => return *denied,
        };
        crate::memory::mcp::handle_status_with_scope(
            self.secrets_state().memory(),
            caller,
            &bot_scope,
        )
        .await
    }
}
