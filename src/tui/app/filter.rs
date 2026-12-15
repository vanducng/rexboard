//! The `/` text and the `f` status: which rows the list keeps.

use super::*;

impl App {
    /// Whether `esc` clears the `/` text, as it does on the resident board: in `pick` and
    /// `board --once` it leaves instead, and `/` edits the text.
    pub fn esc_clears(&self) -> bool {
        !self.pick && !self.once
    }

    /// Whether the row passes the status filter, the `/` text and the kept groups.
    pub(super) fn matches(&self, row: &Row) -> bool {
        self.status.is_none_or(|status| status.matches(row))
            && self.matches_text(row)
            && self.matches_kept(row)
    }

    /// Rows the `/` text and the kept groups keep, with any status; the counts `f` shows.
    pub fn status_count(&self, status: Status) -> usize {
        self.rows
            .iter()
            .filter(|row| status.matches(row) && self.matches_text(row) && self.matches_kept(row))
            .count()
    }

    /// The `/` text: `key:value` terms match one key each, and the rest matches any label as
    /// one phrase, all ignoring case and all needing to match.
    pub(super) fn matches_text(&self, row: &Row) -> bool {
        let query = self.filter.value().to_lowercase();
        let mut free = Vec::new();
        for term in query.split_whitespace() {
            let keyed = term.split_once(':').and_then(|(key, want)| {
                if key == "mark" {
                    return Some(row.marked_by_source(want));
                }
                let value = self.value_of(row, key)?;
                Some(value.is_some_and(|v| v.to_lowercase().contains(want)))
            });
            match keyed {
                Some(true) => {}
                Some(false) => return false,
                None => free.push(term),
            }
        }
        let free = free.join(" ");
        if free.is_empty() {
            return true;
        }
        let p = &row.pane;
        let shown = &self.marked(row).plain;
        [&p.host, &p.session, &p.tab, &p.pane, &p.title, &p.state]
            .into_iter()
            .chain(p.msg.as_ref())
            .chain(Some(shown))
            .chain(p.harness.as_ref())
            .any(|field| field.to_lowercase().contains(&free))
    }

    /// The first `key:` in the `/` text that names no key, for saying so when nothing matches.
    pub fn unknown_key(&self) -> Option<String> {
        let probe = self.rows.first()?;
        self.filter
            .value()
            .to_lowercase()
            .split_whitespace()
            .filter_map(|term| term.split_once(':'))
            .find(|(key, _)| {
                !key.is_empty() && *key != "mark" && self.value_of(probe, key).is_none()
            })
            .map(|(key, _)| key.to_owned())
    }

