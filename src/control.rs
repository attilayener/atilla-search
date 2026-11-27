//! Crawler kontrol durumu: IDLE / STARTING / DISCOVERING / CRAWLING / PAUSED /
//! STOPPING / STOPPED / ERROR / COMPLETED.
//! Python API ve CLI `desired` yazar; Rust daemon `actual` yazar ve ikisini de
//! 300ms'de bir yoklar. SQLite oldugu icin process'ler arasi calisir ve
//! program kapansa bile durum kaybolmaz.

use crate::db::{unix_now, Db};
use rusqlite::params;

pub const DESIRED_IDLE: &str = "IDLE";
pub const DESIRED_RUN: &str = "RUN";
pub const DESIRED_PAUSE: &str = "PAUSE";
pub const DESIRED_STOP: &str = "STOP";

pub const ACTUAL_IDLE: &str = "IDLE";
pub const ACTUAL_STARTING: &str = "STARTING";
pub const ACTUAL_DISCOVERING: &str = "DISCOVERING";
pub const ACTUAL_CRAWLING: &str = "CRAWLING";
pub const ACTUAL_PAUSED: &str = "PAUSED";
pub const ACTUAL_STOPPING: &str = "STOPPING";
pub const ACTUAL_STOPPED: &str = "STOPPED";
pub const ACTUAL_ERROR: &str = "ERROR";
pub const ACTUAL_COMPLETED: &str = "COMPLETED";

#[derive(Debug, Clone, PartialEq)]
pub struct ControlState {
    pub desired: String,
    pub actual: String,
}

pub fn set_desired(db: &Db, desired: &str) {
    let conn = db.conn();
    let _ = conn.execute(
        "UPDATE control SET desired = ?1, updated_at = ?2 WHERE id = 1",
        params![desired, unix_now()],
    );
}

pub fn set_actual(db: &Db, actual: &str) {
    let conn = db.conn();
    let _ = conn.execute(
        "UPDATE control SET actual = ?1, updated_at = ?2 WHERE id = 1",
        params![actual, unix_now()],
    );
}

pub fn get(db: &Db) -> ControlState {
    let conn = db.conn();
    conn.query_row(
        "SELECT desired, actual FROM control WHERE id = 1",
        [],
        |r| {
            Ok(ControlState {
                desired: r.get(0)?,
                actual: r.get(1)?,
            })
        },
    )
    .unwrap_or(ControlState {
        desired: DESIRED_IDLE.into(),
        actual: ACTUAL_IDLE.into(),
    })
}
