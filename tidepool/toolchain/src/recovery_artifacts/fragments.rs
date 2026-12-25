//! HOME bodies and witnesses are immutable rows. Placement and transaction
//! history are deliberately absent from both the manifest and the row key.
use super::{
    accounting_charge_error, resolve_owned, MaterializationMode, PackageInterfaceValidation,
    RecoveryArtifactError as Error, RecoveryArtifactWork,
};
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use std::borrow::Cow;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub(super) const STORE: &str = "home-fragments-v1.sqlite";

impl MaterializationMode {
    // Unsynced candidate writes and journal recovery must never open a
    // durable store, even if a caller passes the same artifact directory.
    fn fragment_store(self) -> &'static str {
        match self {
            Self::Durable => STORE,
            Self::Scratch => "candidate-fragments-v1.sqlite",
        }
    }
}
const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS fragments (
        kind INTEGER NOT NULL CHECK (kind IN (0,1)),
        digest BLOB NOT NULL CHECK (length(digest)=32),
        payload BLOB NOT NULL,
        PRIMARY KEY (kind, digest)
    ) STRICT, WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS durability (
        singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
        marker INTEGER NOT NULL CHECK(marker IN (0,1))
    ) STRICT";
const INSERT: &str = "
    INSERT INTO fragments(kind, digest, payload) VALUES (?1, ?2, ?3)
    ON CONFLICT(kind, digest) DO NOTHING";
// Check length in the engine before asking it to return a potentially
// oversized value. The bound is the remaining product or certificate size.
const SELECT: &str = "
    SELECT CASE WHEN length(payload) <= ?3 THEN payload END FROM fragments
    WHERE kind=?1 AND digest=?2";

#[derive(
    Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum FragmentKey {
    Body([u8; 32]),
    Witness([u8; 32]),
}

impl FragmentKey {
    fn columns(&self) -> (i64, &[u8; 32]) {
        match self {
            Self::Body(digest) => (0, digest),
            Self::Witness(digest) => (1, digest),
        }
    }
}

fn storage(path: &Path, error: rusqlite::Error) -> Error {
    match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase) => {
            Error::InvalidCapturedPayload(path.to_owned())
        }
        _ => Error::Unreadable {
            path: path.to_owned(),
            error: io::Error::other(error),
        },
    }
}

struct Store {
    connection: Connection,
    path: PathBuf,
    identity: (u64, u64),
}

impl Store {
    fn open(path: PathBuf, access: OpenFlags) -> Result<Self, Error> {
        let prior = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => Some((meta.dev(), meta.ino())),
            Ok(_) => return Err(Error::InvalidCapturedPayload(path)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if !access.contains(OpenFlags::SQLITE_OPEN_CREATE) {
                    return Err(Error::Unavailable(path));
                }
                None
            }
            Err(error) => return Err(Error::Unreadable { path, error }),
        };
        let connection = Connection::open_with_flags(
            &path,
            access | OpenFlags::SQLITE_OPEN_NOFOLLOW | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|error| storage(&path, error))?;
        let meta = fs::symlink_metadata(&path)?;
        let identity = (meta.dev(), meta.ino());
        if !meta.is_file() || prior.is_some_and(|previous| previous != identity) {
            return Err(Error::InvalidCapturedPayload(path));
        }
        Ok(Self {
            connection,
            path,
            identity,
        })
    }

    fn confirm(&self) -> Result<(), Error> {
        let meta = fs::symlink_metadata(&self.path)?;
        if !meta.is_file() || self.identity != (meta.dev(), meta.ino()) {
            return Err(Error::InvalidCapturedPayload(self.path.clone()));
        }
        Ok(())
    }
}

// Prepare the bytes before taking the writer. Other immutable files, their
// fsyncs and their validation never hold the database transaction open.
#[derive(Default)]
pub(super) struct Batch<'a>(Vec<(FragmentKey, Cow<'a, [u8]>)>);

