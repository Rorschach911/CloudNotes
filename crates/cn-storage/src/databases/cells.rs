//! Apply a checked cell edit and its optional checkbox rule in one transaction.
//! Automation can only set an existing choice in the same table, never run
//! arbitrary expressions or dispatch actions. Remote replay uses the stored result.
use cn_core::{AppError, AppResult, UpdateDatabaseRowInput};
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{Map, Value};

use crate::db::map_sql_err;

pub(super) fn edit(
    tx: &Transaction<'_>,
    current: &str,
    input: &UpdateDatabaseRowInput,
) -> AppResult<String> {
    let Some(json) = &input.values_json else {
        return Ok(current.to_string());
    };
    let existing: Map<String, Value> = serde_json::from_str(current)?;
    let submitted: Map<String, Value> = serde_json::from_str(json)?;
    let mut result = if let Some(id) = &input.changed_field_id {
        let expected: Value = serde_json::from_str(
            input
                .expected_value_json
                .as_deref()
                .ok_or_else(|| AppError::InvalidInput("缺少原单元格值。".into()))?,
        )?;
        if existing.get(id).unwrap_or(&Value::Null) != &expected {
            return Err(AppError::InvalidInput(
                "此单元格已被修改，请刷新后重试。".into(),
            ));
        }
        let kind: String = tx.query_row(
            "SELECT field_type FROM database_fields WHERE database_id=?1 AND id=?2 AND is_deleted=0",
            params![input.database_id,id], |r| r.get(0),
        ).optional().map_err(map_sql_err)?
            .ok_or_else(|| AppError::NotFound("字段已删除。".into()))?;
        if matches!(
            kind.as_str(),
            "formula" | "rollup" | "auto_id" | "title" | "created_time" | "updated_time"
        ) {
            return Err(AppError::InvalidInput("只读字段无法手动编辑。".into()));
        }
        let mut next = existing.clone();
        next.insert(
            id.clone(),
            submitted.get(id).cloned().unwrap_or(Value::Null),
        );
        next
    } else {
        submitted
    };
    let mut stmt = tx
        .prepare_cached(
            "SELECT id, options_json FROM database_fields
         WHERE database_id=?1 AND is_deleted=0 AND field_type='checkbox' ORDER BY id",
        )
        .map_err(map_sql_err)?;
    let rules = stmt
        .query_map([&input.database_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(map_sql_err)?;
    for rule in rules {
        let (source, options) = rule.map_err(map_sql_err)?;
        let Some(checked) = result.get(&source).and_then(Value::as_bool) else {
            continue;
        };
        if existing
            .get(&source)
            .and_then(Value::as_bool)
            .unwrap_or(false)
            == checked
        {
            continue;
        }
        let options: Value = serde_json::from_str(&options).unwrap_or_default();
        let rule = &options["automation"];
        if rule["checked"].as_bool() != Some(checked) {
            continue;
        }
        let (Some(target), Some(choice)) = (rule["targetFieldId"].as_str(), rule["value"].as_str())
        else {
            continue;
        };
        let choices: Option<String> = tx
            .query_row(
                "SELECT options_json FROM database_fields
             WHERE database_id=?1 AND field_type='select' AND id=?2 AND is_deleted=0",
                params![input.database_id, target],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sql_err)?;
        let Some(choices) = choices else {
            continue;
        };
        let options: Value = serde_json::from_str(&choices).unwrap_or_default();
        if options
            .get("choices")
            .or_else(|| options.get("options"))
            .and_then(Value::as_array)
            .is_some_and(|list| list.iter().any(|item| item["id"] == choice))
        {
            result.insert(target.into(), Value::String(choice.to_owned()));
        }
    }
    Ok(serde_json::to_string(&result)?)
}
