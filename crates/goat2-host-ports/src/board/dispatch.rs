//! Name -> handler table for the `board.*` MCP tools, shared by the MCP router and tests.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use goat2_contracts::BoardErrorCode;

use super::{BoardCaller, BoardService, BoardServiceError, BoardServiceResult};

/// One `board.*` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoardTool {
    Read,
    Post,
    Wait,
    Ack,
    Channel,
    Members,
    Join,
    Leave,
    PlanRead,
    PlanUpdate,
}

impl BoardTool {
    pub const ALL: [BoardTool; 10] = [
        Self::Read,
        Self::Post,
        Self::Wait,
        Self::Ack,
        Self::Channel,
        Self::Members,
        Self::Join,
        Self::Leave,
        Self::PlanRead,
        Self::PlanUpdate,
    ];

    /// The tool's path (`board.read`, ..., `board.plan.update`).
    pub fn path(self) -> &'static str {
        match self {
            Self::Read => "board.read",
            Self::Post => "board.post",
            Self::Wait => "board.wait",
            Self::Ack => "board.ack",
            Self::Channel => "board.channel",
            Self::Members => "board.members",
            Self::Join => "board.join",
            Self::Leave => "board.leave",
            Self::PlanRead => "board.plan.read",
            Self::PlanUpdate => "board.plan.update",
        }
    }

    pub fn from_path(path: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.path() == path)
    }

    /// Whether the tool changes the board.
    pub fn writes(self) -> bool {
        matches!(
            self,
            Self::Channel | Self::Post | Self::Ack | Self::Join | Self::Leave | Self::PlanUpdate
        )
    }
}

fn parse<T: DeserializeOwned>(tool: BoardTool, args: Value) -> BoardServiceResult<T> {
    serde_json::from_value(args).map_err(|error| {
        BoardServiceError::new(
            BoardErrorCode::InvalidInput,
            format!("{}: {error}", tool.path()),
        )
    })
}

fn encode<T: Serialize>(value: T) -> BoardServiceResult<Value> {
    serde_json::to_value(value)
        .map_err(|error| BoardServiceError::new(BoardErrorCode::Io, error.to_string()))
}

pub async fn live_members(
    host: &dyn crate::api::WsHost,
    service: &dyn BoardService,
    caller: &BoardCaller,
    args: Value,
    external: bool,
) -> BoardServiceResult<Value> {
    let mut members = service
        .members(caller, parse(BoardTool::Members, args)?)
        .await?;
    super::enrich_members(host, &mut members, external);
    encode(members)
}

/// Parse `args` as the tool's input, call the service and return the result as JSON.
pub async fn dispatch_tool(
    service: &dyn BoardService,
    caller: &BoardCaller,
    tool: BoardTool,
    args: Value,
) -> BoardServiceResult<Value> {
    match tool {
        BoardTool::Read => {
            let input: goat2_contracts::BoardReadInput = parse(tool, args)?;
            if !input.compact && input.seqs.is_empty() {
                let batch = service.read_mail_batch(caller, input).await?;
                let mut val = encode(batch.read)?;
                if batch.overflow_count > 0
                    && let Some(obj) = val.as_object_mut()
                {
                    obj.insert(
                        "overflowCount".to_owned(),
                        Value::from(batch.overflow_count),
                    );
                    if let Some(hint) = batch.continuation_hint {
                        obj.insert("continuationHint".to_owned(), Value::from(hint));
                    }
                }
                Ok(val)
            } else {
                encode(service.read(caller, input).await?)
            }
        }
        BoardTool::Post => encode(service.post(caller, parse(tool, args)?).await?),
        BoardTool::Wait => encode(service.wait(caller, parse(tool, args)?).await?),
        BoardTool::Ack => encode(service.ack(caller, parse(tool, args)?).await?),
        BoardTool::Channel => encode(service.channel(caller, parse(tool, args)?).await?),
        BoardTool::Members => encode(service.members(caller, parse(tool, args)?).await?),
        BoardTool::Join => encode(service.join(caller, parse(tool, args)?).await?),
        BoardTool::Leave => encode(service.leave(caller, parse(tool, args)?).await?),
        BoardTool::PlanRead => encode(service.plan_read(caller, parse(tool, args)?).await?),
        BoardTool::PlanUpdate => encode(service.plan_update(caller, parse(tool, args)?).await?),
    }
}
