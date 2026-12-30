//! Local ratings, color labels and optional recent files. Entries refer to
//! paths. Edits and removals never delete the underlying image.
pub mod duplicates;
use crate::{Result, ToolError};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
const ID: i64 = 0x474c4341;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Label {
    pub favorite: bool,
    pub rating: u8,
    pub color: u8,
}
impl Label {
    pub fn marked(self) -> bool {
        self.favorite || self.rating > 0 || self.color > 0
    }
}
#[derive(Clone, Debug)]
pub struct Record {
    pub path: PathBuf,
    pub label: Label,
    pub recent: bool,
}
#[derive(Clone, Debug)]
pub struct Transfer {
    pub id: i64,
    pub origin: PathBuf,
    pub target: PathBuf,
    pub digest: String,
    pub recycled: bool,
}
#[derive(Debug, Default)]
pub struct List {
    pub track: bool,
    pub items: Vec<Record>,
    pub moves: Vec<Transfer>,
}
fn invalid(msg: &str) -> ToolError {
    ToolError::Invalid(msg.into())
}
fn db(_: rusqlite::Error) -> ToolError {
    invalid("本地图片目录正忙或已损坏，未执行请求")
}
fn key(path: &Path) -> Result<&str> {
    path.to_str()
        .filter(|v| v.len() <= 32768 && path.is_absolute())
        .ok_or_else(|| invalid("请使用有效的完整图片路径"))
}
#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub path: PathBuf,
    pub page: usize,
    pub offset: u16,
}
pub struct Store(Connection);
impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut c = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(db)?;
        c.busy_timeout(Duration::from_millis(120)).map_err(db)?;
        c.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA secure_delete=ON;")
            .map_err(db)?;
        c.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH, 160 * 1024)
            .map_err(db)?;
        let tx = c
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db)?;
        let id: i64 = tx
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .map_err(db)?;
        if id == 0
            && tx
                .query_row("SELECT count(*) FROM sqlite_schema", [], |r| {
                    r.get::<_, u32>(0)
                })
                .map_err(db)?
                == 0
        {
            tx.execute_batch(&format!("
            CREATE TABLE preferences(track INTEGER NOT NULL DEFAULT 0);
            INSERT INTO preferences DEFAULT VALUES;
            CREATE TABLE images(path TEXT PRIMARY KEY,star INTEGER DEFAULT 0,rating INTEGER DEFAULT 0,color INTEGER DEFAULT 0,seen INTEGER DEFAULT 0);
            CREATE TABLE transfers(id INTEGER PRIMARY KEY AUTOINCREMENT,origin TEXT NOT NULL,target TEXT NOT NULL,digest TEXT NOT NULL,recycled INTEGER NOT NULL);
            PRAGMA application_id={ID};PRAGMA user_version=1;")).map_err(db)?;
        } else if id != ID
            || tx
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .map_err(db)?
                != 1
        {
            return Err(invalid("本地图片库格式不受支持，已保留原文件"));
        }
        tx.execute_batch("CREATE TABLE IF NOT EXISTS bookmarks(id INTEGER PRIMARY KEY, series TEXT UNIQUE, path TEXT, page INTEGER, offset INTEGER)").map_err(db)?;
        tx.commit().map_err(db)?;
        Ok(Self(c))
    }
    pub fn bookmark(&self, series: &Path) -> Result<Option<Bookmark>> {
        self.0
            .query_row(
                "SELECT path,page,offset FROM bookmarks WHERE series=?1",
                [key(series)?],
                |r| {
                    Ok(Bookmark {
                        path: r.get::<_, String>(0)?.into(),
                        page: r.get(1)?,
                        offset: r.get::<_, u16>(2)?.min(10000),
                    })
                },
            )
            .optional()
            .map_err(db)
    }
    pub fn save_bookmark(&mut self, series: &Path, item: Option<&Bookmark>) -> Result<()> {
        let tx = self.0.transaction().map_err(db)?;
        if let Some(item) = item {
            tx.execute(
                "INSERT OR REPLACE INTO bookmarks(series,path,page,offset) VALUES(?1,?2,?3,?4)",
                params![
                    key(series)?,
                    key(&item.path)?,
                    item.page,
                    item.offset.min(10000)
                ],
            )
            .map_err(db)?;
            tx.execute("DELETE FROM bookmarks WHERE id NOT IN(SELECT id FROM bookmarks ORDER BY id DESC LIMIT 100)",[]).map_err(db)?;
        } else {
            tx.execute("DELETE FROM bookmarks WHERE series=?1", [key(series)?])
                .map_err(db)?;
        }
        tx.commit().map_err(db)
    }
    pub fn clear_bookmarks(&self) -> Result<()> {
        self.0.execute("DELETE FROM bookmarks", []).map_err(db)?;
        Ok(())
    }
    pub fn tracking(&self) -> Result<bool> {
        self.0
            .query_row("SELECT track FROM preferences", [], |r| r.get(0))
            .map_err(db)
    }
    pub fn recent(&mut self, path: &Path) -> Result<()> {
        if !self.tracking()? {
            return Ok(());
        }
        let tx = self.0.transaction().map_err(db)?;
        tx.execute(
            "INSERT INTO images(path,seen) VALUES(?1,(SELECT coalesce(max(seen),0)+1 FROM images))
            ON CONFLICT(path) DO UPDATE SET seen=excluded.seen",
            [key(path)?],
        )
        .map_err(db)?;
        tx.execute_batch("UPDATE images SET seen=0 WHERE seen>0 AND path NOT IN(SELECT path FROM images ORDER BY seen DESC LIMIT 100);
            DELETE FROM images WHERE seen=0 AND star=0 AND rating=0 AND color=0;").map_err(db)?;
        tx.commit().map_err(db)
    }
    pub fn set_tracking(&self, track: bool) -> Result<()> {
        self.0
            .execute("UPDATE preferences SET track=?1", [track])
            .map_err(db)?;
        Ok(())
    }
    pub fn clear_recents(&self) -> Result<()> {
        self.0
            .execute_batch(
                "BEGIN IMMEDIATE;UPDATE images SET seen=0;
            DELETE FROM images WHERE star=0 AND rating=0 AND color=0;COMMIT;",
            )
            .map_err(db)
    }
    pub fn get(&self, path: &Path) -> Result<Label> {
        self.0
            .query_row(
                "SELECT star,rating,color FROM images WHERE path=?1",
                [key(path)?],
                |r| {
                    Ok(Label {
                        favorite: r.get(0)?,
                        rating: r.get::<_, u8>(1)?.min(5),
                        color: r.get::<_, u8>(2)?.min(6),
                    })
                },
            )
            .optional()
            .map(|l| l.unwrap_or_default())
            .map_err(db)
    }
    pub fn set(&mut self, path: &Path, label: Label) -> Result<()> {
        if label.rating > 5 || label.color > 6 {
            return Err(invalid("评分或颜色标记无效"));
        }
        let tx = self.0.transaction().map_err(db)?;
        tx.execute("INSERT INTO images(path,star,rating,color) VALUES(?1,?2,?3,?4)
            ON CONFLICT(path) DO UPDATE SET star=excluded.star,rating=excluded.rating,color=excluded.color",
            params![key(path)?,label.favorite,label.rating,label.color]).map_err(db)?;
        tx.execute(
            "DELETE FROM images WHERE path=?1 AND seen=0 AND star=0 AND rating=0 AND color=0",
            [key(path)?],
        )
        .map_err(db)?;
        if tx
            .query_row(
                "SELECT count(*) FROM images WHERE star OR rating OR color",
                [],
                |r| r.get::<_, u32>(0),
            )
            .map_err(db)?
            > 5000
        {
            return Err(invalid("已达到 5000 项标记上限"));
        }
        tx.commit().map_err(db)
    }
    pub fn list(&self) -> Result<List> {
        let mut list = List {
            track: self.tracking()?,
            ..Default::default()
        };
        let mut stmt=self.0.prepare("SELECT path,star,rating,color,seen>0 FROM images ORDER BY seen DESC,star DESC,rating DESC,path LIMIT 5100").map_err(db)?;
        let mut used = 0;
        for row in stmt
            .query_map([], |r| {
                Ok(Record {
                    path: r.get::<_, String>(0)?.into(),
                    label: Label {
                        favorite: r.get(1)?,
                        rating: r.get::<_, u8>(2)?.min(5),
                        color: r.get::<_, u8>(3)?.min(6),
                    },
                    recent: r.get(4)?,
                })
            })
            .map_err(db)?
        {
            let entry = row.map_err(db)?;
            used += key(&entry.path)?.len();
            if used > 12 * 1024 * 1024 {
                return Err(invalid("本地目录路径过多，请分组管理"));
            }
            list.items.push(entry);
        }
        let mut stmt=self.0.prepare("SELECT id,origin,target,digest,recycled FROM transfers ORDER BY id DESC LIMIT 1000").map_err(db)?;
        for row in stmt
            .query_map([], |r| {
                Ok(Transfer {
                    id: r.get(0)?,
                    origin: r.get::<_, String>(1)?.into(),
                    target: r.get::<_, String>(2)?.into(),
                    digest: r.get(3)?,
                    recycled: r.get(4)?,
                })
            })
            .map_err(db)?
        {
            let entry = row.map_err(db)?;
            used += key(&entry.origin)?.len() + key(&entry.target)?.len() + entry.digest.len();
            if used > 20 * 1024 * 1024 {
                return Err(invalid("路径记录超过限制"));
            }
            list.moves.push(entry);
        }
        Ok(list)
    }
    pub fn retarget(&mut self, origin: &Path, target: &Path) -> Result<()> {
        self.retarget_many([(origin, target)])
    }
    /// Batch rename has already committed the files. Move all corresponding
    /// bookmarks and labels in a single database transaction on the worker.
    pub fn retarget_many<'a>(
        &mut self,
        pairs: impl IntoIterator<Item = (&'a Path, &'a Path)>,
    ) -> Result<()> {
        let tx = self.0.transaction().map_err(db)?;
        for (origin, target) in pairs {
            let (from, to) = (key(origin)?, key(target)?);
            tx.execute(
                "UPDATE OR REPLACE images SET path=?1 WHERE path=?2",
                params![to, from],
            )
            .map_err(db)?;
            // A multi-page document owns its series. Single images share a series
            // with their directory. Keep a destination folder's existing bookmark
            // intact and retain the source offset for an eventual undo.
            tx.execute(
                "UPDATE OR IGNORE bookmarks SET series=?1 WHERE series=?2 AND path=?2",
                params![to, from],
            )
            .map_err(db)?;
            if let (Some(a), Some(b)) = (origin.parent(), target.parent())
                && a != b
            {
                tx.execute(
                    "UPDATE OR IGNORE bookmarks SET series=?1 WHERE series=?2 AND path=?3",
                    params![key(b)?, key(a)?, from],
                )
                .map_err(db)?;
            }
            tx.execute(
                "UPDATE bookmarks SET path=?1 WHERE path=?2",
                params![to, from],
            )
            .map_err(db)?;
        }
        tx.commit().map_err(db)
    }
    /// Reserve recovery information before changing the file. A crash can
    /// leave an extra record, never an unrecorded file in the recovery folder.
    pub fn remember(&mut self, entry: &Transfer) -> Result<i64> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db)?;
        if tx
            .query_row("SELECT count(*) FROM transfers", [], |r| r.get::<_, u32>(0))
            .map_err(db)?
            >= 1000
        {
            return Err(invalid("请先核对和整理移动记录"));
        }
        tx.execute(
            "INSERT INTO transfers(origin,target,digest,recycled) VALUES(?1,?2,?3,?4)",
            params![
                key(&entry.origin)?,
                key(&entry.target)?,
                entry.digest,
                entry.recycled
            ],
        )
        .map_err(db)?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(db)?;
        Ok(id)
    }
    pub fn forget(&self, id: i64) -> Result<()> {
        self.0
            .execute("DELETE FROM transfers WHERE id=?1", [id])
            .map_err(db)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_mapping_rolls_back_all_marks_in_a_batch() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("catalog.sqlite")).unwrap();
        let from = dir.path().join("first.png");
        let to = dir.path().join("0001.png");
        let label = Label {
            favorite: true,
            ..Label::default()
        };
        store.set(&from, label).unwrap();
        assert!(
            store
                .retarget_many([
                    (from.as_path(), to.as_path()),
                    (Path::new("relative.png"), from.as_path())
                ])
                .is_err()
        );
        assert_eq!(store.get(&from).unwrap(), label);
        assert!(!store.get(&to).unwrap().marked());
    }

    #[test]
    fn bookmarks_follow_renames_document_moves_and_undo_without_clobbering() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(&dir.path().join("catalog.sqlite")).unwrap();
        let here = dir.path().join("source");
        let there = dir.path().join("other");
        let file = here.join("a.pdf");
        let renamed = there.join("b.pdf");
        let bookmark = |path: &Path| Bookmark {
            path: path.to_owned(),
            page: 8,
            offset: 7012,
        };
        db.save_bookmark(&file, Some(&bookmark(&file))).unwrap();
        db.retarget(&file, &renamed).unwrap();
        assert!(db.bookmark(&file).unwrap().is_none());
        assert_eq!(db.bookmark(&renamed).unwrap(), Some(bookmark(&renamed)));
        let image = here.join("a.png");
        let moved = there.join("a.png");
        let old = bookmark(&there.join("resident.png"));
        db.save_bookmark(&here, Some(&bookmark(&image))).unwrap();
        db.save_bookmark(&there, Some(&old)).unwrap();
        db.retarget(&image, &moved).unwrap();
        assert_eq!(db.bookmark(&there).unwrap(), Some(old.clone()));
        db.retarget(&moved, &image).unwrap();
        assert_eq!(db.bookmark(&there).unwrap(), Some(old));
        assert_eq!(db.bookmark(&here).unwrap(), Some(bookmark(&image)));
        db.save_bookmark(&there, None).unwrap();
        db.retarget(&image, &moved).unwrap();
        assert!(db.bookmark(&here).unwrap().is_none());
        assert_eq!(db.bookmark(&there).unwrap(), Some(bookmark(&moved)));
    }

    #[test]
    fn history_is_opt_in_limited_and_clearing_keeps_ratings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("目录.sqlite");
        let mut c = Store::open(&path).unwrap();
        let sample = dir.path().join("甲.png");
        c.recent(&sample).unwrap();
        assert!(c.list().unwrap().items.is_empty());
        let label = Label {
            favorite: true,
            rating: 4,
            color: 2,
        };
        c.set(&sample, label).unwrap();
        c.set_tracking(true).unwrap();
        for i in 0..106 {
            c.recent(&dir.path().join(format!("样张{i}.jpg"))).unwrap();
        }
        let list = c.list().unwrap();
        assert_eq!(list.items.len(), 101);
        assert_eq!(list.items.iter().filter(|e| e.recent).count(), 100);
        c.clear_recents().unwrap();
        assert_eq!(c.list().unwrap().items.len(), 1);
        assert_eq!(c.get(&sample).unwrap(), label);
        c.0.execute_batch("PRAGMA user_version=5").unwrap();
        drop(c);
        assert!(Store::open(&path).is_err());
        assert_eq!(
            Connection::open(&path)
                .unwrap()
                .query_row("select count(*) from images", [], |r| r.get::<_, u32>(0))
                .unwrap(),
            1
        );
    }
}
