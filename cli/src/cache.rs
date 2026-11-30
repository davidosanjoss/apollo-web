use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_ENTRY: u64 = 7 * apollo_engine::MAX_INPUT_BYTES as u64;

pub struct Cache {
    directory: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    expires: u64,
    html: String,
}

impl Cache {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    fn lock(&self) -> io::Result<File> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.directory)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.directory.join("lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    fn path(&self, key: &str) -> PathBuf {
        self.directory
            .join(format!("{:x}.entry", Sha256::digest(key)))
    }

    pub fn get(&self, key: &str, quota: u64) -> io::Result<Option<String>> {
        if quota == 0 {
            return Ok(None);
        }
        let _lock = self.lock()?;
        let quota = self.effective_quota(quota)?;
        if quota == 0 {
            return Ok(None);
        }
        let path = self.path(key);
        let Ok(file) = File::open(&path) else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        file.take(MAX_ENTRY + 1).read_to_end(&mut bytes)?;
        if let Ok(entry) = serde_json::from_slice::<Entry>(&bytes)
            && bytes.len() as u64 <= MAX_ENTRY
            && bytes.len() as u64 <= quota
            && entry.expires > now()
            && entry.html.len() <= apollo_engine::MAX_INPUT_BYTES
        {
            return Ok(Some(entry.html));
        }
        fs::remove_file(path)?;
        Ok(None)
    }

    pub fn put(&self, key: &str, html: &str, max_age: u64, quota: u64) -> io::Result<()> {
        if quota == 0 {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&Entry {
            expires: now().saturating_add(max_age),
            html: html.into(),
        })?;
        if bytes.len() as u64 > quota || bytes.len() as u64 > MAX_ENTRY {
            return Ok(());
        }
        let _lock = self.lock()?;
        let quota = self.effective_quota(quota)?;
        if bytes.len() as u64 > quota {
            return Ok(());
        }
        let path = self.path(key);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        self.prune(quota - bytes.len() as u64)?;
        let mut file = tempfile::NamedTempFile::with_prefix_in("pending-", &self.directory)?;
        file.write_all(&bytes)?;
        file.persist(path)?;
        Ok(())
    }

    pub fn remove(&self, key: &str) -> io::Result<()> {
        if !self.directory.exists() {
            return Ok(());
        }
        let _lock = self.lock()?;
        match fs::remove_file(self.path(key)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub fn set_quota(&self, quota: u64) -> io::Result<u64> {
        if quota == 0 && !self.directory.exists() {
            return Ok(0);
        }
        let _lock = self.lock()?;
        let mut file = tempfile::NamedTempFile::with_prefix_in("pending-", &self.directory)?;
        writeln!(file, "{quota}")?;
        file.persist(self.directory.join("quota"))?;
        self.prune(quota)
    }

    fn effective_quota(&self, quota: u64) -> io::Result<u64> {
        let stored = match fs::read_to_string(self.directory.join("quota")) {
            Ok(value) => value.trim().parse::<u64>().map_err(io::Error::other)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => quota,
            Err(error) => return Err(error),
        };
        Ok(stored.min(quota))
    }

    pub fn trim(&self, quota: u64) -> io::Result<u64> {
        if !self.directory.exists() {
            return Ok(0);
        }
        let _lock = self.lock()?;
        self.prune(self.effective_quota(quota)?)
    }

    fn prune(&self, quota: u64) -> io::Result<u64> {
        let mut entries = Vec::new();
        let mut total = 0;
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file() {
                continue;
            }
            if entry.file_name().to_string_lossy().starts_with("pending-") {
                fs::remove_file(path)?;
                continue;
            }
            if path.extension().is_some_and(|ext| ext == "entry") {
                let metadata = entry.metadata()?;
                total += metadata.len();
                entries.push((
                    metadata.modified().unwrap_or(UNIX_EPOCH),
                    path,
                    metadata.len(),
                ));
            }
        }
        entries.sort_unstable();
        for (_, path, size) in entries {
            if total <= quota {
                break;
            }
            fs::remove_file(path)?;
            total -= size;
        }
        Ok(total)
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn data_root() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".cache")))
        .map(|path| path.join("apollo-rust").join("http"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_instance_observes_a_reduced_quota_before_writing() {
        let root = tempfile::tempdir().unwrap();
        let first = Cache::new(root.path().to_owned());
        let second = Cache::new(root.path().to_owned());
        first.set_quota(200).unwrap();
        second.put("old", "page", 120, 200).unwrap();
        assert!(second.get("old", 200).unwrap().is_some());
        first.set_quota(0).unwrap();
        second.put("new", "page", 120, 200).unwrap();
        assert_eq!(second.get("new", 200).unwrap(), None);
        assert_eq!(second.trim(200).unwrap(), 0);
    }

    #[test]
    fn enforces_file_bytes_quota_on_write_and_after_reopening() {
        let root = tempfile::tempdir().unwrap();
        let cache = Cache::new(root.path().to_owned());
        cache.put("first", &"a".repeat(80), 120, 175).unwrap();
        assert!(cache.get("first", 175).unwrap().is_some());
        cache.put("second", &"b".repeat(80), 120, 175).unwrap();
        assert!(cache.get("first", 175).unwrap().is_none());
        assert!(
            Cache::new(root.path().to_owned())
                .get("second", 175)
                .unwrap()
                .is_some()
        );
        assert_eq!(cache.trim(100).unwrap(), 0);
        cache.put("large", &"x".repeat(400), 120, 175).unwrap();
        assert_eq!(cache.trim(175).unwrap(), 0);
        cache.put("disabled", "content", 120, 0).unwrap();
        assert_eq!(cache.get("disabled", 175).unwrap(), None);
    }
}
