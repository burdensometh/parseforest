use super::{Grammar, GrammarError, RuleKey};

pub fn encode_v1_rule_table(grammar: &Grammar) -> String {
    let mut out = String::from("PFGRAMMAR\t1\n");
    for (index, rule) in grammar.rules.iter().enumerate() {
        out.push_str(&format!("RULE\t{index}\t{}\n", escape(&rule.signature())));
    }
    out.push_str("END\n");
    out
}

pub fn decode_v1_rule_table(text: &str) -> Result<Vec<(usize, String)>, GrammarError> {
    let mut lines = text.lines();
    if lines.next() != Some("PFGRAMMAR\t1") {
        return Err(GrammarError::MalformedSnapshot("missing v1 header".into()));
    }
    let mut rows = Vec::new();
    let mut saw_end = false;
    for line in lines {
        if line == "END" {
            saw_end = true;
            break;
        }
        let mut fields = line.splitn(3, '\t');
        if fields.next() != Some("RULE") {
            return Err(GrammarError::MalformedSnapshot(format!(
                "unknown row {line:?}"
            )));
        }
        let index = fields
            .next()
            .ok_or_else(|| GrammarError::MalformedSnapshot("missing rule index".into()))?
            .parse::<usize>()
            .map_err(|_| GrammarError::MalformedSnapshot("invalid rule index".into()))?;
        let signature = unescape(
            fields
                .next()
                .ok_or_else(|| GrammarError::MalformedSnapshot("missing signature".into()))?,
        )?;
        rows.push((index, signature));
    }
    if !saw_end {
        return Err(GrammarError::MalformedSnapshot("missing END marker".into()));
    }
    Ok(rows)
}

pub fn migrate_v1_rule_table(text: &str, current: &Grammar) -> Result<Vec<RuleKey>, GrammarError> {
    let rows = decode_v1_rule_table(text)?;
    let mut migrated = Vec::with_capacity(rows.len());
    for (legacy_index, signature) in rows {
        let matches: Vec<_> = current
            .rules
            .iter()
            .filter(|rule| rule.signature() == signature)
            .collect();
        if matches.len() != 1 {
            return Err(GrammarError::AmbiguousLegacyRule {
                index: legacy_index,
                signature,
            });
        }
        migrated.push(matches[0].key);
    }
    Ok(migrated)
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
}

fn unescape(text: &str) -> Result<String, GrammarError> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some(other) => {
                return Err(GrammarError::MalformedSnapshot(format!(
                    "unknown escape \\{other}"
                )))
            }
            None => return Err(GrammarError::MalformedSnapshot("trailing escape".into())),
        }
    }
    Ok(out)
}
