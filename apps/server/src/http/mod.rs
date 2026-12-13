//! Lock-free Axum [`ServerAppState`] and Control/Content Plane HTTP route assembly for
//! `shiro-server`.

pub mod auth_routes;
pub mod cas_routes;

use std::sync::Arc;

use axum::{
    Router,
    routing::{get, head, post},
};
use shiro_domain::ServerId;
use shiro_protocol::{
    ROUTE_AUTH_LOGIN, ROUTE_AUTH_LOGOUT, ROUTE_AUTH_REFRESH, ROUTE_CAS_BLOB, ROUTE_CAS_COVER,
    ROUTE_SYNC_WS, ROUTE_SYSTEM_INFO,
};
use tower::ServiceBuilder;
use tower_http::{cors::CorsLayer, trace::TraceLayer};

use crate::{
    ActorManagerHandle, CasIngestionGate, IdentityAuthHandle, ServerCasStore, ServerRuntimeConfig,
};

/// Shared Axum application state holding only immutable config, lock-free stores, and bounded
/// actor handles (zero shared locks per `VETO-2.1`).
#[derive(Clone)]
pub struct ServerAppState {
    pub server_id: ServerId,
    pub config: Arc<ServerRuntimeConfig>,
    pub identity_auth: IdentityAuthHandle,
    pub actor_manager: ActorManagerHandle,
    pub cas_store: Arc<ServerCasStore>,
    pub ingestion_gate: Arc<CasIngestionGate>,
}

/// Builds the Axum HTTP router covering instance discovery, Identity Auth, and CAS blob/cover
/// endpoints using shared `shiro_protocol` route constants.
pub fn build_http_routes() -> Router<ServerAppState> {
    Router::new()
        .route(ROUTE_SYSTEM_INFO, get(auth_routes::handle_system_info))
        .route(ROUTE_AUTH_LOGIN, post(auth_routes::handle_auth_login))
        .route(ROUTE_AUTH_REFRESH, post(auth_routes::handle_auth_refresh))
        .route(ROUTE_AUTH_LOGOUT, post(auth_routes::handle_auth_logout))
        .route(
            ROUTE_CAS_BLOB,
            head(cas_routes::handle_cas_head)
                .put(cas_routes::handle_cas_put)
                .get(cas_routes::handle_cas_get),
        )
        .route(ROUTE_CAS_COVER, get(cas_routes::handle_cas_cover_get))
}

/// Builds the top-level Axum [`Router`] combining Control/Content Plane HTTP routes, the
/// `/sync/ws` WebSocket upgrade route, HTTP tracing and CORS middleware layers, and the shared
/// [`ServerAppState`].
pub fn build_router(state: ServerAppState) -> Router {
    build_http_routes()
        .route(ROUTE_SYNC_WS, get(crate::ws::handler::handle_sync_ws_upgrade))
        .layer(
            ServiceBuilder::new()
                .layer(TraceLayer::new_for_http())
                .layer(CorsLayer::new()),
        )
        .with_state(state)
}
