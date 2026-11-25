use super::{Command, ProtocolServer, Response};
use crate::stable_hash;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TranscriptEntry {
    pub sequence: u64,
    pub command: String,
    pub response: String,
    pub revision_before: u64,
    pub revision_after: u64,
    pub digest: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Transcript {
    pub entries: Vec<TranscriptEntry>,
}

impl Transcript {
    pub fn push(
        &mut self,
        command: impl Into<String>,
        response: &Response,
        revision_before: u64,
        revision_after: u64,
    ) -> &TranscriptEntry {
        let command = command.into();
        let response = response.encode();
        let sequence = self.entries.len() as u64 + 1;
        let material =
            format!("{sequence}:{revision_before}:{revision_after}:{command}:{response}");
        let digest = stable_hash(&[material.as_bytes()]);
        self.entries.push(TranscriptEntry {
            sequence,
            command,
            response,
            revision_before,
            revision_after,
            digest,
        });
        self.entries.last().unwrap()
    }

    pub fn verify(&self) -> Result<(), String> {
        let mut expected_sequence = 1;
        let mut last_revision = None;
        for entry in &self.entries {
            if entry.sequence != expected_sequence {
                return Err(format!(
                    "entry {} has sequence {}, expected {}",
                    expected_sequence - 1,
                    entry.sequence,
                    expected_sequence
                ));
            }
            if let Some(last) = last_revision {
                if entry.revision_before != last {
                    return Err(format!(
                        "entry {} begins at revision {}, previous response ended at {}",
                        entry.sequence, entry.revision_before, last
                    ));
                }
            }
            let material = format!(
                "{}:{}:{}:{}:{}",
                entry.sequence,
                entry.revision_before,
                entry.revision_after,
                entry.command,
                entry.response
            );
            let actual = stable_hash(&[material.as_bytes()]);
            if actual != entry.digest {
                return Err(format!("entry {} digest differs", entry.sequence));
            }
            expected_sequence += 1;
            last_revision = Some(entry.revision_after);
        }
        Ok(())
    }

    pub fn render(&self) -> String {
        let mut output = String::from("PFTRANSCRIPT\t1\n");
        for entry in &self.entries {
            output.push_str(&format!(
                "ENTRY\t{}\t{}\t{}\t{:016x}\t{}\t{}\n",
                entry.sequence,
                entry.revision_before,
                entry.revision_after,
                entry.digest,
                super::escape_field(&entry.command),
                super::escape_field(&entry.response)
            ));
        }
        output.push_str("END\n");
        output
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TranscriptReplay {
    pub matched: bool,
    pub executed: usize,
    pub first_difference: Option<usize>,
    pub actual_responses: Vec<String>,
}

pub fn replay_transcript(transcript: &Transcript) -> Result<TranscriptReplay, String> {
    transcript.verify()?;
    let mut server = ProtocolServer::new()?;
    let mut actual_responses = Vec::new();
    let mut first_difference = None;
    for (index, entry) in transcript.entries.iter().enumerate() {
        let command = Command::parse(&entry.command)
            .map_err(|error| format!("entry {}: {error}", index + 1))?;
        let actual = server.execute(command).encode();
        if actual != entry.response && first_difference.is_none() {
            first_difference = Some(index + 1);
        }
        actual_responses.push(actual);
    }
    Ok(TranscriptReplay {
        matched: first_difference.is_none(),
        executed: actual_responses.len(),
        first_difference,
        actual_responses,
    })
}
