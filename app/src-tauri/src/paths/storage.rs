//! File I/O for local editable data. Callers own their format and decide whether a missing file
//! means first use. A failed read or parse is never permission to replace an existing file.
use std::{fs, io::{self, Read, Write}, path::Path};

pub(crate) const SETTINGS: u64 = 1024 * 1024;
pub(crate) const USER_DATA: u64 = 16 * 1024 * 1024;

pub(crate) fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    // Reject directories and special files before opening. Recheck the opened handle and bound
    // the actual read as well: a file can grow between metadata and EOF.
    let check = |m: fs::Metadata| if m.is_file() && m.len() <= limit { Ok(()) } else { Err(io::Error::new(io::ErrorKind::InvalidData, "not a regular file within the data budget")) };
    // "Missing" is only a first-use condition when the path itself was absent. A dangling
    // link, or a file that vanished after inspection, must not turn into editable defaults.
    let entry = fs::symlink_metadata(path)?;
    let changed = |e: io::Error| if e.kind() == io::ErrorKind::NotFound {
        io::Error::new(io::ErrorKind::Interrupted, "file changed while opening")
    } else { e };
    check(if entry.is_symlink() { fs::metadata(path).map_err(changed)? } else { entry })?;
    let file = fs::File::open(path).map_err(changed)?;
    check(file.metadata()?)?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit { return Err(io::ErrorKind::InvalidData.into()); }
    Ok(bytes)
}

pub(crate) fn text(path: &Path, limit: u64) -> io::Result<String> {
    String::from_utf8(read(path, limit)?).map_err(|_| io::ErrorKind::InvalidData.into())
}

pub(crate) fn missing_default<T: Default>(result: io::Result<T>) -> io::Result<T> {
    match result { Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()), other => other }
}

/// A same-directory private draft, removed on any write/flush/rename failure. The previous
/// destination is not truncated. Stream the serialization so the budget does not require a
/// second copy of the complete document in memory.
pub(crate) fn replace(path: &Path, limit: u64, write: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut draft = tempfile::NamedTempFile::new_in(dir)?;
    struct Limited<'a> { file: &'a mut fs::File, remaining: u64 }
    impl Write for Limited<'_> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.len() as u64 > self.remaining { return Err(io::Error::new(io::ErrorKind::InvalidData, "data exceeds file budget")); }
            let n = self.file.write(buf)?;
            self.remaining -= n as u64;
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> { self.file.flush() }
    }
    // serde_json often emits one or two bytes at a time; batch OS writes.
    let mut out = io::BufWriter::new(Limited { file: draft.as_file_mut(), remaining: limit });
    write(&mut out)?;
    out.flush()?;
    drop(out);
    draft.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r05_boundaries_leave_destination_and_no_draft_after_failure() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("state");
        assert!(missing_default(read(&p, 4)).unwrap().is_empty());
        assert!(missing_default(read(d.path(), 4)).is_err());
        replace(&p, 4, |f| f.write_all(b"1234")).unwrap();
        assert_eq!(read(&p, 4).unwrap(), b"1234");
        assert_eq!(read(&p, 3).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(replace(&p, 4, |f| f.write_all(b"12345")).is_err());
        assert!(replace(&p, 4, |f| { f.write_all(b"xx")?; Err(io::ErrorKind::Interrupted.into()) }).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"1234");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
}