impl<'a> Batch<'a> {
    pub(super) fn reserve(
        &mut self,
        count: usize,
        validation: &PackageInterfaceValidation,
    ) -> Result<(), Error> {
        let rows = count.checked_mul(2).ok_or(Error::InvalidReference)?;
        validation
            .inventory
            .reserve::<(FragmentKey, Cow<'a, [u8]>)>(rows)
            .map_err(accounting_charge_error)?;
        self.0.reserve(rows);
        Ok(())
    }

    pub(super) fn add(
        &mut self,
        fragment: &super::RecoveryFragment,
        body: &'a [u8],
        witness: Vec<u8>,
    ) {
        self.0
            .push((FragmentKey::Body(fragment.body_sha256), Cow::Borrowed(body)));
        self.0.push((
            FragmentKey::Witness(fragment.witness_sha256),
            Cow::Owned(witness),
        ));
    }

    pub(super) fn publish(
        self,
        directory: &Path,
        mode: MaterializationMode,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<(), Error> {
        if self.0.is_empty() {
            return Ok(());
        }
        let mut store = Store::open(
            directory.join(mode.fragment_store()),
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )?;
        let fail = |error| storage(&store.path, error);
        let sync = match mode {
            MaterializationMode::Scratch => "OFF",
            MaterializationMode::Durable => "EXTRA",
        };
        store
            .connection
            .pragma_update(None, "synchronous", sync)
            .map_err(fail)?;
        let tx = store
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(fail)?;
        if mode == MaterializationMode::Durable {
            let journal: String = tx
                .pragma_query_value(None, "journal_mode", |row| row.get(0))
                .map_err(fail)?;
            let sync: i64 = tx
                .pragma_query_value(None, "synchronous", |row| row.get(0))
                .map_err(fail)?;
            if journal != "delete" || sync != 3 {
                return Err(Error::InvalidCapturedPayload(store.path.clone()));
            }
        }
        tx.execute_batch(SCHEMA).map_err(fail)?;
        let mut inserted = false;
        {
            let mut insert = tx.prepare(INSERT).map_err(fail)?;
            let mut select = tx.prepare(SELECT).map_err(fail)?;
            for (key, bytes) in self.0 {
                crate::host_work::checkpoint()?;
                let (kind, digest) = key.columns();
                let size = bytes.len() as u64;
                if insert
                    .execute(params![kind, digest, bytes.as_ref()])
                    .map_err(fail)?
                    == 1
                {
                    inserted = true;
                    validation.written_bytes += size;
                }
                read_row(&mut select, &store.path, key, size, |actual| {
                    validation.read_bytes += actual.len() as u64;
                    if actual != bytes.as_ref() || validation.digest(actual) != *digest {
                        return Err(Error::FragmentMismatch(key));
                    }
                    Ok(())
                })?;
            }
        }
        // Existing bytes do not confirm durability. Force a real sync through
        // SQLite's journal on an otherwise read-only hit without rewriting rows.
        if mode == MaterializationMode::Durable && !inserted {
            tx.execute(
                "INSERT INTO durability(singleton,marker) VALUES(1,1)
                ON CONFLICT(singleton) DO UPDATE SET marker=1-marker",
                [],
            )
            .map_err(fail)?;
        }
        crate::host_work::checkpoint()?;
        tx.commit().map_err(fail)?;
        store.confirm()?;
        Ok(())
    }
}

fn read_row<T>(
    select: &mut rusqlite::Statement<'_>,
    path: &Path,
    key: FragmentKey,
    limit: u64,
    consume: impl FnOnce(&[u8]) -> Result<T, Error>,
) -> Result<T, Error> {
    let (kind, digest) = key.columns();
    let fail = |error| storage(path, error);
    let mut rows = select.query(params![kind, digest, limit]).map_err(fail)?;
    let row = rows
        .next()
        .map_err(fail)?
        .ok_or(Error::FragmentUnavailable(key))?;
    let payload = row
        .get_ref(0)
        .map_err(fail)?
        .as_blob()
        .map_err(|_| Error::FragmentMismatch(key))?;
    consume(payload)
}

// Open the database only when a manifest actually names a fragment. Keep
// one connection per verification and never reuse an observation as bytes.
pub(super) struct Reader<'a> {
    pub(super) root: &'a Path,
    mode: MaterializationMode,
    store: Option<Store>,
}

impl<'a> Reader<'a> {
    pub(super) fn new(root: &'a Path, mode: MaterializationMode) -> Self {
        Self {
            root,
            mode,
            store: None,
        }
    }

