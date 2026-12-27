//! Personal grants authorize a fixed set of operations on exactly one vault.
//! The same descriptor drives discovery, authorization and argument validation.
use crate::accounts::{invalid, Permission};
use cn_core::{
    new_id, AppError, AppResult, BlockMutation, CreatePageInput, HlcClock, NodeType,
    PageBlocksResponse, PageNode, SearchQuery, SearchScope,
};
use cn_storage::{key_between, VaultDb};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const MAX_EXPORT: usize = 64 * 1024;
const MAX_DEPTH: usize = 128;
const PAGE: &[(&str, usize)] = &[("page_id", 128)];

struct Tool {
    name: &'static str,
    description: &'static str,
    permission: Permission,
    fields: &'static [(&'static str, usize)],
}

const TOOLS: &[Tool] = &[
    Tool { name:"list_pages", description:"List up to 100 visible pages", permission:Permission::Read, fields:&[] },
    Tool { name:"search_notes", description:"Search visible notes in this workspace", permission:Permission::Read, fields:&[("query",128)] },
    Tool { name:"read_page", description:"Read a visible note as plain text", permission:Permission::Read, fields:PAGE },
    Tool { name:"create_page", description:"Create a root document with a title and return its ID", permission:Permission::Write, fields:&[("title",128)] },
    Tool { name:"append_text", description:"Append one plain-text paragraph to a writable document", permission:Permission::Write, fields:&[("page_id",128),("text",4096)] },
    Tool { name:"export_page", description:"Export one visible document as Markdown, excluding attachments and references (64 KiB limit)", permission:Permission::Export, fields:PAGE },
];

pub(super) fn list(permissions: &[Permission]) -> Value {
    let tools: Vec<_> = TOOLS.iter().filter(|tool| permissions.contains(&tool.permission)).map(|tool| {
        let mut properties = json!({});
        let mut required = Vec::new();
        for &(field, limit) in tool.fields {
            properties[field] = json!({"type":"string","minLength":1,"maxLength":limit});
            required.push(field);
        }
        json!({
            "name":tool.name, "description":tool.description,
            "annotations":{"readOnlyHint":tool.permission != Permission::Write, "destructiveHint":false, "openWorldHint":false},
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}
        })
    }).collect();
    json!({"tools":tools})
}

fn bad() -> AppError {
    invalid("无法访问该工具或页面。")
}

// A child of a locked/trashed/missing page is not visible even by exact ID.
// Bound the walk so malformed or cyclic hierarchies fail closed.
pub(super) fn visible(tree: &[PageNode]) -> HashSet<&str> {
    let nodes: HashMap<_, _> = tree.iter().map(|node| (node.id.as_str(), node)).collect();
    tree.iter()
        .filter_map(|node| {
            let mut cursor = node;
            for _ in 0..MAX_DEPTH {
                if cursor.is_deleted || cursor.is_node_locked {
                    return None;
                }
                match cursor.parent_id.as_deref() {
                    None => return Some(node.id.as_str()),
                    Some(parent) => cursor = nodes.get(parent)?,
                }
            }
            None
        })
        .collect()
}

