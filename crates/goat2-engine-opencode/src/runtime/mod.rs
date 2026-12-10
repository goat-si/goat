//! Runtime pieces both generations share: the server a session talks to and the HTTP and SSE
//! client to it.

pub(crate) mod http;
pub(crate) mod server;
pub(crate) mod sse;
