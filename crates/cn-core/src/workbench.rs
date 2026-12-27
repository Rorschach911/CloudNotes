use crate::BlockRecord;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::BTreeMap;

#[derive(Default, Debug, Clone, Serialize, Deserialize, Type)]
#[serde(default, deny_unknown_fields)]
pub struct WorkbenchPreferences {
    pub daily: bool,
    pub weekly: bool,
    /// One physical letter per editor action. The Alt+Shift prefix is fixed.
    pub shortcuts: BTreeMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct WorkspaceOverview {
    pub tasks: Vec<BlockRecord>,
    pub recent: Vec<String>,
    pub preferences: WorkbenchPreferences,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BuiltInTemplate {
    Daily,
    Weekly,
    Meeting,
    Project,
}
