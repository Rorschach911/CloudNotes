//! Install onboarding documents atomically in the account's first SQLCipher vault.
//! Keep the receipt independent of the pages so renaming, trashing or permanently
//! deleting a tutorial never causes it to be recreated.
use crate::{db::map_sql_err, generate_n_keys, VaultDb};
use cn_core::{new_id, now_ms, AppResult, BlockMutation, CreatePageInput, HlcClock, NodeType};
use rusqlite::params;
use serde_json::json;

const INSTALLED: &str = "cloudnotes.starter-pages.v1";

pub struct StarterPage {
    pub title: &'static str,
    pub icon: &'static str,
    pub sections: &'static [(&'static str, &'static str)],
}

impl VaultDb {
    pub fn install_starter_pages(&self, pages: &[StarterPage], clock: &HlcClock) -> AppResult<()> {
        if pages.is_empty() || self.get_kv(INSTALLED)?.is_some() {
            return Ok(());
        }
        self.with_tx(|tx| {
            // Another session might have finished installing between our read
            // and BEGIN IMMEDIATE. Claim this vault in the same transaction.
            let claimed = tx
                .execute(
                    "INSERT INTO workspace_kv (key, value_json, updated_at, hlc)
                 VALUES (?1, 'true', ?2, ?3) ON CONFLICT(key) DO NOTHING",
                    params![INSTALLED, now_ms(), clock.tick()],
                )
                .map_err(map_sql_err)?;
            if claimed == 0 {
                return Ok(());
            }

            for doc in pages {
                let page = Self::create_page_in_tx(
                    tx,
                    &CreatePageInput {
                        workspace_id: self.workspace_id().to_owned(),
                        parent_id: None,
                        after_page_id: None,
                        node_type: NodeType::Document,
                        title: doc.title.to_owned(),
                        icon: Some(doc.icon.to_owned()),
                        template_id: None,
                        is_template: Some(false),
                    },
                    clock,
                )?;
                let blocks = doc
                    .sections
                    .iter()
                    .flat_map(|&(heading, text)| [("heading", heading), ("paragraph", text)])
                    .zip(generate_n_keys(doc.sections.len() * 2, clock.device_id()))
                    .map(|((kind, text), order_key)| BlockMutation::UpsertBlock {
                        id: new_id(),
                        parent_id: None,
                        order_key,
                        block_type: kind.to_owned(),
                        props_json: if kind == "heading" {
                            json!({"level": 2}).to_string()
                        } else {
                            "{}".into()
                        },
                        content_json: json!([{"type":"text", "text":text}]).to_string(),
                        plain_text: text.to_owned(),
                    })
                    .collect::<Vec<_>>();
                Self::apply_block_mutations_in_tx(tx, &page.id, &blocks, clock)?;
            }
            Ok(())
        })
    }
}