    /// What filter key `key` reads on a row: None when no key has that name, Some(None) when
    /// the row has no value for it.
    pub(super) fn value_of<'a>(&self, row: &'a Row, key: &str) -> Option<Option<&'a str>> {
        let p = &row.pane;
        Some(Some(match key {
            "host" => &p.host,
            "state" => &p.state,
            "kind" => return Some(p.kind.as_deref()),
            "ask" => return Some(p.ask.as_deref()),
            "harness" => return Some(p.harness.as_deref()),
            "session" => &p.session,
            "tab" | "window" => &p.tab,
            "pane" | "block" => &p.pane,
            _ => {
                let (field, _) = self
                    .fields
                    .iter()
                    .find(|(f, _)| f.name == key || f.id == key)?;
                return Some(row.ext.get(&field.id).map(String::as_str));
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::testkit::*;

    /// `marked_board`'s seat-b (config) and codex (config, favorite), and a favorite and `team`
    /// mark on `local/seat-a`.
    fn by_source() -> App {
        let mut app = marked_board();
        let mut rows = app.rows.clone();
        for row in &mut rows {
            let more: &[&str] = match row.key.as_str() {
                "mini/codex" => &["favorite"],
                "local/seat-a" => &["team", "favorite"],
                _ => &[],
            };
            row.marked_by.extend(more.iter().map(|s| (*s).to_owned()));
            row.marked = !row.marked_by.is_empty();
        }
        app.set_rows(rows, app.hosts.clone());
        app
    }

    fn kept(app: &mut App, text: &str) -> Vec<String> {
        app.filter = tui_input::Input::new(text.to_owned());
        app.rows
            .iter()
            .filter(|row| app.matches(row))
            .map(|row| row.key.clone())
            .collect()
    }

    #[test]
    fn mark_keeps_the_rows_a_source_marked_and_bare_or_any_keeps_every_marked_row() {
        let mut app = by_source();
        let all = ["mini/seat-b", "mini/codex", "local/seat-a"];
        assert_eq!(kept(&mut app, "mark:config"), ["mini/seat-b", "mini/codex"]);
        assert_eq!(
            kept(&mut app, "mark:favorite"),
            ["mini/codex", "local/seat-a"]
        );
        assert_eq!(kept(&mut app, "mark:team"), ["local/seat-a"]);
        assert_eq!(kept(&mut app, "mark:"), all);
        assert_eq!(kept(&mut app, "mark:any"), all);
        assert_eq!(
            kept(&mut app, "MARK:Favorite"),
            ["mini/codex", "local/seat-a"]
        );
        assert_eq!(
            kept(&mut app, "mark:favorite host:mini"),
            ["mini/codex"],
            "and-ed with the other terms"
        );
    }

    #[test]
    fn a_source_nothing_has_is_an_empty_result_not_an_unknown_key() {
        let mut app = by_source();
        assert!(kept(&mut app, "mark:nope").is_empty());
        assert_eq!(app.unknown_key(), None, "mark is a key");
        assert!(
            kept(&mut app, "mark:fav").is_empty(),
            "a name, not a part of one"
        );
        kept(&mut app, "nope:1");
        assert_eq!(app.unknown_key().as_deref(), Some("nope"));
    }

    #[test]
    fn a_field_named_mark_is_reached_by_its_id_while_mark_means_the_source() {
        let mut app = by_source();
        let field = crate::client::Field {
            id: "fake.mark".into(),
            name: "mark".into(),
            title: "Mark".into(),
            icon: None,
            extension_icon: None,
            width: None,
        };
        app.set_extensions(vec![field], Default::default());
        let mut rows = app.rows.clone();
        rows[1].ext.insert("fake.mark".into(), "foo".into());
        let has = rows[1].key.clone();
        app.set_rows(rows, app.hosts.clone());
        assert_eq!(kept(&mut app, "fake.mark:foo"), [has]);
        assert!(kept(&mut app, "mark:foo").is_empty(), "mark: is the source");
    }

    #[test]
    fn ask_and_kind_filter_decisions_separately_from_dialogs() {
        let mut app = app();
        let mut rows = app.rows.clone();
        rows[0].pane.ask = Some("decision".into());
        rows[0].pane.kind = Some("question".into());
        rows[1].pane.kind = Some("question".into());
        app.set_rows(rows, app.hosts.clone());
        assert_eq!(kept(&mut app, "ask:decision"), ["mini/seat-b"]);
        assert_eq!(kept(&mut app, "ask:"), ["mini/seat-b"]);
        kept(&mut app, "ask:decision");
        app.selected = Some(Spot::Row("local/claude".into()));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(selected(&app), "mini/seat-b");
        assert_eq!(
            kept(&mut app, "kind:question"),
            ["mini/seat-b", "local/claude"]
        );
        assert_eq!(app.unknown_key(), None);
    }

    #[test]
    fn filter_narrows_across_groups() {
        let mut app = app();
        press(&mut app, KeyCode::Char('/'));
        for c in "mini".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        let header = |group, count| Item::Header {
            bucket: Bucket::Status(group),
            count,
            folded: false,
        };
        assert_eq!(
            app.items(),
            [
                header(Group::NeedsYou, 1),
                Item::Row(0),
                header(Group::Working, 1),
                Item::Row(2)
            ]
        );
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.items().len(), 7, "esc clears the filter");
    }

    #[test]
    fn only_kept_follows_the_current_view_and_a_kept_host_does_not_narrow_the_session_view() {
        let mut app = fleet();
        keep_in(&mut app, "session", "studio/api-1");
        keep_in(&mut app, "session", "studio/web-1");
        typed(&mut app, "f+");
        let both = ["studio/api-1", "studio/api-2", "studio/web-1"];
        assert_eq!(rows_shown(&app), both, "the session view");
        for view in ["status", "table", "host", "harness"] {
            in_view(&mut app, view);
            assert_eq!(rows_shown(&app).len(), 7, "{view} has no keeps of its own");
        }
        in_view(&mut app, "session");
        assert_eq!(rows_shown(&app), both, "the session keeps apply again");
        keep_in(&mut app, "host", "studio/api-1");
        let studio = [
            "studio/api-1",
            "studio/api-2",
            "studio/docs-1",
            "studio/web-1",
        ];
        assert_eq!(
            rows_shown(&app),
            studio,
            "the host view, not and-ed with session"
        );
        assert!(app.keep.has("session", "api@studio"));
        assert_eq!(app.kept_groupings(), [("host".to_owned(), 1, false)]);
        in_view(&mut app, "session");
        press(&mut app, KeyCode::Char('f'));
        press(&mut app, KeyCode::Char('+'));
        assert_eq!(rows_shown(&app).len(), 7, "f+ again shows all");
        assert!(
            app.keep.has("host", "studio"),
            "turning it off drops nothing"
        );
    }

    #[test]
    fn f_plus_with_nothing_kept_changes_nothing_and_says_how_to_keep() {
        let mut app = fleet();
        typed(&mut app, "f+");
        assert!(!app.keep.only);
        assert_eq!(rows_shown(&app).len(), 7);
        assert_eq!(
            app.toast(),
            Some("nothing kept · + keeps the selected row's group")
        );
    }
}