pub(super) fn call(
    db: &VaultDb,
    clock: &HlcClock,
    permissions: &[Permission],
    params: &Value,
    remaining: Option<u64>,
) -> AppResult<Value> {
    let name = params["name"].as_str().ok_or_else(bad)?;
    let tool = TOOLS
        .iter()
        .find(|t| t.name == name && permissions.contains(&t.permission))
        .ok_or_else(bad)?;
    if params
        .as_object()
        .ok_or_else(bad)?
        .keys()
        .any(|key| !matches!(key.as_str(), "name" | "arguments"))
    {
        return Err(bad());
    }
    let empty = json!({});
    let args = params
        .get("arguments")
        .unwrap_or(&empty)
        .as_object()
        .ok_or_else(bad)?;
    if args.len() != tool.fields.len() {
        return Err(bad());
    }
    let input = |field: &str| args.get(field).and_then(Value::as_str).ok_or_else(bad);
    for &(field, limit) in tool.fields {
        let value = input(field)?;
        if value.trim().is_empty()
            || value.chars().count() > limit
            || value
                .chars()
                .any(|ch| ch.is_control() && !(field == "text" && matches!(ch, '\r' | '\n' | '\t')))
        {
            return Err(bad());
        }
    }
    if name == "create_page" {
        let page = CreatePageInput {
            workspace_id: db.workspace_id().to_owned(),
            title: input("title")?.trim().to_owned(),
            node_type: NodeType::Document,
            parent_id: None,
            after_page_id: None,
            icon: None,
            template_id: None,
            is_template: Some(false),
        };
        quota(remaining, &page)?;
        return Ok(json!({"page_id":db.create_page(&page, clock)?.id}));
    }

    let tree = db.get_page_tree()?;
    let pages = visible(&tree);
    let brief = |s: &str| s.chars().take(240).collect::<String>();
    match name {
        "list_pages" => Ok(Value::Array(
            tree.iter()
                .filter(|p| pages.contains(p.id.as_str()))
                .take(100)
                .map(|p| json!({"page_id":p.id, "title":brief(&p.title)}))
                .collect(),
        )),
        "search_notes" => {
            let hits = db.search(
                &SearchQuery {
                    query: input("query")?.into(),
                    workspace_ids: Some(vec![db.workspace_id().into()]),
                    scope: SearchScope::All,
                    limit: Some(20),
                    updated_since: None,
                    tag_ids: None,
                },
                &HashSet::new(),
            )?;
            Ok(Value::Array(hits.into_iter()
                .filter(|h| h.workspace_id == db.workspace_id() && pages.contains(h.page_id.as_str()))
                .map(|h| json!({"page_id":h.page_id, "title":brief(&h.title), "snippet":brief(&h.snippet)}))
                .collect()))
        }
        "read_page" | "append_text" | "export_page" => {
            let id = input("page_id")?;
            if !pages.contains(id) {
                return Err(bad());
            }
            let page = db.get_page_blocks(id)?;
            if page.page.is_deleted || page.page.is_node_locked || page.page.id != id {
                return Err(bad());
            }
            match name {
                "read_page" => {
                    let text: String = page
                        .blocks
                        .iter()
                        .filter(|b| !b.is_deleted && b.page_id == id)
                        .flat_map(|b| b.plain_text.chars().chain(std::iter::once('\n')))
                        .take(32_768)
                        .collect();
                    Ok(json!({"title":brief(&page.page.title),"text":text}))
                }
                "append_text" if page.page.node_type == NodeType::Document => {
                    append(db, clock, &page, input("text")?, remaining)
                }
                "export_page" if page.page.node_type == NodeType::Document => markdown(&page),
                _ => Err(bad()),
            }
        }
        _ => Err(bad()),
    }
}

// Match the server's pre-write quota check on serialized mutation data, including
// generated block IDs, duplicated searchable text and JSON escaping.
fn quota(remaining: Option<u64>, mutation: &impl serde::Serialize) -> AppResult<()> {
    if let Some(bytes) = remaining {
        if serde_json::to_vec(mutation)?.len() as u64 > bytes {
            return Err(invalid("存储配额不足。"));
        }
    }
    Ok(())
}

fn append(
    db: &VaultDb,
    clock: &HlcClock,
    page: &PageBlocksResponse,
    text: &str,
    remaining: Option<u64>,
) -> AppResult<Value> {
    // PageNode does not contain read_only_lock. Check metadata all the way to
    // the root under the server's command mutex before creating a new block.
    let mut cursor = page.page.clone();
    for _ in 0..MAX_DEPTH {
        if cursor.page_props.read_only_lock
            || cursor.is_deleted
            || cursor.is_node_locked
            || cursor.is_template
        {
            return Err(bad());
        }
        let Some(parent) = cursor.parent_id else {
            break;
        };
        cursor = db.get_page_meta(&parent)?;
    }
    if cursor.parent_id.is_some() {
        return Err(bad());
    }
    let last = page
        .blocks
        .iter()
        .filter(|b| !b.is_deleted && b.parent_id.is_none() && b.page_id == page.page.id)
        .map(|b| b.order_key.as_str())
        .max();
    let block = BlockMutation::UpsertBlock {
        id: new_id(),
        parent_id: None,
        order_key: key_between(last, None, clock.device_id()),
        block_type: "paragraph".into(),
        props_json: "{}".into(),
        content_json: json!([{"type":"text","text":text}]).to_string(),
        plain_text: text.to_owned(),
    };
    quota(remaining, &block)?;
    db.apply_block_mutations(&page.page.id, &[block], clock)?;
    Ok(json!({"page_id":page.page.id,"appended":true}))
}

pub(super) fn is_write(name: &str) -> bool {
    TOOLS
        .iter()
        .any(|t| t.name == name && t.permission == Permission::Write)
}

