use super::{Edit, Engine, EngineError, RevisionStats};
use crate::stable_hash;
use std::fmt;
use std::time::Instant;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkloadStep {
    pub name: String,
    pub edit: Edit,
    pub expected_source_hash: Option<u64>,
}

impl WorkloadStep {
    pub fn new(name: impl Into<String>, edit: Edit) -> Self {
        Self {
            name: name.into(),
            edit,
            expected_source_hash: None,
        }
    }

    pub fn with_expected_source(mut self, source: &str) -> Self {
        self.expected_source_hash = Some(stable_hash(&[source.as_bytes()]));
        self
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Workload {
    pub name: String,
    pub initial_source: String,
    pub steps: Vec<WorkloadStep>,
    pub require_full_equivalence: bool,
}

impl Workload {
    pub fn representative(statements: usize, chain_terms: usize) -> Self {
        let statements = statements.max(2);
        let chain_terms = chain_terms.max(3);
        let mut source = String::new();
        for statement in 0..statements {
            source.push_str(&format!("let value_{statement} = "));
            for term in 0..chain_terms {
                if term > 0 {
                    source.push_str(if term % 2 == 0 { " * " } else { " + " });
                }
                source.push_str(&format!("v{statement}_{term}"));
            }
            source.push_str(";\n");
        }
        let needle = "v0_0";
        let first = source
            .find(needle)
            .expect("representative source contains its first term");
        let tail_needle = format!("v{}_{}", statements - 1, chain_terms - 1);
        let tail = source
            .find(&tail_needle)
            .expect("representative source contains its final term");
        let steps = vec![
            WorkloadStep::new(
                "equal-width-first-term",
                Edit::new(first, first + needle.len(), "x0_0"),
            ),
            WorkloadStep::new(
                "grow-final-term",
                Edit::new(tail, tail + tail_needle.len(), "expanded_tail"),
            ),
            WorkloadStep::new(
                "insert-leading-declaration",
                Edit::new(0, 0, "let prefix = 0;\n"),
            ),
        ];
        Self {
            name: format!("representative-{statements}x{chain_terms}"),
            initial_source: source,
            steps,
            require_full_equivalence: true,
        }
    }

    pub fn validate(&self) -> Result<(), WorkloadError> {
        if self.name.trim().is_empty() {
            return Err(WorkloadError::InvalidPlan("workload name is empty".into()));
        }
        let mut source = self.initial_source.clone();
        for (index, step) in self.steps.iter().enumerate() {
            if step.name.trim().is_empty() {
                return Err(WorkloadError::InvalidPlan(format!(
                    "step {} has no name",
                    index + 1
                )));
            }
            source = super::apply_to_source(&source, &step.edit).map_err(|error| {
                WorkloadError::InvalidPlan(format!("step {}: {error}", index + 1))
            })?;
            if let Some(expected) = step.expected_source_hash {
                let actual = stable_hash(&[source.as_bytes()]);
                if expected != actual {
                    return Err(WorkloadError::InvalidPlan(format!(
                        "step {} expected source hash {expected:016x}, got {actual:016x}",
                        index + 1
                    )));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkloadResult {
    pub workload: String,
    pub step: String,
    pub revision: u64,
    pub elapsed_micros: u128,
    pub stats: RevisionStats,
    pub full_equivalent: bool,
    pub source_hash: u64,
}

#[derive(Debug)]
pub enum WorkloadError {
    InvalidPlan(String),
    Engine(EngineError),
    CorrectnessMismatch { step: String },
}

impl fmt::Display for WorkloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPlan(message) => write!(f, "invalid workload: {message}"),
            Self::Engine(error) => write!(f, "workload engine error: {error}"),
            Self::CorrectnessMismatch { step } => {
                write!(f, "incremental and full results differ after step {step:?}")
            }
        }
    }
}

impl std::error::Error for WorkloadError {}

impl From<EngineError> for WorkloadError {
    fn from(value: EngineError) -> Self {
        Self::Engine(value)
    }
}

pub fn run_workload(workload: &Workload) -> Result<Vec<WorkloadResult>, WorkloadError> {
    workload.validate()?;
    let mut engine = Engine::new(workload.initial_source.clone())?;
    let mut results = Vec::with_capacity(workload.steps.len() + 1);
    let initial = engine.compare_full();
    if workload.require_full_equivalence && !initial.equivalent {
        return Err(WorkloadError::CorrectnessMismatch {
            step: "initial".into(),
        });
    }
    results.push(WorkloadResult {
        workload: workload.name.clone(),
        step: "initial".into(),
        revision: engine.revision(),
        elapsed_micros: 0,
        stats: engine.stats(),
        full_equivalent: initial.equivalent,
        source_hash: stable_hash(&[engine.source().as_bytes()]),
    });
    for step in &workload.steps {
        let started = Instant::now();
        engine.apply_edit(engine.revision(), step.edit.clone())?;
        let elapsed_micros = started.elapsed().as_micros();
        let comparison = engine.compare_full();
        if workload.require_full_equivalence && !comparison.equivalent {
            return Err(WorkloadError::CorrectnessMismatch {
                step: step.name.clone(),
            });
        }
        results.push(WorkloadResult {
            workload: workload.name.clone(),
            step: step.name.clone(),
            revision: engine.revision(),
            elapsed_micros,
            stats: engine.stats(),
            full_equivalent: comparison.equivalent,
            source_hash: stable_hash(&[engine.source().as_bytes()]),
        });
    }
    Ok(results)
}
