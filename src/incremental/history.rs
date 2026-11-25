use crate::stable_hash;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RevisionRecord {
    pub revision: u64,
    pub parent: Option<u64>,
    pub source_hash: u64,
    pub source_bytes: usize,
    pub snapshot: String,
    pub label: String,
}

#[derive(Clone, Debug, Default)]
pub struct RevisionArchive {
    records: BTreeMap<u64, RevisionRecord>,
    head: Option<u64>,
}

impl RevisionArchive {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn append(
        &mut self,
        revision: u64,
        source: &str,
        snapshot: impl Into<String>,
        label: impl Into<String>,
    ) -> Result<&RevisionRecord, String> {
        if self.records.contains_key(&revision) {
            return Err(format!("revision {revision} already exists"));
        }
        if let Some(head) = self.head {
            if revision <= head {
                return Err(format!("revision {revision} does not advance head {head}"));
            }
        }
        let record = RevisionRecord {
            revision,
            parent: self.head,
            source_hash: stable_hash(&[source.as_bytes()]),
            source_bytes: source.len(),
            snapshot: snapshot.into(),
            label: label.into(),
        };
        self.records.insert(revision, record);
        self.head = Some(revision);
        Ok(&self.records[&revision])
    }

    pub fn get(&self, revision: u64) -> Option<&RevisionRecord> {
        self.records.get(&revision)
    }
    pub fn head(&self) -> Option<&RevisionRecord> {
        self.head.and_then(|revision| self.records.get(&revision))
    }
    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn lineage(&self, revision: u64) -> Result<Vec<&RevisionRecord>, String> {
        let mut rows = Vec::new();
        let mut cursor = Some(revision);
        while let Some(current) = cursor {
            let record = self
                .records
                .get(&current)
                .ok_or_else(|| format!("archive is missing revision {current}"))?;
            rows.push(record);
            cursor = record.parent;
        }
        rows.reverse();
        Ok(rows)
    }

    pub fn verify(&self) -> Result<(), String> {
        let mut previous = None;
        for record in self.records.values() {
            if record.parent != previous {
                return Err(format!(
                    "revision {} has parent {:?}, expected {:?}",
                    record.revision, record.parent, previous
                ));
            }
            previous = Some(record.revision);
        }
        if previous != self.head {
            return Err(format!(
                "head {:?} does not match final revision {:?}",
                self.head, previous
            ));
        }
        Ok(())
    }
}
