//! `rexboard show`, `views` and `hosts`: what the board's card, `v` and top bar show, for
//! agents.

use chrono::Utc;
use serde_json::json;

use crate::board::Row;
use crate::client::{self, Field};
use crate::error::{Error, Result};
use crate::output::{BREAK, clean, harness, labels, path, span, state_word};

/// Marks the pane's own lines, as the card does, apart from what the agent reported.
const GUTTER: &str = " │ ";

/// The most `--tail` reads, as the card does.
const TAIL_MOST: usize = 200;

/// The row `key` names among serve's rows, with the extensions' fields.
pub(crate) fn find(key: &str) -> Result<(Row, Vec<Field>)> {
    if !key.contains('/') {
        return Err(Error::usage_with(
            format!("KEY must be HOST/BLOCK_ID, as in ls --json: {key}"),
            &["rexboard ls --json"],
        ));
    }
    let rows = client::current()?;
    let shown = rows.shown_key(key);
    let row = rows
        .rows
        .into_iter()
        .find(|row| row.key == shown)
        .ok_or_else(|| Error::NotFound(format!("no pane {key}")))?;
    Ok((row, rows.fields))
}

pub fn show(key: &str, tail: Option<usize>, json: bool) -> Result<()> {
    let (row, fields) = find(key)?;
    let tail = tail
        .map(|lines| crate::tui::tail(&row, lines.min(TAIL_MOST)))
        .transpose()?;
    if json {
        let mut shown = serde_json::to_value(&row).map_err(std::io::Error::other)?;
        shown["where"] = json!(place(&row));
        if let Some(tail) = &tail {
            shown["tail"] = json!(tail);
        }
        // The row is still worth printing when its pane cannot be read.
        match crate::tui::read_screen(&row) {
            Ok(screen) => {
                let report = row.pane.updated_at.as_deref();
                shown["dialog"] = json!(crate::tui::answer::dialog_id(&screen, report));
                shown["options"] = crate::tui::answer::options_json(&screen);
            }
            Err(err) => {
                shown["dialog"] = json!(null);
                shown["options"] = json!([]);
                shown["screen_error"] = json!(err.to_string());
            }
        }
        println!("{shown}");
    } else {
        print!("{}", text(&row, &fields, tail.as_deref()));
    }
    Ok(())
}

/// The card as plain text, in its order: the bar, the message, the tail in its gutter, then the
/// facts, where first.
fn text(row: &Row, fields: &[Field], tail: Option<&[String]>) -> String {
    let mut head = vec![state_word(row)];
    head.extend(row.pane.kind.clone());
    head.push(crate::output::name(row));
    head.extend(crate::tui::card::outcome(row, Utc::now()));
    let mut out = format!("{}\n", clean(&head.join(" · ")));
    let msg = clean(row.pane.msg.as_deref().unwrap_or_default());
    for line in msg.split(BREAK).map(str::trim).filter(|l| !l.is_empty()) {
        out.push_str(&format!("{line}\n"));
    }
    for line in tail.unwrap_or_default() {
        out.push_str(&format!("{GUTTER}{line}\n"));
    }
    let mut facts = vec![
        ("where", place(row)),
        ("host", row.pane.host.clone()),
        ("harness", harness(row)),
    ];
    facts.extend(row.pane.ask.as_deref().map(|ask| ("ask", clean(ask))));
    facts.extend(row.last_turn.map(|secs| ("turn", span(secs))));
    if let Some(usage) = &row.usage {
        use crate::tui::columns::{Col, opted};
        let columns = crate::tui::prefs().columns;
        facts.extend(usage.shown_model().map(|m| ("model", clean(m))));
        facts.extend(usage.effort.as_deref().map(|e| ("effort", clean(e))));
        facts.extend(crate::output::context(usage).map(|c| ("ctx", c)));
        if opted(&columns, Col::Cost) {
            facts.extend(usage.cost_usd.map(|c| ("cost", crate::output::dollars(c))));
        }
        if opted(&columns, Col::Quota) {
            facts.extend(usage.quota_5h.map(|p| ("5h", format!("{p}%"))));
        }
    }
    for field in fields {
        if let Some(value) = row.ext.get(&field.id) {
            facts.push((field.name.as_str(), clean(value)));
        }
    }
    let title = crate::pane::bare_title(&row.pane.title);
    if !title.is_empty() {
        facts.push(("title", clean(title)));
    }
    facts.push(("source", row.pane.source.clone()));
    facts.push(("key", row.key.clone()));
    let width = facts
        .iter()
        .map(|(label, _)| label.len())
        .max()
        .unwrap_or(0);
    out.push('\n');
    for (label, value) in facts {
        out.push_str(&format!("{label:<width$}  {value}\n"));
    }
    out
}

pub(crate) fn place(row: &Row) -> String {
    path(&labels(row, false), usize::MAX)
}

pub fn views(json: bool) -> Result<()> {
    let views = crate::tui::query::views(client::current()?.fields);
    if json {
        let list: Vec<_> = views
            .iter()
            .map(|(name, by)| json!({ "name": name, "group_by": by }))
            .collect();
        println!("{}", json!(list));
        return Ok(());
    }
    let width = views.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
    for (name, by) in views {
        match by {
            Some(by) => println!("{name:<width$}  groups by {by}"),
            None => println!("{name:<width$}  one list"),
        }
    }
    Ok(())
}

pub fn hosts(json: bool) -> Result<()> {
    let rows = client::current()?;
    let list: Vec<(&String, &String, usize, Option<&String>)> = rows
        .hosts
        .iter()
        .map(|(host, state)| {
            let agents = rows
                .rows
                .iter()
                .filter(|row| &row.pane.host == host && row.pane.is_agent())
                .count();
            (host, state, agents, rows.host_errors.get(host))
        })
        .collect();
    if json {
        let list: Vec<_> = list
            .iter()
            .map(|(host, state, agents, error)| {
                json!({ "host": host, "state": state, "rows": agents, "error": error })
            })
            .collect();
        println!("{}", json!(list));
        return Ok(());
    }
    let width = list
        .iter()
        .map(|(host, ..)| host.len())
        .max()
        .unwrap_or(0)
        .max(4);
    println!("{:<width$}  {:<8}  {:>4}  ERROR", "HOST", "STATE", "ROWS");
    for (host, state, agents, error) in list {
        let error = error.map_or("-".to_owned(), |e| clean(e));
        println!("{host:<width$}  {state:<8}  {agents:>4}  {error}");
    }
    Ok(())
}
