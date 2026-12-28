//! The tables of a tenant before KAIROS-T-0894, for a test of an older
//! migration: `adrs` has a board and a column, an ADR board can be live, and
//! no ADR has a state.

use diesel::connection::SimpleConnection;
use diesel::pg::PgConnection;

/// Run the two down migrations, the newest first. The search path is the
/// schema of the tenant.
pub fn back(conn: &mut PgConnection) {
    for down in [
        include_str!("../../migrations/tenant/2026-12-28-000700_adrs_have_no_board/down.sql"),
        include_str!("../../migrations/tenant/2026-12-28-000600_adr_state/down.sql"),
    ] {
        conn.batch_execute(down)
            .expect("the tables before KAIROS-T-0894");
    }
}
