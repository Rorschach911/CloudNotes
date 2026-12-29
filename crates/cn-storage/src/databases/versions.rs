//! A multi-value register per cell. Keep the displayed value in values_json,
//! concurrent alternatives in cell_hlcs and only one superseded clock per
//! writer. Observing a newer row never implicitly acknowledges a cell edit.
use std::collections::{BTreeMap, BTreeSet};

use cn_core::{AppError, AppResult, HlcTimestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

type Values = Map<String, Value>;
type Versions = BTreeMap<String, Cell>;
type Candidates = BTreeMap<String, Value>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Cell {
    current: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    seen: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pending: Candidates,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Initial(String),
    Versioned(Cell),
}

fn decode(clocks: &str) -> serde_json::Result<Versions> {
    let raw: BTreeMap<String, Stored> = serde_json::from_str(clocks)?;
    Ok(raw
        .into_iter()
        .map(|(id, value)| {
            let cell = match value {
                Stored::Initial(version) => Cell::new(version),
                Stored::Versioned(cell) => cell,
            };
            (id, cell)
        })
        .collect())
}

pub(crate) fn validate_cell_versions(raw: &str) -> AppResult<()> {
    let max_ms = (cn_core::now_ms() + 86_400_000) as u64;
    for cell in decode(raw)?.into_values() {
        for version in cell.seen.values().chain(cell.pending.keys()).chain([&cell.current]) {
            if !HlcTimestamp::parse(version).is_some_and(|h| h.physical_ms <= max_ms && h.to_wire() == *version) {
                return Err(AppError::InvalidInput("无效的单元格版本".into()));
            }
        }
    }
    Ok(())
}

fn writer(hlc: &str) -> String {
    HlcTimestamp::parse(hlc)
        .map(|stamp| stamp.device_id)
        .unwrap_or_else(|| hlc.to_owned())
}

impl Cell {
    fn new(current: String) -> Self {
        Self {
            current,
            seen: BTreeMap::new(),
            pending: BTreeMap::new(),
        }
    }

    fn observe(&mut self, stamp: &str) {
        let last = self.seen.entry(writer(stamp)).or_default();
        if last.as_str() < stamp {
            *last = stamp.to_owned();
        }
    }

    fn superseded(&self, stamp: &str) -> bool {
        self.seen
            .get(&writer(stamp))
            .is_some_and(|latest| latest.as_str() >= stamp)
    }

    fn candidates(&self, current: Option<&Value>) -> Candidates {
        let mut values = self.pending.clone();
        values.insert(
            self.current.clone(),
            current.cloned().unwrap_or(Value::Null),
        );
        values
    }

    fn conflicted(&self, current: Option<&Value>) -> bool {
        self.pending
            .values()
            .any(|value| value != current.unwrap_or(&Value::Null))
    }

    fn update(&self, next: &str) -> Self {
        let mut result = Self::new(next.to_owned());
        result.seen.clone_from(&self.seen);
        result.observe(&self.current);
        for prior in self.pending.keys() {
            result.observe(prior);
        }
        result
    }
}

/// A resolution must name every version the UI compared, including the winner.
/// A newly arrived third edit invalidates the choice, even if the displayed
/// value itself didn't change while the user was reading.
pub(super) fn write(
    clocks: &str,
    before: &str,
    after: &str,
    hlc: &str,
    resolution: Option<(&str, &[String])>,
) -> AppResult<String> {
    let mut versions = decode(clocks)?;
    let old: Values = serde_json::from_str(before)?;
    let new: Values = serde_json::from_str(after)?;
    if let Some((field, acknowledgements)) = resolution {
        let valid = versions.get(field).is_some_and(|cell| {
            let expected: BTreeSet<&String> = acknowledgements.iter().collect();
            cell.conflicted(old.get(field))
                && expected == cell.pending.keys().chain([&cell.current]).collect()
        });
        if !valid {
            return Err(AppError::InvalidInput(
                "冲突版本已变化，请重新对比。".into(),
            ));
        }
    }
    let mut fields: BTreeSet<String> = old.keys().chain(new.keys()).cloned().collect();
    // Keeping a removed value is also a decision, even when neither map has that key.
    if let Some((field, _)) = resolution {
        fields.insert(field.to_owned());
    }
    for id in fields {
        let resolving = resolution.is_some_and(|(field, _)| field == id);
        if !resolving && old.get(&id) == new.get(&id) {
            continue;
        }
        let next = if let Some(current) = versions.get(&id) {
            if !resolving && current.conflicted(old.get(&id)) {
                return Err(AppError::InvalidInput(
                    "此单元格有离线编辑冲突，请先对比并选择保留的版本。".into(),
                ));
            }
            current.update(hlc)
        } else {
            Cell::new(hlc.to_owned())
        };
        versions.insert(id, next);
    }
    Ok(serde_json::to_string(&versions)?)
}

/// Return the independently merged cell values and their version metadata.
/// A stale snapshot cannot resurrect an edit after a resolution is observed.
pub(super) fn merge(
    clocks: &str,
    values: &str,
    incoming_clocks: &str,
    incoming_values: &str,
) -> AppResult<Option<(String, String)>> {
    let mut versions = decode(clocks)?;
    let mut local: Values = serde_json::from_str(values)?;
    let incoming: Values = serde_json::from_str(incoming_values)?;
    let mut changed = false;
    for (id, remote) in decode(incoming_clocks)? {
        let next = if let Some(current) = versions.get(&id) {
            if current == &remote {
                continue;
            }
            let mut edits = current.candidates(local.get(&id));
            edits.retain(|stamp, _| !remote.superseded(stamp));
            edits.extend(
                remote
                    .candidates(incoming.get(&id))
                    .into_iter()
                    .filter(|(stamp, _)| !current.superseded(stamp)),
            );
            let Some((latest, _)) = edits.pop_last() else {
                return Err(AppError::InvalidInput("单元格版本记录不一致。".into()));
            };
            let mut next = Cell {
                current: latest,
                seen: current.seen.clone(),
                pending: edits,
            };
            for stamp in remote.seen.values() {
                next.observe(stamp);
            }
            if current == &next {
                continue;
            }
            next
        } else {
            remote.clone()
        };
        if next.current == remote.current {
            match incoming.get(&id) {
                Some(value) => local.insert(id.clone(), value.clone()),
                None => local.remove(&id),
            };
        }
        versions.insert(id, next);
        changed = true;
    }
    if !changed {
        return Ok(None);
    }
    Ok(Some((
        serde_json::to_string(&versions)?,
        serde_json::to_string(&local)?,
    )))
}

pub(crate) fn cell_conflicts_json(
    clocks: &str,
    values: &str,
) -> serde_json::Result<Option<String>> {
    if !clocks.contains("\"pending\"") {
        return Ok(None);
    }
    let cells: Values = serde_json::from_str(values)?;
    let conflicts: BTreeMap<_, _> = decode(clocks)?
        .into_iter()
        .filter(|(id, clock)| clock.conflicted(cells.get(id)))
        .map(|(id, clock)| (id.clone(), clock.candidates(cells.get(&id))))
        .collect();
    if conflicts.is_empty() {
        return Ok(None);
    }
    serde_json::to_string(&conflicts).map(Some)
}