// Keep export separate from the normal workspace exporter. It must not follow
// subpages, synced blocks, links or attachments, write files or return paths.
fn markdown(page: &PageBlocksResponse) -> AppResult<Value> {
    let mut children: HashMap<_, Vec<_>> = HashMap::new();
    for block in &page.blocks {
        if !block.is_deleted && block.page_id == page.page.id {
            children
                .entry(block.parent_id.as_deref())
                .or_default()
                .push(block);
        }
    }
    let mut out = String::from("# ");
    escaped(&mut out, &page.page.title)?;
    let mut pending = children.remove(&None).unwrap_or_default();
    pending.reverse();
    while let Some(block) = pending.pop() {
        let prefix = match block.block_type.as_str() {
            "paragraph" | "code_block" | "callout" | "column" | "column_list" | "toggle" => "",
            "heading" => "## ",
            "quote" => "> ",
            "bullet_list_item" => "- ",
            "ordered_list_item" => "1. ",
            "todo_item" => {
                let props: Value = serde_json::from_str(&block.props_json)?;
                if props["checked"] == true {
                    "- [x] "
                } else {
                    "- [ ] "
                }
            }
            _ => continue,
        };
        if let Some(nested) = children.remove(&Some(block.id.as_str())) {
            pending.extend(nested.into_iter().rev());
        }
        // Only literal text from supported blocks. plain_text also includes
        // attachment filenames and labels of referenced pages.
        let content: Value = serde_json::from_str(&block.content_json)?;
        let Some(nodes) = content.as_array() else {
            continue;
        };
        let mut paragraph = String::new();
        for node in nodes {
            match node["type"].as_str() {
                Some("text") => escaped(&mut paragraph, node["text"].as_str().ok_or_else(bad)?)?,
                Some("hardBreak") => paragraph.push('\n'),
                _ => (),
            }
        }
        if !paragraph.trim().is_empty() {
            out.push_str("\n\n");
            out.push_str(prefix);
            out.push_str(&paragraph);
            if out.len() > MAX_EXPORT {
                return Err(bad());
            }
        }
    }
    let output = json!({"markdown":out});
    if serde_json::to_vec(&output)?.len() > MAX_EXPORT {
        return Err(bad());
    }
    Ok(output)
}

