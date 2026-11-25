use crate::forest::NodeId;
use crate::grammar::RuleKey;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ItemOrigin {
    Predicted,
    Scanned,
    Completed,
    Recovered,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ChartItem {
    pub rule: RuleKey,
    pub dot: usize,
    pub start: usize,
    pub end: usize,
    pub origin: ItemOrigin,
    pub node: Option<NodeId>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChartColumn {
    pub token_index: usize,
    pub byte_offset: usize,
    pub items: BTreeSet<ChartItem>,
    pub expected: BTreeSet<String>,
}

impl ChartColumn {
    pub fn insert(&mut self, item: ChartItem) -> bool {
        self.items.insert(item)
    }

    pub fn mark_expected(&mut self, symbol: impl Into<String>) {
        self.expected.insert(symbol.into());
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Chart {
    pub columns: Vec<ChartColumn>,
}

impl Chart {
    pub fn with_boundaries(boundaries: impl IntoIterator<Item = usize>) -> Self {
        let columns = boundaries
            .into_iter()
            .enumerate()
            .map(|(token_index, byte_offset)| ChartColumn {
                token_index,
                byte_offset,
                ..ChartColumn::default()
            })
            .collect();
        Self { columns }
    }

    pub fn column_mut(&mut self, index: usize) -> Option<&mut ChartColumn> {
        self.columns.get_mut(index)
    }

    pub fn item_count(&self) -> usize {
        self.columns.iter().map(|column| column.items.len()).sum()
    }

    pub fn furthest_nonempty(&self) -> Option<&ChartColumn> {
        self.columns
            .iter()
            .rev()
            .find(|column| !column.items.is_empty())
    }
}
