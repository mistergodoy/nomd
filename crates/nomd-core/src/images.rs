//! Images attached to items.
//!
//! `nomd attach <id> <file>` copies the image into `files/`, next to the
//! database (outside git, like the database itself), and adds it to the
//! item as a reference of kind `image` whose value is the stored name:
//! `<hash>-<name>.<ext>`, so the same bytes under the same name are stored
//! once and the name still says what the file is. The reference goes
//! through the single write path, with its event, like any other.
//!
//! The body names an image as `![alt](name)`. The context injected into the
//! agent carries only that text; the web page (`nomd web`) shows the image.
//! Only PNG, JPEG, GIF and WebP are taken, recognized by their first bytes
//! (never SVG, which can carry scripts), up to [`MAX_BYTES`].
//!
//! Backups (`VACUUM INTO`) copy the database only: `files/` is not in them.
//! Stored files are never changed or removed, so an older backup still
//! points at files that exist.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use rusqlite::OptionalExtension;

use crate::model::RefKind;
use crate::store::get_item;
use crate::{Error, Result, Store, db};

/// Largest image taken.
pub const MAX_BYTES: usize = 10 * 1024 * 1024;

/// First bytes [`kind_of`] needs to tell every kind.
const HEAD_BYTES: usize = 12;

/// Most characters of the original name kept in the stored one.
const NAME_CHARS: usize = 40;

/// Extension for the image in `bytes`, from its first bytes.
pub fn kind_of(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// MIME type for a stored name, from its extension.
pub fn mime(name: &str) -> Option<&'static str> {
    match name.rsplit_once('.')?.1 {
        "png" => Some("image/png"),
        "jpg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// Whether `name` can be a stored name: one plain file name, nothing that
/// leaves `files/`.
pub fn is_stored_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && mime(name).is_some()
}

/// FNV-1a, 64 bits: stable across versions and platforms, enough to tell
/// files apart (the name is part of the stored name too).
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The original file name as lowercase ASCII letters, digits and dashes.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in crate::search::fold(name).chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(NAME_CHARS).collect();
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "image".to_owned()
    } else {
        out.to_owned()
    }
}

/// The image in `from` (the file `src`, of `len` bytes) and its extension.
/// A file that is not an image is refused from its first bytes, and one
/// over [`MAX_BYTES`] before the rest is read (#355). `len` may be wrong (a
/// pipe, a file still growing), so the reading itself stops at the limit.
fn read_image(mut from: impl Read, len: u64, src: &Path) -> Result<(Vec<u8>, &'static str)> {
    let unread = |e| Error::invalid(format!("reading {}: {e}", src.display()));
    let too_large = |size: String| {
        Error::invalid(format!(
            "{} is {size} bytes; images up to {MAX_BYTES} bytes",
            src.display()
        ))
    };
    let mut bytes = Vec::new();
    from.by_ref()
        .take(HEAD_BYTES as u64)
        .read_to_end(&mut bytes)
        .map_err(unread)?;
    let ext = kind_of(&bytes).ok_or_else(|| {
        Error::invalid(format!(
            "{} is not a PNG, JPEG, GIF or WebP image",
            src.display()
        ))
    })?;
    if len > MAX_BYTES as u64 {
        return Err(too_large(len.to_string()));
    }
    // One byte past the limit tells a file over it.
    from.take((MAX_BYTES + 1 - bytes.len()) as u64)
        .read_to_end(&mut bytes)
        .map_err(unread)?;
    if bytes.len() > MAX_BYTES {
        return Err(too_large(format!("over {MAX_BYTES}")));
    }
    Ok((bytes, ext))
}

impl Store {
    /// Copies the image at `src` into `files/` next to the database and
    /// adds it to item `id` as an `image` reference. Returns the stored
    /// name, to write in the body as `![alt](name)`.
    pub fn attach_image(&mut self, id: i64, src: &Path) -> Result<String> {
        get_item(self.connection(), id)?;
        let dir = db::files_dir(self.connection())
            .ok_or_else(|| Error::invalid("an in-memory database has no files"))?;
        let unread = |e| Error::invalid(format!("reading {}: {e}", src.display()));
        let file = File::open(src).map_err(unread)?;
        let len = file.metadata().map_err(unread)?.len();
        let (bytes, ext) = read_image(file, len, src)?;
        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let name = format!("{:016x}-{}.{ext}", fnv1a(&bytes), slug(stem));
        // As the reference will be, before the file is copied (#325).
        crate::secrets::refuse("the image's name", &name)?;
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(&name);
        if !path.exists() {
            // Written aside and renamed: a stored file is never partial.
            let tmp = dir.join(format!(".{name}.tmp"));
            std::fs::write(&tmp, &bytes)?;
            std::fs::rename(&tmp, &path)?;
        }
        self.add_ref(id, RefKind::Image, &name)?;
        Ok(name)
    }

