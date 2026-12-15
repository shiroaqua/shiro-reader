//! Control Plane WebSocket (`/sync/ws`) module for `shiro-server`.

pub mod handler;
pub(crate) mod session;

pub use handler::{WsConnectionIdleTracker, dispatch_client_ws_frame, handle_sync_ws_upgrade};
