//! Read-only and dry-run schedule MCP operations (`schedule.list`, `schedule.delivery_list`,
//! `schedule.test_filter`).

use super::*;

impl McpSurface {
    pub(super) async fn mcp_schedule_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleListArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_list(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let caller_project_id = caller_project_id_or_default(self, caller);
        let tasks = self.bot_state().scheduled_tasks();
        let listed = match args.project_id.as_deref().map(str::trim) {
            Some(project) => tasks.list_tasks(Some(project)),
            None => tasks.list_manageable_tasks(&caller_project_id),
        };
        match listed {
            Ok(tasks) => {
                let mut value = json!({ "tasks": tasks });
                if caller.kind == ThreadKind::Bot {
                    value["appEventConnections"] = event_routines::connections(self);
                }
                SurfaceResult::ok(value)
            }
            Err(e) => schedule_error_to_surface(e),
        }
    }

    pub(super) async fn mcp_schedule_delivery_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeliveryListArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_delivery_list(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let caller_project_id = caller_project_id_or_default(self, caller);
        match self
            .bot_state()
            .scheduled_tasks()
            .list_deliveries(&args.scheduled_task_id, Some(&caller_project_id))
        {
            Ok(deliveries) => {
                let seen: Vec<_> = deliveries.into_iter().map(|d| d.for_agent()).collect();
                SurfaceResult::ok(json!({ "deliveries": seen }))
            }
            Err(e) => schedule_error_to_surface(e),
        }
    }

    pub(super) async fn mcp_schedule_test_filter(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleTestFilterArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_test_filter(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        // The semantic filter sends the caller's sample to the background model.
        if args.semantic_filter.is_some() && self.keeps_workspace_data(&caller.thread_id) {
            let model = goat2_host_ports::core::git_text_context::text_generation_route(
                self.providers_service(),
                self.settings_store(),
            );
            if !model.is_some_and(|model| Host::may_send_thread_to(self, &caller.thread_id, &model))
            {
                return err(
                    ErrorCode::PermissionDenied,
                    goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
                    "This chat holds Google Workspace data that the background model may not receive.",
                );
            }
        }
        let caller_project_id = caller_project_id_or_default(self, caller);
        goat2_host_ports::core::mcp_ops::run_schedule_test_filter(
            self.bot_state().scheduled_tasks(),
            &caller_project_id,
            caller.thread_id.as_str(),
            args,
            Some(
                self.bot_state()
                    .scheduled_tasks()
                    .event_classifier_or_default(
                        self.providers_service(),
                        self.settings_store(),
                        &self.options().data_dir,
                        goat2_host_core::core::instructions::extract_reasoning_effort,
                    ),
            ),
        )
        .await
    }
}
