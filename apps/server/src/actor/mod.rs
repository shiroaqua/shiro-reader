//! Single-owner per-user library actor, three-gate catch-up, and multi-tenant manager subsystem
//! (`§1.2.2`, `§1.5.2`, `Rule D-7(3)`, `Rule D-8(1)-(3)`, `Rule D-9(1)-(4)`).

pub(crate) mod catchup;
pub mod manager;
pub mod types;
pub mod user_actor;
pub(crate) mod user_actor_push_ops;
pub(crate) mod user_actor_wake_ops;

pub use catchup::CatchUpPlan;
pub use manager::{ActorManagerActor, ActorManagerHandle};
pub use types::{
    ActiveDeviceSession, ActorLifecycleState, SessionDriftLatch, SubscribeSessionInput,
};
pub use user_actor::{UserLibraryActor, UserLibraryHandle};
#[cfg(test)] mod user_actor_heal_tests;
#[cfg(test)] mod catchup_gates_tests;
#[cfg(test)] mod catchup_path_ab_proptest_tests;