fn escaped(out: &mut String, text: &str) -> AppResult<()> {
    for ch in text.chars() {
        if "\\`*_[]<>!#|~".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
        if out.len() > MAX_EXPORT {
            return Err(bad());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cn_core::{PageProps, UpdatePageMetaInput};
    use Permission::{Export, Read, Write};

    fn vault() -> (tempfile::TempDir, VaultDb, HlcClock) {
        let tmp = tempfile::tempdir().unwrap();
        let db = VaultDb::open(tmp.path().join("vault.db"), "shared", &[42; 32]).unwrap();
        (tmp, db, HlcClock::new("mcp-test"))
    }

    fn request(name: &str, args: Value) -> Value {
        json!({"name":name,"arguments":args})
    }

    #[test]
    fn scopes_are_independent_and_unrecognized_input_cannot_write() {
        let (_tmp, db, clock) = vault();
        for flags in 0u8..8 {
            let mut granted = vec![];
            let mut expected = vec![];
            if flags & 1 != 0 {
                granted.push(Read);
                expected.extend(["list_pages", "search_notes", "read_page"]);
            }
            if flags & 2 != 0 {
                granted.push(Write);
                expected.extend(["create_page", "append_text"]);
            }
            if flags & 4 != 0 {
                granted.push(Export);
                expected.push("export_page");
            }
            let info = list(&granted);
            let names: Vec<_> = info["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| {
                    let name = t["name"].as_str().unwrap();
                    assert_eq!(t["annotations"]["readOnlyHint"], !is_write(name));
                    assert_eq!(t["inputSchema"]["additionalProperties"], false);
                    name
                })
                .collect();
            assert_eq!(names, expected);
        }
        for args in [
            json!({}),
            json!({"title":""}),
            json!({"title":"   "}),
            json!({"title":"x".repeat(129)}),
            json!({"title":"test","parent_id":"other"}),
            json!({"title":"test","text":"body"}),
            json!({"title":false}),
        ] {
            assert!(call(&db, &clock, &[Write], &request("create_page", args), None).is_err());
        }
        let create = request("create_page", json!({"title":"confidential"}));
        assert!(call(&db, &clock, &[Read, Export], &create, None).is_err());
        assert!(call(&db, &clock, &[Write], &create, Some(2)).is_err());
        assert!(db.get_page_tree().unwrap().is_empty());
        let result = call(&db, &clock, &[Write], &create, None).unwrap();
        assert_eq!(result.as_object().unwrap().len(), 1);
        let id = result["page_id"].as_str().unwrap();
        let append = request("append_text", json!({"page_id":id,"text":"jasmine meadow"}));
        assert!(call(&db, &clock, &[Write], &append, Some(4)).is_err());
        assert!(db.get_page_blocks(id).unwrap().blocks.is_empty());
        let result = call(&db, &clock, &[Write], &append, None).unwrap();
        assert_eq!(result, json!({"page_id":id,"appended":true}));
        assert_eq!(db.get_unpushed_ops(None).unwrap().len(), 2);
        let hits = call(
            &db,
            &clock,
            &[Read],
            &request("search_notes", json!({"query":"jasmine"})),
            Some(0),
        )
        .unwrap();
        assert_eq!(hits[0]["page_id"], id);
    }

    #[test]
    fn locked_parent_read_only_and_trash_are_respected() {
        let (_tmp, db, clock) = vault();
        let parent = call(
            &db,
            &clock,
            &[Write],
            &request("create_page", json!({"title":"parent"})),
            None,
        )
        .unwrap();
        let parent = parent["page_id"].as_str().unwrap();
        let child = db
            .create_page(
                &CreatePageInput {
                    workspace_id: "shared".into(),
                    parent_id: Some(parent.into()),
                    after_page_id: None,
                    node_type: NodeType::Document,
                    title: "child".into(),
                    icon: None,
                    template_id: None,
                    is_template: None,
                },
                &clock,
            )
            .unwrap();
        let lock = |id: &str, readonly, locked| {
            db.update_page_meta(
                &UpdatePageMetaInput {
                    workspace_id: "shared".into(),
                    page_id: id.into(),
                    title: None,
                    icon: None,
                    cover_json: None,
                    page_props: Some(PageProps {
                        read_only_lock: readonly,
                        ..Default::default()
                    }),
                    is_favorite: None,
                    is_template: None,
                    is_node_locked: Some(locked),
                    node_lock_meta_json: None,
                },
                &clock,
            )
            .unwrap();
        };
        let run = |name: &str| {
            let mut args = json!({"page_id":child.id});
            if name == "append_text" {
                args["text"] = json!("test");
            }
            call(
                &db,
                &clock,
                &[Read, Write, Export],
                &request(name, args),
                None,
            )
        };
        lock(&child.id, true, false);
        assert!(run("append_text").is_err());
        lock(&child.id, false, false);
        lock(parent, true, false);
        assert!(run("append_text").is_err());
        assert!(run("read_page").is_ok());
        lock(parent, false, true);
        for name in ["read_page", "export_page", "append_text"] {
            assert!(run(name).is_err());
        }
        lock(parent, false, false);
        assert!(run("append_text").is_ok());
        db.trash_page(parent, &clock).unwrap();
        for name in ["read_page", "export_page", "append_text"] {
            assert!(run(name).is_err());
        }
    }

    #[test]
    fn markdown_excludes_files_linked_pages_and_oversize_output() {
        let (_tmp, db, clock) = vault();
        let created = call(
            &db,
            &clock,
            &[Write],
            &request("create_page", json!({"title":"Guide"})),
            None,
        )
        .unwrap();
        let id = created["page_id"].as_str().unwrap();
        let add = |order: &str, kind: &str, content: Value| {
            db.apply_block_mutations(
                id,
                &[BlockMutation::UpsertBlock {
                    id: new_id(),
                    parent_id: None,
                    order_key: order.into(),
                    block_type: kind.into(),
                    props_json: json!({"path":"/private/data","sourceBlockId":"other"}).to_string(),
                    content_json: content.to_string(),
                    plain_text: "Private metadata".into(),
                }],
                &clock,
            )
            .unwrap();
        };
        add(
            "a",
            "heading",
            json!([{"type":"text","text":"Hello"},{"type":"pageLink","attrs":{"title":"other"}}]),
        );
        for (order, kind) in [
            ("b", "file"),
            ("c", "synced_block"),
            ("d", "subpage_ref"),
            ("e", "image"),
        ] {
            add(
                order,
                kind,
                json!([{"type":"text","text":"Private metadata"}]),
            );
        }
        let export = || {
            call(
                &db,
                &clock,
                &[Export],
                &request("export_page", json!({"page_id":id})),
                None,
            )
        };
        assert_eq!(export().unwrap(), json!({"markdown":"# Guide\n\n## Hello"}));
        add(
            "f",
            "paragraph",
            json!([{"type":"text","text":"x".repeat(MAX_EXPORT)}]),
        );
        assert!(export().is_err());
    }
}
