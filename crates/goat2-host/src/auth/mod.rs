//! Host authentication helpers and short-lived single-use credential issuance.

pub mod ws_ticket;

pub use ws_ticket::{
    DEFAULT_MAX_PENDING_TICKETS, DEFAULT_WS_TICKET_TTL, MAX_WS_TICKET_TTL, MintedWsTicket,
    WS_TICKET_ENTROPY_BYTES, WS_TICKET_PATH, WsTicketError, WsTicketPrincipal, WsTicketStore,
};