    fn select<T>(
        &mut self,
        key: FragmentKey,
        limit: u64,
        consume: impl FnOnce(&[u8]) -> Result<T, Error>,
    ) -> Result<T, Error> {
        crate::host_work::checkpoint()?;
        let store = match &self.store {
            Some(store) => store,
            None => {
                let path = resolve_owned(
                    self.root,
                    &Path::new("artifacts").join(self.mode.fragment_store()),
                )?;
                // An interrupted writer may leave a hot rollback journal.
                // Permit SQLite to recover it, never to create a missing file.
                let store = Store::open(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                store
                    .connection
                    .pragma_update(None, "query_only", true)
                    .map_err(|error| storage(&store.path, error))?;
                self.store.insert(store)
            }
        };
        let mut select = store
            .connection
            .prepare_cached(SELECT)
            .map_err(|error| storage(&store.path, error))?;
        read_row(&mut select, &store.path, key, limit, consume)
    }

    pub(super) fn read(
        &mut self,
        key: FragmentKey,
        limit: u64,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<Vec<u8>, Error> {
        self.select(key, limit, |bytes| {
            let size = bytes.len() as u64;
            validation
                .inventory
                .charge(bytes.len())
                .map_err(accounting_charge_error)?;
            validation.read_bytes += size;
            if validation.digest(bytes) != *key.columns().1 {
                return Err(Error::FragmentMismatch(key));
            }
            if let Some(observations) = &mut validation.observed {
                observations.fragments.insert(key, size);
            }
            Ok(bytes.to_vec())
        })
    }

    pub(super) fn observe(
        &mut self,
        key: FragmentKey,
        size: u64,
        work: &mut RecoveryArtifactWork,
    ) -> Result<(), Error> {
        use sha2::{Digest, Sha256};
        self.select(key, size, |bytes| {
            work.read_bytes += bytes.len() as u64;
            work.hash_bytes += bytes.len() as u64;
            if bytes.len() as u64 != size || Sha256::digest(bytes).as_slice() != key.columns().1 {
                return Err(Error::FragmentMismatch(key));
            }
            Ok(())
        })
    }

    pub(super) fn finish(self) -> Result<(), Error> {
        if let Some(store) = self.store {
            store.confirm()?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FragmentFixture {
    pub(super) key: FragmentKey,
    path: PathBuf,
}

#[cfg(test)]
impl FragmentFixture {
    pub(super) fn new(root: &Path, mode: MaterializationMode, key: FragmentKey) -> Self {
        Self {
            path: root.join("artifacts").join(mode.fragment_store()),
            key,
        }
    }

    // Use direct SQL so mutation oracles never pass through the production
    // digest check, including when the bytes intentionally disagree.
    pub(crate) fn read(&self) -> Option<Vec<u8>> {
        use rusqlite::OptionalExtension;
        let (kind, digest) = self.key.columns();
        Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap()
            .query_row(
                "SELECT payload FROM fragments WHERE kind=?1 AND digest=?2",
                params![kind, digest],
                |row| row.get(0),
            )
            .optional()
            .unwrap()
    }

    pub(crate) fn replace(&self, bytes: &[u8]) {
        let (kind, digest) = self.key.columns();
        Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO fragments(kind, digest, payload) VALUES (?1,?2,?3)",
                params![kind, digest, bytes],
            )
            .unwrap();
    }

    pub(crate) fn remove(&self) {
        let (kind, digest) = self.key.columns();
        Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .unwrap()
            .execute(
                "DELETE FROM fragments WHERE kind=?1 AND digest=?2",
                params![kind, digest],
            )
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn entry(bytes: &'static [u8]) -> (FragmentKey, Cow<'static, [u8]>) {
        (
            FragmentKey::Body(Sha256::digest(bytes).into()),
            Cow::Borrowed(bytes),
        )
    }

    fn install(root: &Path, rows: &[&'static [u8]]) -> Result<u64, Error> {
        let dir = super::super::prepare_owned_directory(root, MaterializationMode::Durable)?;
        let mut validation = PackageInterfaceValidation::default();
        let batch = Batch(rows.iter().map(|&row| entry(row)).collect());
        batch.publish(&dir, MaterializationMode::Durable, &mut validation)?;
        Ok(validation.written_bytes)
    }

    #[test]
    fn concurrent_overlapping_batches_install_each_payload_once() {
        let root = tempfile::tempdir().unwrap();
        let ready = std::sync::Barrier::new(2);
        let written = std::thread::scope(|scope| {
            let publish = |own| {
                ready.wait();
                install(root.path(), &[own, b"common"]).unwrap()
            };
            let left = scope.spawn(move || publish(b"left"));
            let right = scope.spawn(move || publish(b"right"));
            left.join().unwrap() + right.join().unwrap()
        });
        assert_eq!(written, b"leftcommonright".len() as u64);
        assert_eq!(
            install(root.path(), &[b"left", b"right", b"common"]).unwrap(),
            0
        );
    }

    #[test]
    fn later_collision_rolls_back_new_rows_and_preserves_prior_bytes() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        install(root, &[b"retained", b"collision"]).unwrap();
        let retained =
            FragmentFixture::new(root, MaterializationMode::Durable, entry(b"retained").0);
        let collision =
            FragmentFixture::new(root, MaterializationMode::Durable, entry(b"collision").0);
        let extra = FragmentFixture::new(root, MaterializationMode::Durable, entry(b"new").0);
        collision.replace(b"untrusted");
        assert!(matches!(
            install(root, &[b"new", b"collision"]),
            Err(Error::FragmentMismatch(key)) if key == collision.key
        ));
        assert_eq!(extra.read(), None);
        assert_eq!(collision.read().unwrap(), b"untrusted");
        assert_eq!(retained.read().unwrap(), b"retained");
    }

    #[test]
    fn fresh_reads_bound_payloads_and_disambiguate_lost_rows_from_a_damaged_store() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let dir = root.join("artifacts");
        let path = dir.join(STORE);
        let key = entry(b"owned").0;
        let read = || {
            Reader::new(root, MaterializationMode::Durable).read(key, 5, &mut Default::default())
        };
        install(root, &[b"owned"]).unwrap();
        assert_eq!(read().unwrap(), b"owned");
        let fixture = FragmentFixture::new(root, MaterializationMode::Durable, key);
        fixture.replace(b"oversized payload");
        let mut validation = PackageInterfaceValidation::default();
        assert!(matches!(
            Reader::new(root, MaterializationMode::Durable).read(key, 5, &mut validation),
            Err(Error::FragmentMismatch(actual)) if actual == key
        ));
        assert_eq!(validation.read_bytes, 0);
        fixture.remove();
        assert!(matches!(read(), Err(Error::FragmentUnavailable(actual)) if actual == key));
        let corrupt = [0xff; 512];
        fs::write(&path, corrupt).unwrap();
        assert!(matches!(read(), Err(Error::InvalidCapturedPayload(actual)) if actual == path));
        assert!(
            matches!(install(root, &[b"owned"]), Err(Error::InvalidCapturedPayload(actual)) if actual == path)
        );
        assert_eq!(fs::read(path).unwrap(), corrupt);
    }

    #[test]
    fn read_scope_refuses_replacement_even_when_the_bytes_are_identical() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let path = root.join("artifacts").join(STORE);
        let key = entry(b"owned").0;
        install(root, &[b"owned"]).unwrap();
        let mut reader = Reader::new(root, MaterializationMode::Durable);
        reader.read(key, 5, &mut Default::default()).unwrap();
        let replacement = path.with_extension("replacement");
        fs::copy(&path, &replacement).unwrap();
        fs::rename(replacement, &path).unwrap();
        assert!(
            matches!(reader.finish(), Err(Error::InvalidCapturedPayload(actual)) if actual == path)
        );
    }

    #[test]
    fn verification_neither_creates_a_store_nor_follows_redirects() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("artifacts");
        fs::create_dir(&dir).unwrap();
        let path = dir.join(STORE);
        let key = entry(b"retained").0;
        let read = || {
            Reader::new(root.path(), MaterializationMode::Durable).read(
                key,
                8,
                &mut Default::default(),
            )
        };
        assert!(matches!(read(), Err(Error::Unavailable(_))));
        assert!(!path.exists());
        let other = tempfile::tempdir().unwrap();
        install(other.path(), &[b"retained"]).unwrap();
        std::os::unix::fs::symlink(other.path().join("artifacts").join(STORE), &path).unwrap();
        assert!(matches!(read(), Err(Error::InvalidCapturedPayload(_))));
        assert!(matches!(
            install(root.path(), &[b"new"]),
            Err(Error::InvalidCapturedPayload(_))
        ));
    }
}
