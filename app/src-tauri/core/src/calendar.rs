//! Shared date planning and calendar queries for both desktop frontends.
use chrono::{Local, NaiveDate};
use rusqlite::{Connection, Result, params};
use std::collections::BTreeMap;
pub fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}
pub fn validate_date(date: &str) -> Result<()> {
    if date.is_empty() || (date.len() == 10 && NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok())
    {
        Ok(())
    } else {
        Err(rusqlite::Error::InvalidParameterName(
            "Use a valid date in YYYY-MM-DD format".into(),
        ))
    }
}
const DAY_SQL: &str = "CASE WHEN bucket='done' THEN substr(completed_at,1,10) WHEN scheduled_date!='' THEN scheduled_date WHEN bucket='today' THEN ?1 ELSE '' END";
pub fn task_ids(conn: &Connection, date: &str) -> Result<Vec<i64>> {
    validate_date(date)?;
    if date.is_empty() {
        return Err(rusqlite::Error::InvalidParameterName(
            "Choose a date".into(),
        ));
    }
    let sql =
        format!("SELECT id FROM tasks WHERE ({DAY_SQL})=?2 ORDER BY bucket='done',position,id");
    conn.prepare(&sql)?
        .query_map(params![today(), date], |row| row.get(0))?
        .collect()
}
pub fn month_counts(conn: &Connection, month: &str) -> Result<BTreeMap<String, u32>> {
    if month.len() != 7 {
        return Err(rusqlite::Error::InvalidParameterName("Use YYYY-MM".into()));
    }
    validate_date(&format!("{month}-01"))?;
    let sql = format!(
        "SELECT day,COUNT(*) FROM (SELECT ({DAY_SQL}) AS day FROM tasks) WHERE day LIKE ?2 GROUP BY day"
    );
    conn.prepare(&sql)?
        .query_map(params![today(), format!("{month}-%")], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect()
}
pub fn set_date(conn: &Connection, id: i64, date: &str) -> Result<()> {
    validate_date(date)?;
    if conn.execute(
        "UPDATE tasks SET scheduled_date=?1 WHERE id=?2",
        params![date, id],
    )? == 0
    {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    #[test]
    fn planned_and_completed_dates_are_distinct_and_invalid_dates_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tasks.db")).unwrap();
        let task = store
            .add_task("Scheduled work", "major", "", "inbox", "", false, "")
            .unwrap();
        let future = (Local::now().date_naive() + chrono::Duration::days(10))
            .format("%Y-%m-%d")
            .to_string();
        store.schedule_task(task.id, &future).unwrap();
        assert_eq!(store.calendar_tasks(&future).unwrap()[0].id, task.id);
        assert!(store.calendar_tasks(&today()).unwrap().is_empty());
        assert_eq!(store.calendar_counts(&future[..7]).unwrap()[&future], 1);
        assert!(store.schedule_task(task.id, "2026-02-30").is_err());
        assert_eq!(
            store.get_task(task.id).unwrap().unwrap().scheduled_date,
            future
        );
        store.complete_task(task.id).unwrap();
        assert!(store.calendar_tasks(&future).unwrap().is_empty());
        assert_eq!(store.calendar_tasks(&today()).unwrap()[0].id, task.id);
    }
    #[test]
    fn unscheduled_today_tasks_remain_visible_but_unscheduled_inbox_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tasks.db")).unwrap();
        let current = store
            .add_task("Current", "support", "", "today", "", false, "")
            .unwrap();
        store
            .add_task("Inbox", "support", "", "inbox", "", false, "")
            .unwrap();
        let tasks = store.calendar_tasks(&today()).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, current.id);
    }
}
