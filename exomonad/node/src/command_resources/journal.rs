use super::{CommandResourceStatus, OomCleanup};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tidepool_atomic_write::DirectoryAnchor;
use tidepool_repr::jsonl::{SyncPolicy, TailPolicy};

const VERSION: u32 = 2;

/// Version 2 terminal rows certify removal. A live observation (including
/// an early OOM) cannot be written as a terminal disposition.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum TerminalDisposition {
    Completed,
    ResourceExhausted {},
    CancelledBeforeStart,
    Cancelled,
}

impl From<TerminalDisposition> for CommandResourceStatus {
    fn from(disposition: TerminalDisposition) -> Self {
        match disposition {
            TerminalDisposition::Completed => Self::Completed,
            TerminalDisposition::ResourceExhausted {} => Self::ResourceExhausted {
                cleanup: OomCleanup::Released,
            },
            TerminalDisposition::CancelledBeforeStart => Self::CancelledBeforeStart,
            TerminalDisposition::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum EventKind {
    EpochFence {
        identity: super::CommandRunIdentity,
    },
    ProducerOpened {
        identity: super::CommandProducerIdentity,
    },
    ProducerRetiring {
        producer: String,
    },
    OrphanCustody {
        allocation: String,
        requested_bytes: u64,
    },
    OrphanReleased {
        allocation: String,
    },
    Admission {
        producer: String,
        actor: String,
        command: String,
        requested_bytes: u64,
    },
    CancellationRequested {
        producer: String,
        actor: String,
        command: String,
    },
    CancellationFence {
        producer: String,
        actor: String,
        command: String,
    },
    Allocation {
        producer: String,
        actor: String,
        command: String,
        requested_bytes: u64,
        allocation: String,
    },
    Started {
        producer: String,
        actor: String,
        command: String,
    },
    Terminal {
        producer: String,
        actor: String,
        command: String,
        disposition: TerminalDisposition,
    },
    ProducerSealed {
        producer: String,
    },
    Acknowledged {
        producer: String,
        actor: String,
        command: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Row {
    version: u32,
    sequence: u64,
    #[serde(flatten)]
    event: EventKind,
}

pub(super) struct Journal {
    path: Option<PathBuf>,
    next_sequence: u64,
    uncertain: bool,
    #[cfg(test)]
    fail_next_allocation_append: bool,
}

impl Journal {
    pub(super) fn ephemeral() -> Self {
        Self {
            path: None,
            next_sequence: 1,
            uncertain: false,
            #[cfg(test)]
            fail_next_allocation_append: false,
        }
    }

    pub(super) fn open(
        anchor: &DirectoryAnchor,
        relative_file: impl AsRef<Path>,
    ) -> std::io::Result<(Self, Vec<EventKind>)> {
        let path = anchor
            .resolve(relative_file.as_ref())
            .map_err(std::io::Error::from)?;
        let parent = relative_file
            .as_ref()
            .parent()
            .unwrap_or_else(|| Path::new(""));
        anchor
            .create_dir_all(parent)
            .map_err(std::io::Error::from)?;
        let (rows, torn) = tidepool_repr::jsonl::read_tail(
            &path,
            |line| parse_row(line).map_err(|error| error.to_string()),
            TailPolicy::Repair,
        )
        .map_err(std::io::Error::other)?;
        if let Some(torn) = torn {
            tracing::warn!(path = %path.display(), line = torn.line_no, reason = %torn.reason,
                "repaired torn command ownership journal tail");
        }
        let mut expected = 1;
        let mut events = Vec::with_capacity(rows.len());
        for row in rows {
            if row.sequence != expected {
                return Err(std::io::Error::other(format!(
                    "command ownership journal sequence mismatch: expected {expected}, found {}",
                    row.sequence
                )));
            }
            expected += 1;
            events.push(row.event);
        }
        Ok((
            Self {
                path: Some(path),
                next_sequence: expected,
                uncertain: false,
                #[cfg(test)]
                fail_next_allocation_append: false,
            },
            events,
        ))
    }

    pub(super) fn ensure_certain(&self) -> std::io::Result<()> {
        if self.uncertain {
            return Err(std::io::Error::other(
                "command ownership journal has an uncertain append; reopen it exclusively",
            ));
        }
        Ok(())
    }

    pub(super) fn append(&mut self, event: EventKind) -> std::io::Result<()> {
        if self.uncertain {
            return Err(std::io::Error::other(
                "command ownership journal has an uncertain append; reopen it exclusively",
            ));
        }
        let Some(path) = &self.path else {
            return Ok(());
        };
        #[cfg(test)]
        if self.fail_next_allocation_append && matches!(&event, EventKind::Allocation { .. }) {
            self.fail_next_allocation_append = false;
            self.uncertain = true;
            return Err(std::io::Error::other("injected allocation append failure"));
        }
        let row = Row {
            version: VERSION,
            sequence: self.next_sequence,
            event,
        };
        let encoded = serde_json::to_string(&row).map_err(std::io::Error::other)?;
        // An append error is uncertain. Do not advance or retry it inside this
        // owner; callers retain the allocation and surface cleanup uncertainty.
        if let Err(error) = tidepool_repr::jsonl::append_new_line(path, &encoded, SyncPolicy::All) {
            self.uncertain = true;
            return Err(error);
        }
        self.next_sequence += 1;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn fail_next_allocation_append(&mut self) {
        self.fail_next_allocation_append = true;
    }
}

fn parse_row(line: &str) -> Result<Row, Box<dyn std::error::Error + Send + Sync>> {
    let row: Row = serde_json::from_str(line)?;
    if row.version != VERSION {
        return Err(format!(
            "unsupported command ownership journal version {}; expected {VERSION}",
            row.version
        )
        .into());
    }
    Ok(row)
}

pub(super) fn allocation_path(root: &Path, allocation: &str) -> std::io::Result<PathBuf> {
    let path = Path::new(allocation);
    if path.is_absolute()
        || path.components().count() != 2
        || path
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err(std::io::Error::other("invalid journal allocation identity"));
    }
    Ok(root.join(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_path(path: &Path) -> std::io::Result<(Journal, Vec<EventKind>)> {
        let parent = path.parent().expect("test journal has a parent");
        let anchor = DirectoryAnchor::open_existing(parent)?;
        Journal::open(&anchor, path.file_name().expect("test journal has a name"))
    }

    #[test]
    fn durable_rows_reopen_in_order_and_repair_only_a_torn_tail() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ownership.jsonl");
        let (mut journal, events) = open_path(&path).unwrap();
        assert!(events.is_empty());
        journal
            .append(EventKind::Admission {
                producer: "run-a".into(),
                actor: "actor-1".into(),
                command: "command-2".into(),
                requested_bytes: 4096,
            })
            .unwrap();
        journal
            .append(EventKind::ProducerSealed {
                producer: "run-a".into(),
            })
            .unwrap();
        drop(journal);

        use std::io::Write as _;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"version\":1")
            .unwrap();
        let (mut reopened, events) = open_path(&path).unwrap();
        assert_eq!(events.len(), 2);
        reopened
            .append(EventKind::Acknowledged {
                producer: "run-a".into(),
                actor: "actor-1".into(),
                command: "command-2".into(),
            })
            .unwrap();
        drop(reopened);
        let (_, events) = open_path(&path).unwrap();
        assert_eq!(events.len(), 3);
    }

    #[test]
    fn unsupported_rows_refuse_before_torn_tail_repair_without_mutation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ownership.jsonl");
        let (mut journal, _) = open_path(&path).unwrap();
        journal
            .append(EventKind::ProducerSealed {
                producer: "run-a".into(),
            })
            .unwrap();
        drop(journal);
        let current = std::fs::read(&path).unwrap();
        let row: serde_json::Value = serde_json::from_slice(&current).unwrap();
        for version in [None, Some(1), Some(3)] {
            let mut row = row.clone();
            match version {
                Some(version) => {
                    row["version"] = version.into();
                }
                None => {
                    row.as_object_mut().unwrap().remove("version");
                }
            }
            let mut bytes = serde_json::to_vec(&row).unwrap();
            bytes.extend_from_slice(b"\n{\"sequence\":");
            std::fs::write(&path, &bytes).unwrap();
            assert!(open_path(&path).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        std::fs::write(&path, current).unwrap();
        assert_eq!(open_path(&path).unwrap().1.len(), 1);
    }

    #[test]
    fn allocation_identity_cannot_escape_the_delegated_tree() {
        let root = Path::new("/commands");
        assert_eq!(
            allocation_path(root, "actor-1/command-2").unwrap(),
            root.join("actor-1/command-2")
        );
        assert!(allocation_path(root, "../outside").is_err());
        assert!(allocation_path(root, "/outside/command").is_err());
        assert!(allocation_path(root, "too/many/components").is_err());
    }

    #[test]
    fn an_uncertain_append_fences_the_writer_until_exclusive_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ownership.jsonl");
        let (mut journal, _) = open_path(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let event = || EventKind::Admission {
            producer: "run-a-actor-1".into(),
            actor: "run-a-actor-1".into(),
            command: "command-2".into(),
            requested_bytes: 4096,
        };
        assert!(journal.append(event()).is_err());

        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, b"").unwrap();
        let error = journal.append(event()).unwrap_err();
        assert!(error.to_string().contains("uncertain append"));
        assert!(std::fs::read(&path).unwrap().is_empty());

        let (mut reopened, events) = open_path(&path).unwrap();
        assert!(events.is_empty());
        reopened.append(event()).unwrap();
        assert_eq!(open_path(&path).unwrap().1.len(), 1);
    }
}
