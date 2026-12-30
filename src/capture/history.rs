//! Opt-in, bounded local history. Only the final cropped, flattened result may enter this database.
use crate::{
    Result, ToolError,
    memory::{self, Pixels},
};
use rusqlite::{Connection, params};
use std::path::Path;

const MAX_SIZE: usize = 256 * 1024 * 1024;
const MAX_COUNT: usize = 100;
const APP_ID: i64 = 0x474c5348;
fn error(e: rusqlite::Error) -> ToolError {
    ToolError::Invalid(format!("截图历史不可用 · {e}"))
}
fn open(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let c = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
            | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(error)?;
    c.busy_timeout(std::time::Duration::from_millis(350))
        .map_err(error)?;
    c.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON;")
        .map_err(error)?;
    let id: i64 = c
        .query_row("PRAGMA application_id", [], |r| r.get(0))
        .map_err(error)?;
    if id == 0
        && c.query_row("SELECT count(*) FROM sqlite_schema", [], |r| {
            r.get::<_, u32>(0)
        })
        .map_err(error)?
            == 0
    {
        c.execute_batch(&format!("BEGIN IMMEDIATE;
        CREATE TABLE shots(id INTEGER PRIMARY KEY AUTOINCREMENT,stamp INTEGER NOT NULL DEFAULT(unixepoch()),name TEXT NOT NULL,pinned INTEGER DEFAULT 0,png BLOB NOT NULL);
        PRAGMA application_id={APP_ID};PRAGMA user_version=1;COMMIT;")).map_err(error)?;
    } else if id != APP_ID
        || c.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .map_err(error)?
            != 1
    {
        return Err(ToolError::Invalid(
            "历史数据库版本不兼容，保留原文件".into(),
        ));
    }
    Ok(c)
}
#[derive(Clone, Debug)]
pub struct Entry {
    pub id: i64,
    pub time: String,
    pub name: String,
    pub favorite: bool,
    pub bytes: usize,
}
pub fn list(path: &Path) -> Result<Vec<Entry>> {
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    let c = open(path)?;
    let mut stmt=c.prepare("SELECT id,datetime(stamp,'unixepoch','localtime'),substr(name,1,120),pinned,length(png) FROM shots ORDER BY pinned DESC,id DESC LIMIT 100").map_err(error)?;
    stmt.query_map([], |row| {
        Ok(Entry {
            id: row.get(0)?,
            time: row.get(1)?,
            name: row.get(2)?,
            favorite: row.get(3)?,
            bytes: row.get(4)?,
        })
    })
    .map_err(error)?
    .collect::<rusqlite::Result<Vec<_>>>()
    .map_err(error)
}
pub fn add(path: &Path, p: &Pixels, days: u32) -> Result<()> {
    let _permit = memory::reserve(p.as_raw().len() as u64 * 2 + 4_194_304)?;
    let mut bytes = std::io::Cursor::new(Vec::new());
    p.write_to(&mut bytes, image::ImageFormat::Png)?;
    let bytes = bytes.into_inner();
    if bytes.len() > 64 * 1024 * 1024 {
        return Err(ToolError::Invalid("单张图片过大，未记入历史".into()));
    }
    let mut c = open(path)?;
    let tx = c.transaction().map_err(error)?;
    tx.execute(
        "DELETE FROM shots WHERE pinned=0 AND stamp<unixepoch()-?1",
        [days.clamp(1, 90) * 86400],
    )
    .map_err(error)?;
    loop {
        let (count, used): (usize, usize) = tx
            .query_row(
                "SELECT count(*),coalesce(sum(length(png)),0) FROM shots",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(error)?;
        if count < MAX_COUNT && used + bytes.len() <= MAX_SIZE {
            break;
        }
        if tx
            .execute(
                "DELETE FROM shots WHERE id=(SELECT min(id) FROM shots WHERE pinned=0)",
                [],
            )
            .map_err(error)?
            == 0
        {
            return Err(ToolError::Invalid("截图收藏已满，未添加历史".into()));
        }
    }
    tx.execute(
        "INSERT INTO shots(name,png) VALUES(?1,?2)",
        params![format!("截图 · {} × {}", p.width(), p.height()), bytes],
    )
    .map_err(error)?;
    tx.commit().map_err(error)
}
fn read_png(path: &Path, id: i64) -> Result<(Vec<u8>, memory::Reservation)> {
    let c = open(path)?;
    let size = c
        .query_row("SELECT length(png) FROM shots WHERE id=?1", [id], |row| {
            row.get::<_, u64>(0)
        })
        .map_err(error)?;
    if size > 64 * 1024 * 1024 {
        return Err(ToolError::Invalid("历史图片过大".into()));
    }
    let compressed = memory::reserve(size)?;
    let bytes: Vec<u8> = c
        .query_row(
            "SELECT png FROM shots WHERE id=?1 AND length(png)=?2",
            params![id, size],
            |r| r.get(0),
        )
        .map_err(error)?;
    Ok((bytes, compressed))
}

/// The history contains only our own flattened RGBA screenshots. Read one
/// row at a time so a gallery of long screenshots does not decode whole pages.
pub fn thumbnail(path: &Path, id: i64, token: &crate::Cancellation) -> Result<image::RgbaImage> {
    token.check()?;
    let (bytes, _compressed) = read_png(path, id)?;
    let _permit = memory::reserve(5 * 1024 * 1024)?;
    let invalid = || ToolError::Invalid("无法预览此截图".into());
    let mut decoder = png::Decoder::new_with_limits(
        std::io::Cursor::new(bytes),
        png::Limits {
            bytes: 4 * 1024 * 1024,
        },
    )
    .read_info()
    .map_err(|_| invalid())?;
    let info = decoder.info();
    let (w, h) = (info.width, info.height);
    super::Bounds { x: 0, y: 0, w, h }.checked_bytes()?;
    if info.interlaced
        || info.color_type != png::ColorType::Rgba
        || info.bit_depth != png::BitDepth::Eight
    {
        return Err(invalid());
    }
    let scale = (224. / w as f64).min(144. / h as f64).min(1.);
    let dim = |n| (n as f64 * scale).round().max(1.) as u32;
    let (tw, th) = (dim(w), dim(h));
    let center = |i, count, len| ((2 * i + 1) * len) / (2 * count);
    let mut out = image::RgbaImage::new(tw, th);
    let mut y = 0;
    for row in 0..h {
        token.check()?;
        let data = decoder
            .next_row()
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
        if y < th && row == center(y, th, h) {
            for x in 0..tw {
                let at = 4 * center(x, tw, w) as usize;
                let pixel = data.data().get(at..at + 4).ok_or_else(invalid)?;
                out.put_pixel(x, y, image::Rgba([pixel[0], pixel[1], pixel[2], pixel[3]]));
            }
            y += 1;
        }
    }
    if y != th {
        return Err(invalid());
    }
    Ok(out)
}

pub fn load(path: &Path, id: i64) -> Result<Pixels> {
    let (bytes, _compressed) = read_png(path, id)?;
    let reader =
        || image::ImageReader::with_format(std::io::Cursor::new(&bytes), image::ImageFormat::Png);
    let (w, h) = reader().into_dimensions()?;
    let mut permit = memory::reserve(super::Bounds { x: 0, y: 0, w, h }.checked_bytes()? * 3)?;
    let image = reader().decode()?.into_rgba8();
    Pixels::from_reserved(image, &mut permit)
}
pub enum Change<'a> {
    Edit(i64, &'a str, bool),
    Remove(i64),
    Clear(bool),
    Expire(u32),
}
pub fn change(path: &Path, change: Change<'_>) -> Result<()> {
    if !path.try_exists()? {
        return Ok(());
    }
    let c = open(path)?;
    match change {
        Change::Edit(id, name, fav) => c.execute(
            "UPDATE shots SET name=substr(?1,1,120),pinned=?2 WHERE id=?3",
            params![name, fav, id],
        ),
        Change::Remove(id) => c.execute("DELETE FROM shots WHERE id=?1", [id]),
        Change::Clear(all) => c.execute("DELETE FROM shots WHERE pinned=0 OR ?1", [all]),
        Change::Expire(days) => c.execute(
            "DELETE FROM shots WHERE pinned=0 AND stamp<unixepoch()-?1",
            [days.clamp(1, 90) * 86400],
        ),
    }
    .map_err(error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thumbnail_is_bounded_cancellable_and_never_creates_a_second_file() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("screens.sqlite");
        let image = Pixels::from_image(image::RgbaImage::from_fn(440, 1320, |x, y| {
            image::Rgba([x as u8, y as u8, 6, 255])
        }))
        .unwrap();
        add(&path, &image, 14).unwrap();
        let token = crate::Cancellation::default();
        let small = thumbnail(&path, 1, &token).unwrap();
        assert_eq!(small.dimensions(), (48, 144));
        assert_eq!(small.get_pixel(0, 0), image.get_pixel(4, 4));
        assert_eq!(small.get_pixel(47, 143), image.get_pixel(435, 1315));
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
        token.cancel();
        assert!(matches!(
            thumbnail(&path, 1, &token),
            Err(ToolError::Cancelled)
        ));
        open(&path)
            .unwrap()
            .execute("UPDATE shots SET png=x'01'", [])
            .unwrap();
        assert!(thumbnail(&path, 1, &crate::Cancellation::default()).is_err());
    }

    #[test]
    fn favorites_survive_expiry_and_png_round_trips() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("history.sqlite");
        assert!(list(&path).unwrap().is_empty());
        assert!(!path.exists());
        let p = Pixels::from_image(image::RgbaImage::from_pixel(
            24,
            20,
            image::Rgba([1, 2, 4, 33]),
        ))
        .unwrap();
        for _ in 0..2 {
            add(&path, &p, 30).unwrap();
        }
        change(&path, Change::Edit(1, "说明图", true)).unwrap();
        open(&path)
            .unwrap()
            .execute("UPDATE shots SET stamp=1", [])
            .unwrap();
        change(&path, Change::Expire(1)).unwrap();
        assert_eq!(list(&path).unwrap().len(), 1);
        assert_eq!(list(&path).unwrap()[0].name, "说明图");
        assert_eq!(p, load(&path, 1).unwrap());
        change(&path, Change::Clear(true)).unwrap();
        assert!(list(&path).unwrap().is_empty());
    }
}
