use std::collections::VecDeque;
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum FaultPoint {
    AfterSourceEdit,
    AfterParse,
    BeforeCommit,
    AfterSnapshotBody,
}

impl FaultPoint {
    pub const fn name(self) -> &'static str {
        match self {
            Self::AfterSourceEdit => "after-source-edit",
            Self::AfterParse => "after-parse",
            Self::BeforeCommit => "before-commit",
            Self::AfterSnapshotBody => "after-snapshot-body",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InjectedFault {
    pub point: FaultPoint,
}

impl fmt::Display for InjectedFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "injected fault at {}", self.point.name())
    }
}

impl std::error::Error for InjectedFault {}

#[derive(Clone, Debug, Default)]
pub struct FaultSchedule {
    queue: VecDeque<FaultPoint>,
}

impl FaultSchedule {
    pub fn once(point: FaultPoint) -> Self {
        Self {
            queue: VecDeque::from([point]),
        }
    }

    pub fn push(&mut self, point: FaultPoint) {
        self.queue.push_back(point);
    }

    pub fn check(&mut self, point: FaultPoint) -> Result<(), InjectedFault> {
        if self.queue.front().copied() == Some(point) {
            self.queue.pop_front();
            Err(InjectedFault { point })
        } else {
            Ok(())
        }
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}