    /// The file of an attached image, if some item has `name` as an image
    /// reference. Read-only.
    pub fn image_path(&self, name: &str) -> Result<Option<PathBuf>> {
        if !is_stored_name(name) {
            return Ok(None);
        }
        let known = self
            .connection()
            .query_row(
                "SELECT 1 FROM refs WHERE kind = 'image' AND value = ?1 LIMIT 1",
                [name],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        Ok(known
            .then(|| db::files_dir(self.connection()).map(|d| d.join(name)))
            .flatten())
    }

    /// Image references whose file is missing from `files/`: `(item, name)`.
    pub fn missing_images(&self) -> Result<Vec<(i64, String)>> {
        let Some(dir) = db::files_dir(self.connection()) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.connection().prepare(
            "SELECT item_id, value FROM refs WHERE kind = 'image' ORDER BY item_id, value",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter(|(_, name)| !is_stored_name(name) || !dir.join(name).is_file())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_first_bytes() {
        assert_eq!(kind_of(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(kind_of(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(kind_of(b"GIF89a..."), Some("gif"));
        assert_eq!(kind_of(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(kind_of(b"<svg xmlns=..."), None);
        assert_eq!(kind_of(b""), None);
    }

    /// Reads `from` as a file said to have `len` bytes: the result, and how
    /// many bytes were read.
    fn read(from: impl Read, len: u64) -> (Result<(Vec<u8>, &'static str)>, u64) {
        const ENOUGH: u64 = 4 * MAX_BYTES as u64;
        let mut from = from.take(ENOUGH);
        let got = read_image(&mut from, len, Path::new("x"));
        (got, ENOUGH - from.limit())
    }

    #[test]
    fn refused_files_are_not_read_whole() {
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
        let endless = || PNG.chain(std::io::repeat(0));
        let head = HEAD_BYTES as u64;
        let max = MAX_BYTES as u64;

        // Not an image, whatever its size: only the first bytes.
        let (got, n) = read(std::io::repeat(0), max * 600);
        assert!(got.unwrap_err().to_string().contains("not a PNG"));
        assert_eq!(n, head);
        // An image over the limit: refused by its size.
        let (got, n) = read(endless(), max + 1);
        let err = got.unwrap_err().to_string();
        assert!(err.contains(&format!("is {} bytes", max + 1)), "{err}");
        assert_eq!(n, head);
        // A size that lies: the reading stops past the limit.
        let (got, n) = read(endless(), 0);
        let err = got.unwrap_err().to_string();
        assert!(err.contains(&format!("over {max} bytes")), "{err}");
        assert_eq!(n, max + 1);
        // At the limit, and smaller than the first bytes: taken whole.
        let (got, _) = read(endless().take(max), max);
        let (bytes, ext) = got.unwrap();
        assert_eq!((bytes.len(), ext), (MAX_BYTES, "png"));
        assert_eq!(read(PNG, 8).0.unwrap(), (PNG.to_vec(), "png"));
    }

    /// A store on disk in `dir`, with one item, and an image outside
    /// `files/`.
    fn store_in(dir: &Path) -> (Store, i64, PathBuf) {
        let mut s = Store::open(&dir.join("state.db"), crate::Actor::default()).unwrap();
        let id = s
            .create_item(crate::NewItem::new(crate::Kind::Task, "Login screen"))
            .unwrap();
        let src = dir.join("tela.png");
        std::fs::write(&src, b"\x89PNG\r\n\x1a\npixels").unwrap();
        (s, id, src)
    }

    /// #357: an image over the limit leaves neither a file nor a reference.
    #[test]
    fn an_image_over_the_limit_is_not_attached() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, id, src) = store_in(dir.path());
        let file = File::options().write(true).open(&src).unwrap();
        file.set_len(MAX_BYTES as u64 + 1).unwrap();
        let err = s.attach_image(id, &src).unwrap_err().to_string();
        assert!(
            err.contains(&format!("is {} bytes", MAX_BYTES + 1)),
            "{err}"
        );
        assert!(!dir.path().join("files").exists());
        let refs: i64 = s
            .connection()
            .query_row("SELECT count(*) FROM refs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(refs, 0);
    }

    /// #357: a reference whose file is gone from `files/` is told, by
    /// `verify` too, until the image is attached again.
    #[test]
    fn a_reference_whose_file_is_gone_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, id, src) = store_in(dir.path());
        let said = |s: &mut Store| -> Vec<String> {
            let check = crate::verify::VerifyOptions {
                full: true,
                fix: false,
            };
            s.verify(None, check)
                .unwrap()
                .into_iter()
                .filter(|f| f.check == "images")
                .map(|f| f.message)
                .collect()
        };
        let name = s.attach_image(id, &src).unwrap();
        assert_eq!(s.missing_images().unwrap(), []);
        assert!(said(&mut s).is_empty());

        std::fs::remove_file(dir.path().join("files").join(&name)).unwrap();
        assert_eq!(s.missing_images().unwrap(), [(id, name.clone())]);
        let told = said(&mut s);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains(&format!("#{id} {name}")), "{told:?}");

        assert_eq!(s.attach_image(id, &src).unwrap(), name);
        assert_eq!(s.missing_images().unwrap(), []);
    }

    #[test]
    fn stored_names_stay_in_files() {
        assert!(is_stored_name("00ff00ff00ff00ff-tela-de-login.png"));
        assert!(!is_stored_name("../state.db"));
        assert!(!is_stored_name("a/b.png"));
        assert!(!is_stored_name("a\\b.png"));
        assert!(!is_stored_name(".hidden.png"));
        assert!(!is_stored_name("x.svg"));
        assert!(!is_stored_name(""));
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Tela de Configuração (1)"), "tela-de-configuracao-1");
        assert_eq!(slug("..."), "image");
    }
}
