//! Per-entity repository modules.
//!
//! Each module owns the queries for one (or a few closely-related) entities
//! of the data model. Functions return lanting-core domain types (e.g. `UserId`,
//! `AgentId`) — internal DTOs use raw `Uuid` and convert at the boundary.

use uuid::Uuid;

use crate::DbError;

pub mod agent_secrets;
pub mod agents;
pub mod audit;
pub mod channel_access;
pub mod credential_usage;
pub mod credentials;
pub mod cron;
pub mod cross_agent_queries;
pub mod logins;
pub mod person_requests;
pub mod roles;
pub mod tasks;
pub mod team_memberships;
pub mod teams;
pub mod users;
pub mod webhooks;

/// Parse a UUID from a database column we own. Values are written by us as
/// UUID v7, so a parse error indicates a corrupted or externally-modified row.
fn parse_db_uuid(s: &str, column: &'static str) -> Result<Uuid, DbError> {
    Uuid::parse_str(s).map_err(|e| DbError::InvalidValue {
        column,
        message: e.to_string(),
    })
}
