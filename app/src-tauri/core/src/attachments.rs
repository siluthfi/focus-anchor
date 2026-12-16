//! Small task images live in SQLite so task edits, backups and deletion stay atomic.
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

pub const MAX_IMAGES: usize = 6;
pub const MAX_BYTES: usize = 10 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskImage {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}
impl TaskImage {
    pub fn new(name: &str, bytes: Vec<u8>) -> Result<Self, String> {
        let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            "image/jpeg"
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            "image/webp"
        } else {
            return Err("Choose a PNG, JPEG, or WebP image.".into());
        };
        let image = Self {
            name: name.chars().filter(|c| !c.is_control()).take(160).collect(),
            mime: mime.into(),
            bytes,
        };
        image.validate()?;
        Ok(image)
    }
    fn validate(&self) -> Result<(), String> {
        if self.bytes.len() > MAX_BYTES {
            return Err("Each image must be 10 MB or smaller.".into());
        }
        let dimensions =
            imagesize::blob_size(&self.bytes).map_err(|_| "Cannot read this image.")?;
        if dimensions.width == 0
            || dimensions.height == 0
            || dimensions.width.saturating_mul(dimensions.height) > 40_000_000
        {
            return Err("Image is too large. Use at most 40 megapixels.".into());
        }
        Ok(())
    }
}
pub fn validate(images: &[TaskImage]) -> Result<(), String> {
    if images.len() > MAX_IMAGES {
        return Err("A task can have up to 6 images.".into());
    }
    for image in images {
        image.validate()?;
        let valid_type = image.bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || image.bytes.starts_with(b"\xff\xd8\xff")
            || (image.bytes.starts_with(b"RIFF") && image.bytes.get(8..12) == Some(b"WEBP"));
        if !valid_type {
            return Err("Choose a PNG, JPEG, or WebP image.".into());
        }
    }
    Ok(())
}
pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS task_images(task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE, position INTEGER NOT NULL, name TEXT NOT NULL, mime TEXT NOT NULL, bytes BLOB NOT NULL, PRIMARY KEY(task_id,position)); CREATE TRIGGER IF NOT EXISTS task_images_delete AFTER DELETE ON tasks BEGIN DELETE FROM task_images WHERE task_id=OLD.id; END;")
}
pub fn list(conn: &Connection, task_id: i64) -> rusqlite::Result<Vec<TaskImage>> {
    conn.prepare("SELECT name,mime,bytes FROM task_images WHERE task_id=?1 ORDER BY position")?
        .query_map([task_id], |row| {
            Ok(TaskImage {
                name: row.get(0)?,
                mime: row.get(1)?,
                bytes: row.get(2)?,
            })
        })?
        .collect()
}
pub fn replace(conn: &Connection, task_id: i64, images: &[TaskImage]) -> rusqlite::Result<()> {
    validate(images).map_err(rusqlite::Error::InvalidParameterName)?;
    if !conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)",
        [task_id],
        |row| row.get::<_, bool>(0),
    )? {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    conn.execute(
        "DELETE FROM task_images WHERE task_id=?1 AND position>=?2",
        params![task_id, images.len() as i64],
    )?;
    for (position, image) in images.iter().enumerate() {
        let image = TaskImage::new(&image.name, image.bytes.clone())
            .map_err(rusqlite::Error::InvalidParameterName)?;
        conn.execute(
            "INSERT INTO task_images(task_id,position,name,mime,bytes) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(task_id,position) DO UPDATE SET name=excluded.name,mime=excluded.mime,bytes=excluded.bytes WHERE task_images.name<>excluded.name OR task_images.mime<>excluded.mime OR task_images.bytes<>excluded.bytes",
            params![
                task_id,
                position as i64,
                image.name,
                image.mime,
                image.bytes
            ],
        )?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn png() -> TaskImage {
        // A valid 1×1 PNG, with real image bytes for renderer and persistence checks.
        let bytes = vec![
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 11, 73, 68, 65, 84, 120, 156, 99, 96, 0, 2,
            0, 0, 5, 0, 1, 165, 246, 69, 64, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ];
        TaskImage::new("image.png", bytes).unwrap()
    }
    #[test]
    fn images_round_trip_replace_and_delete_with_the_task() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE tasks(id INTEGER PRIMARY KEY); INSERT INTO tasks VALUES(1);").unwrap();
        init(&conn).unwrap();
        replace(&conn, 1, &[png()]).unwrap();
        assert_eq!(list(&conn, 1).unwrap()[0].bytes, png().bytes);
        let writes = conn.total_changes();
        replace(&conn, 1, &[png()]).unwrap();
        assert_eq!(conn.total_changes(), writes);
        replace(&conn, 1, &[]).unwrap();
        assert!(list(&conn, 1).unwrap().is_empty());
        replace(&conn, 1, &[png()]).unwrap();
        conn.execute("DELETE FROM tasks WHERE id=1", []).unwrap();
        assert!(list(&conn, 1).unwrap().is_empty());
    }
    #[test]
    fn invalid_images_and_limits_are_rejected_before_replacing() {
        assert!(TaskImage::new("fake.png", b"not an image".to_vec()).is_err());
        assert!(validate(&vec![png(); MAX_IMAGES + 1]).is_err());
        let mut image = png();
        image.bytes.resize(MAX_BYTES + 1, 0);
        assert!(validate(&[image]).is_err());
    }
    #[test]
    fn failed_task_edit_rolls_back_task_and_images() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = crate::Store::open(&dir.path().join("data.db")).unwrap();
        let mut created = 0;
        let result = store.with_images::<()>(&[png()], |store| {
            let task =
                store.add_task_on("Image task", "support", "", "inbox", "", false, "", "")?;
            created = task.id;
            Err(rusqlite::Error::InvalidQuery)
        });
        assert!(result.is_err());
        assert!(store.get_task(created).unwrap().is_none());
        assert!(store.task_images(created).unwrap().is_empty());
        let id = store
            .with_images(&[png()], |store| {
                let task =
                    store.add_task_on("Saved image", "support", "", "inbox", "", false, "", "")?;
                Ok((task.id, task.id))
            })
            .unwrap();
        assert_eq!(store.task_images(id).unwrap().len(), 1);
        assert!(store.get_task(id).unwrap().is_some());
    }
    #[test]
    fn interruption_and_images_share_one_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = crate::Store::open(&dir.path().join("data.db")).unwrap();
        let first = store
            .add_task_on("Original", "support", "", "today", "", false, "", "")
            .unwrap();
        let result = store.with_images::<()>(&[png()], |store| {
            store.interrupt_with_new_task_on("Interrupted draft", "support", "", "", "", "")?;
            Err(rusqlite::Error::InvalidQuery)
        });
        assert!(result.is_err());
        assert_eq!(store.get_active_task().unwrap().unwrap().id, first.id);
        let interrupted = store
            .with_images(&[png()], |store| {
                let pair = store.interrupt_with_new_task_on(
                    "Saved interruption",
                    "support",
                    "",
                    "",
                    "",
                    "",
                )?;
                Ok((pair.0.id, pair.0.id))
            })
            .unwrap();
        assert_eq!(store.task_images(interrupted).unwrap().len(), 1);
        assert_eq!(store.get_active_task().unwrap().unwrap().id, interrupted);
    }
}
