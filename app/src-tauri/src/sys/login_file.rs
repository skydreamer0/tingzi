//! Bounded file fallback shared by the platform-specific sign-in sources.
//! No login parsing, credential discovery, logging or writes live here.
use std::{fs, io::{self, Read}, path::Path};

const LIMIT: u64 = 1024 * 1024;

pub(super) fn unreadable() -> io::Error { io::Error::other("claude sign-in store unreadable") }

pub(super) fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    // Preserve refusal of directories and special files before opening them.
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() <= LIMIT => {}
        Ok(_) => return Err(unreadable()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(unreadable()),
    }
    let file = fs::File::open(path).map_err(|_| unreadable())?;
    let meta = file.metadata().map_err(|_| unreadable())?;
    if !meta.is_file() || meta.len() > LIMIT { return Err(unreadable()); }
    // Even if the file grows while it is read, consume at most LIMIT + 1.
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).map_err(|_| unreadable())?;
    if bytes.len() as u64 > LIMIT { return Err(unreadable()); }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absent_regular_exact_limit_oversize_and_directory() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("synthetic-fixture");
        assert_eq!(read(&file).unwrap(), None);
        fs::write(&file, "{}").unwrap();
        assert_eq!(read(&file).unwrap().as_deref(), Some("{}".as_bytes()));
        fs::write(&file, vec![0; LIMIT as usize]).unwrap();
        assert_eq!(read(&file).unwrap().unwrap().len(), LIMIT as usize);
        fs::write(&file, vec![0; LIMIT as usize + 1]).unwrap();
        assert_eq!(read(&file).unwrap_err().to_string(), "claude sign-in store unreadable");
        assert_eq!(read(dir.path()).unwrap_err().to_string(), "claude sign-in store unreadable");
    }
}
