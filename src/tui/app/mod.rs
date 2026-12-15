use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tui_input::Input;
use tui_input::backend::crossterm::EventHandler;
use unicode_width::UnicodeWidthStr;

use super::answer::{Answer, Step};
use super::columns::{
    Col, Column, Columns, FieldFit, LABEL_MAX, Longest, Sort, UsageShown, field_column, free_letter,
};
use super::columns::{Dir, column_of};
use super::full::Full;
use super::keep::Keep;
use super::kept::{BoardPrefs, ViewSort};
use super::keys::{self, Act, K};
use super::markdown::{self, Block, Run};
use super::prefs::Digits;
use super::screen::Screen;
use super::status::{ALL, Status};
use super::views::{Bucket, Key, View, arrange, bucket, views};
use crate::board::{Group, Row};
use crate::client::{ExtRun, Field};
use crate::extension::action::Offered;
use crate::output::{clean, harness, labels, name, path, squeeze, wheres};
use crate::pane::Pane;
use crate::send::{Action, Expect};

mod actions;
mod answer;
mod card;
mod filter;
mod full;
mod keeping;
pub use keeping::KeepFlag;
mod pane_keys;
pub(crate) use pane_keys::{RUNS_THE_BOARD, ending, is_own, runs_rexboard, tmux_note};
mod select;
mod views;

const TOAST: Duration = Duration::from_secs(3);
/// Keys this close together are typing or a paste, not a person answering a question.
pub const GUARD: Duration = Duration::from_millis(300);
const TOO_FAST_TO_ANSWER: &str = "keys came too fast; nothing sent · a answers";
const TOO_FAST_TO_CLOSE: &str = "keys came too fast; nothing closed · dd closes";

/// A blocked row's tail is read once its card has shown this long, so j/k across rows reads none.
const SETTLE: Duration = Duration::from_millis(300);
/// Rows are numbered up to here, and a first digit waits this long for its second.
pub const NUMBERED: usize = 99;
const NUMBER_WAIT: Duration = Duration::from_millis(400);
/// How long after one `'` the next goes on to the next marked row, not back to the first.
const MARKED_WINDOW: Duration = Duration::from_secs(2);
/// A field or opt-in usage column with no value in the filtered list is hidden this long after
/// its last value goes, so a row that flips on and off does not make the layout jump.
pub const HIDE_AFTER: Duration = Duration::from_secs(10);
/// `tab` off a done row whose card showed at least this long marks it seen.
const READ: Duration = Duration::from_secs(1);

/// What a key asks the outside world to do.
#[derive(Debug, PartialEq)]
pub enum Effect {
    Seen {
        key: String,
        label: String,
        state: String,
    },
    Peek {
        key: String,
        host: String,
        session: String,
        block: String,
        /// With the pane's colours, for the full view; the card reads plain text.
        vt: bool,
        /// How many lines from the end to keep.
        lines: usize,
    },
    /// Read a pane for answer mode: its tail, and its input line with styles.
    Read {
        key: String,
        host: String,
        session: String,
        block: String,
    },
    /// Answer a pane, if it still shows `expect`; `what` names the answer.
    Send {
        key: String,
        pane: Box<Pane>,
        expect: Expect,
        action: Action,
        what: String,
    },
    /// Run an extension's action, which the operator confirmed.
    Run {
        plan: Box<crate::extension::action::Plan>,
        title: String,
    },
    /// Mark these unseen `done` rows seen.
    SeenAll(Vec<String>),
    /// Go to this row's pane.
    Jump(Box<Row>),
    /// `esc` while a jump waits for a slow Rex app: stop waiting.
    GiveUp,
    /// `-`: go to the pane before the last jump.
    Back,
    /// Close this row's pane, which the operator confirmed.
    Close(Box<Row>),
    /// Put `text` on the clipboard; `shown` is how the footer names it.
    Copy {
        text: String,
        shown: String,
    },
    /// Keep whether the card is hidden in tui.json.
    SavePrefs(Box<super::prefs::Prefs>),
    /// Keep the picker's view and sort in pick.json.
    SavePick(super::kept::ViewSort),
    /// Keep what the board's user changed of its view, sort, status and `/` text in board.json.
    SaveBoard(Vec<super::kept::Change>),
    /// Make the pane with these labels a favorite, or stop; `label` is how the footer names it.
    Favorite {
        id: Box<crate::favorites::Id>,
        on: bool,
        label: String,
    },
    /// Give the pane `key` a letter a-z, or with none take its letter away; `label` is how the
    /// footer names the pane.
    Letter {
        key: String,
        letter: Option<char>,
        label: String,
    },
    Reconnect,
    Quit,
}

/// An answer the board sent, which the card's bar names.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub key: String,
    /// `sent 1 (Yes) → seat-b 11:22:04`
    pub text: String,
    /// The report the answer was checked against.
    pub report: Option<String>,
}

/// One line of the list: a group header or a row (an index into `App::rows`).
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Header {
        bucket: Bucket,
        count: usize,
        folded: bool,
    },
    Row(usize),
    /// The blank row above a group's header, never selected.
    Gap,
}

/// What the selection rests on: a row, or a folded group's header so `z` can open it again.
#[derive(Debug, Clone, PartialEq)]
pub enum Spot {
    Row(String),
    Group(Bucket),
}

pub struct Peek {
    pub key: String,
    /// None while capturing; the lines, or why the capture failed.
    pub lines: Option<Result<Vec<String>, String>>,
    /// When the capture came back.
    pub at: Option<chrono::DateTime<chrono::Utc>>,
    /// The row's report when the tail was asked for; a later one makes it stale.
    pub updated_at: Option<String>,
}

/// Where the board stands with serve.
#[derive(Debug, Default, Clone, PartialEq)]
pub enum Link {
    /// No rows yet: serve may still be starting.
    #[default]
    Connecting,
    Up,
    /// The connection dropped or never came up, and why.
    Lost(String),
}

/// The card's last draw: its rows on screen while its text can scroll, how far it is scrolled,
/// and the most it can be.
#[derive(Default, Clone, Copy)]
pub struct CardDrawn {
    pub top: u16,
    pub bottom: u16,
    pub at: usize,
    pub last: usize,
}

/// A row's message mapped as inline markdown: MSG's one line, and the card's lines.
pub struct Marked {
    pub msg: Vec<Run>,
    pub lines: Vec<Block>,
    /// The whole message as it shows, markers gone, for `/` to match.
    pub plain: String,
}

/// What a mapping is kept against: the report's time and its text.
type Report = (Option<String>, Option<String>);

#[derive(Default)]
pub struct App {
    /// Agent rows in board order, as serve sends them.
    pub rows: Vec<Row>,
    pub panes: usize,
    pub hosts: BTreeMap<String, String>,
    /// The enabled extensions' fields in `enabled` order, each with its sort letter.
    pub fields: Vec<(Field, Option<char>)>,
    /// How each enabled extension's last run went.
    pub ext_runs: BTreeMap<String, ExtRun>,
    /// `config.toml bad: line 12` while serve cannot read the file.
    pub config_bad: Option<String>,
    pub selected: Option<Spot>,
    pub filter: Input,
    pub filtering: bool,
    /// `f` and a letter: only rows with that status show.
    pub status: Option<Status>,
    /// `+` keeps a row's group; with only-kept on (`f+`) only the kept groups show.
    pub keep: Keep,
    /// The `--keep` names this run opened with, matched again on each rows update.
    pub keep_flags: Vec<KeepFlag>,
    /// `--keep` named the groups, so they stay and-ed. The board's own `f+` uses the current
    /// view's grouping only.
    pub keep_every: bool,
    /// A row number's first digit, when it came and whether it jumps, while a second may follow.
    pub number: Option<(usize, Instant, bool)>,
    /// The marked row the last `'` went to, and when.
    marked_at: Option<(String, Instant)>,
    /// A jump a number's wait ended in, while the key that ended it had an effect of its own;
    /// `number_due` hands it out next.
    deferred: Option<Effect>,
    /// A prefix key (`g o z y f d`) waiting for the key after it.
    pub pending: Option<char>,
    /// The `:` prompt: a view name being typed.
    pub command: Input,
    pub commanding: bool,
    pub view: View,
    pub sort: Option<Sort>,
    /// What the enabled extensions offer on a row, from serve.
    pub offered: Vec<Offered>,
    /// An action past its key: its input line or its confirm.
    pub doing: Option<actions::Doing>,
    told_table: bool,
    /// ctrl-e and ctrl-y: the row whose card text is scrolled, and how far. Another row starts
    /// where its card opens.
    pub card_scroll: Option<(String, usize)>,
    /// Where the card was last drawn, for the keys and the wheel that scroll it.
    pub card_drawn: std::cell::Cell<CardDrawn>,
    /// Where the list's rows were last drawn: the first row's line, the first item shown, and
    /// how many rows fit. The draw sets it, so a click can find the row under it.
    pub drawn: std::cell::Cell<(u16, usize, usize)>,
    /// The first item the list keeps its place by, apart from the line a `↓ N more` would give
    /// back: what the next draw starts from, so a draw with no key gives the same frame.
    pub scrolled: std::cell::Cell<usize>,
    /// Whether the list was drawn with blank rows between its groups, which it is while they fit.
    pub spaced: std::cell::Cell<bool>,
    /// When each hideable column last had a value in the filtered list, so one that loses its
    /// last value stays HIDE_AFTER before it goes.
    held: std::cell::RefCell<Vec<(Col, Instant)>>,
    /// Each row's message as inline markdown, by key, with the report it was mapped from.
    marked: std::cell::RefCell<BTreeMap<String, (Report, std::rc::Rc<Marked>)>>,
    pub folded: BTreeSet<Bucket>,
    pub peek: Option<Peek>,
    /// The `?` key table is open in the card.
    pub keys: bool,
    /// `space`: one row's pane across the whole terminal, read again while it is open.
    pub full: Option<Full>,
    /// The row whose card shows, and since when: `tab` reads it, and a blocked row's tail waits
    /// for it to settle.
    pub shown: Option<(String, Instant)>,
    /// The row and report the last automatic tail was for, so each is read once.
    tailed: Option<(String, Option<String>)>,
    pub toast: Option<(String, Instant)>,
    pub link: Link,
    /// `rexboard pick`: the list alone; enter goes and esc gives up.
    pub pick: bool,
    /// The board keeps its view, sort, status and `/` text in board.json.
    pub remember: bool,
    /// `rexboard board --once`: the whole board, left once a jump lands or esc closes no layer.
    pub once: bool,
    /// The row a `--once` back jump found, for the loop to leave on.
    pub chosen: Option<Row>,
    /// `c` has the card showing, from tui.json; off by default.
    pub card: bool,
    /// The settings tui.json carries that the board only reads.
    pub tuning: super::prefs::Tuning,
    /// tui.json's motion, written back when `c` saves the file.
    pub motion: super::prefs::Motion,
    /// tui.json's icons, written back the same way.
    pub icons: super::prefs::Icons,
    /// tui.json's card height, written back the same way; None is the default.
    pub card_height: Option<super::prefs::CardHeight>,
    /// tui.json's opt-in columns, written back the same way.
    pub columns: Vec<String>,
    /// tui.json's column widths, written back the same way.
    pub widths: std::collections::BTreeMap<String, serde_json::Value>,
    /// Whether the card's facts take Nerd Font glyphs: REXBOARD_ICONS, else tui.json's icons.
    pub nerd: bool,
    /// The terminal's size at the last draw, which `<` and `>` move the pane against and a
    /// click is read against.
    pub width: u16,
    pub height: u16,
    /// `going to …` while a jump or a close runs; a second one starts nothing.
    pub going: Option<String>,
    /// The jump has asked the Rex app again, and `esc` stops it.
    pub waiting: bool,
    /// A jump is running, and under `--once` and `pick` `q` and `esc` give it up.
    pub jumping: bool,
    /// Why the last jump or close failed, until the next key.
    pub failed: Option<String>,
    /// `dd`: the row to close once `y` confirms it, and when it asked.
    pub closing: Option<(Row, Instant)>,
    /// When answer mode opened, until its first key: a key sooner than GUARD is typing, and
    /// leaves it.
    answer_guard: Option<Instant>,
    /// When the last key came, and whether this one came a quiet GUARD after it: typing never
    /// does, so `dd` and `a`/`i` only act on a key pressed on its own.
    last_key: Option<Instant>,
    quiet: bool,
    /// Whether the waiting prefix's key came on its own.
    pending_quiet: bool,
    /// The view and sort kept in pick.json or board.json, held until their extension fields are
    /// available.
    view_restore: Option<ViewSort>,
    needs: BTreeSet<String>,
    /// `a`: answering one row; the board's keys are off.
    pub answer: Option<Answer>,
    /// The last answer that went out, until its row needs you again.
    pub sent: Option<Sent>,
    /// The board's own pane (`REX_BLOCK`), which it never answers.
    pub own: Option<String>,
}

impl App {
    /// New rows from serve. The selection follows its key; a row that newly needs you opens
    /// NEEDS YOU if it was folded.
    /// A row's message as inline markdown, mapped once per report rather than on every frame.
    pub fn marked(&self, row: &Row) -> std::rc::Rc<Marked> {
        let report = (row.pane.updated_at.clone(), row.pane.msg.clone());
        let mut memo = self.marked.borrow_mut();
        if let Some((seen, marked)) = memo.get(&row.key)
            && *seen == report
        {
            return marked.clone();
        }
        let msg = clean(row.pane.msg.as_deref().unwrap_or_default());
        let lines = markdown::card(&markdown::lines(&msg));
        let marked = std::rc::Rc::new(Marked {
            msg: markdown::msg(row),
            plain: lines
                .iter()
                .filter_map(|block| match block {
                    Block::Text(runs)
                    | Block::Item(_, runs)
                    | Block::Quote(runs)
                    | Block::Cut(runs, _) => Some(runs),
                    Block::Blank => None,
                })
                .map(|runs| markdown::text(runs))
                .collect::<Vec<_>>()
                .join(" "),
            lines,
        });
        memo.insert(row.key.clone(), (report, marked.clone()));
        marked
    }

    pub fn set_rows(&mut self, all: Vec<Row>, hosts: BTreeMap<String, String>) {
        let viewed = self
            .full
            .as_ref()
            .and_then(|full| self.rows.iter().find(|row| row.key == full.key))
            .map(crate::output::name);
        self.panes = all.len();
        self.rows = all.into_iter().filter(|row| row.pane.is_agent()).collect();
        self.follow_keep_flags();
        let keys: BTreeSet<&str> = self.rows.iter().map(|row| row.key.as_str()).collect();
        self.marked
            .get_mut()
            .retain(|key, _| keys.contains(key.as_str()));
        self.hosts = hosts;
        self.link = Link::Up;
        let needs: BTreeSet<String> = self
            .rows
            .iter()
            .filter(|row| row.group == Group::NeedsYou)
            .map(|row| row.key.clone())
            .collect();
        if !needs.is_subset(&self.needs) {
            self.folded.remove(&Bucket::Status(Group::NeedsYou));
        }
        self.needs = needs;
        // A row that needs you again with a newer report asks something new; the old answer
        // must not sit on it.
        if let Some(sent) = &self.sent {
            let asks_again = |row: &Row| {
                row.group == Group::NeedsYou
                    && newer(row.pane.updated_at.as_deref(), sent.report.as_deref())
            };
            let stands = self
                .rows
                .iter()
                .find(|row| row.key == sent.key)
                .is_some_and(|row| !asks_again(row));
            if !stands {
                self.sent = None;
            }
        }
        if let Some((row, _)) = &self.closing
            && !self.rows.iter().any(|r| r.key == row.key)
        {
            self.say(format!(
                "{} left the board; nothing to close",
                path(&labels(row, false), usize::MAX)
            ));
            self.closing = None;
        }
        if let Some(full) = &self.full
            && !self.rows.iter().any(|row| row.key == full.key)
        {
            self.full = None;
            self.say(format!(
                "{} left the board",
                viewed.unwrap_or_else(|| "the pane".to_owned())
            ));
        }
        self.apply_view_restore();
        self.recheck_doing();
        self.keep_selection_visible();
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    /// The Rex app has not answered the jump yet, and it asks again.
    pub fn waiting_for(&mut self, app: &str) {
        self.waiting = true;
        self.going = Some(format!("waiting for the Rex app on {app}… · esc stops"));
    }

    /// A jump finished: say where it went, or keep why it failed in view.
    /// A jump, a back or a close came back.
    pub fn went(&mut self, result: Result<String, String>) {
        self.going = None;
        self.waiting = false;
        self.jumping = false;
        self.toast = None;
        match result {
            Ok(text) => self.say(text),
            Err(why) => self.failed = Some(why),
        }
    }

    pub fn toast(&self) -> Option<&str> {
        self.toast
            .as_ref()
            .filter(|(_, at)| at.elapsed() < TOAST)
            .map(|(text, _)| text.as_str())
    }

    pub fn handle(&mut self, key: KeyEvent) -> Option<Effect> {
        self.handle_at(key, Instant::now())
    }

    /// One key, at `now`. The layers take it in turn: `dd`'s question, answer mode, the full
    /// view, the `:` and `/` prompts, a pending prefix, then the board's table.
    pub fn handle_at(&mut self, key: KeyEvent, now: Instant) -> Option<Effect> {
        self.failed = None;
        self.quiet = self
            .last_key
            .is_none_or(|at| now.duration_since(at) >= GUARD);
        self.last_key = Some(now);
        let k = K::of(key);
        let stops = match key.code {
            KeyCode::Esc => self.waiting || self.once && self.jumping,
            KeyCode::Char('q') => self.once && self.jumping,
            _ => false,
        };
        if stops {
            self.waiting = false;
            self.jumping = false;
            return Some(Effect::GiveUp);
        }
        if self.doing.is_some() {
            return self.doing_key(key, now);
        }
        if let Some((row, asked)) = self.closing.take() {
            return self.answer_close(row, asked, k?, now);
        }
        if self.answer.is_some() {
            return self.answer_key(key, now);
        }
        if self.full.is_some() {
            return self.full_key(k?, now);
        }
        if self.commanding {
            match key.code {
                KeyCode::Esc => self.commanding = false,
                KeyCode::Tab => self.complete(),
                KeyCode::Enter => {
                    self.commanding = false;
                    return self.open();
                }
                _ => {
                    self.command.handle_event(&Event::Key(key));
                }
            }
            return None;
        }
        if self.filtering {
            match key.code {
                KeyCode::Esc => {
                    self.filtering = false;
                    self.filter.reset();
                }
                KeyCode::Enter => self.filtering = false,
                _ => {
                    self.filter.handle_event(&Event::Key(key));
                }
            }
            self.keep_selection_visible();
            return None;
        }
        if let Some((first, _, jump)) = self.number.take() {
            let digit = match key.code {
                KeyCode::Char(c) if k.is_some_and(|k| !k.1) => c.to_digit(10),
                _ => None,
            };
            match (digit, key.code) {
                (Some(second), _) => return self.go_number(first * 10 + second as usize, jump),
                (_, KeyCode::Esc) => return None,
                (_, KeyCode::Enter) => return self.go_number(first, jump),
                _ => {
                    let went = self.go_number(first, jump);
                    let own = self.board_key(k, now);
                    return match (went, own) {
                        (Some(_), Some(Effect::Quit)) => Some(Effect::Quit),
                        (Some(went), Some(own)) => {
                            self.deferred = Some(went);
                            Some(own)
                        }
                        (went, own) => went.or(own),
                    };
                }
            }
        }
        self.board_key(k, now)
    }

    /// A key for the board's own table, after the prompts and a number's wait have had theirs.
    fn board_key(&mut self, k: Option<K>, now: Instant) -> Option<Effect> {
        let k = k?;
        // A ctrl chord after a prefix keeps its own meaning, so ctrl-c still quits.
        if let Some(prefix) = self.pending.take()
            && !k.1
        {
            return self.after(prefix, k, now);
        }
        if keys::starts(keys::BOARD, k) {
            self.pending = k.char();
            self.pending_quiet = self.quiet;
            return None;
        }
        let act = keys::find(keys::BOARD, &[k])?;
        self.act(act, k, now)
    }

    /// The key after a prefix: `o` takes a column's letter, `f` a status's, the rest their
    /// second key from the table. Anything else, esc included, drops the prefix.
    fn after(&mut self, prefix: char, k: K, now: Instant) -> Option<Effect> {
        let letter = k.char();
        match (prefix, letter) {
            ('o', Some(letter)) if self.column_by_letter(letter).is_some() => self.sort_by(letter),
            ('o', _) if k.0 != KeyCode::Esc => self.say(format!(
                "o takes {}; esc cancels",
                self.sort_letters().join(" ")
            )),
            ('f', Some('f')) => self.status = None,
            ('f', Some('+')) => self.toggle_only_kept(),
            ('f', Some(letter)) if Status::from_letter(letter).is_some() => {
                self.status = Status::from_letter(letter);
                // Folded groups would hide the very rows asked for.
                self.unfold_all();
            }
            ('f', _) if k.0 != KeyCode::Esc => {
                let letters: Vec<String> = ALL.iter().map(|s| s.letter().to_string()).collect();
                self.say(format!("f takes {} +; ff clears", letters.join(" ")));
            }
            ('x', _) => return self.start_action(k),
            ('"', Some(letter)) if letter.is_ascii_lowercase() || letter == '-' => {
                return self.letter((letter != '-').then_some(letter));
            }
            ('"', _) if k.0 != KeyCode::Esc => {
                self.say("\" takes a-z; - clears; esc cancels");
            }
            ('o' | 'f' | '"', _) => {}
            _ => {
                let act = keys::find(keys::BOARD, &[K(KeyCode::Char(prefix), false), k])?;
                return self.act(act, k, now);
            }
        }
        self.keep_selection_visible();
        None
    }

    fn act(&mut self, act: Act, k: K, now: Instant) -> Option<Effect> {
        // `pick` only picks: nothing that leaves the list or acts on a pane but going to it.
        if self.pick
            && matches!(
                act,
                Act::Full
                    | Act::NextNeeds
                    | Act::PrevNeeds
                    | Act::Answer
                    | Act::Card
                    | Act::Back
                    | Act::Close
                    | Act::Actions
            )
        {
            return None;
        }
        match act {
            Act::Down => self.step(1),
            Act::Up => self.step(-1),
            Act::First => self.selected = self.spots().first().cloned(),
            Act::Last => self.selected = self.spots().last().cloned(),
            Act::Top | Act::Middle | Act::Bottom => {
                self.on_screen(act);
            }
            Act::CardDown => self.card_scroll(1),
            Act::CardUp => self.card_scroll(-1),
            Act::HalfDown => self.page(1, 2),
            Act::HalfUp => self.page(-1, 2),
            Act::PageDown => self.page(1, 1),
            Act::PageUp => self.page(-1, 1),
            Act::NextGroup => self.group(false),
            Act::PrevGroup => self.group(true),
            Act::NextNeeds => return self.next_waiting(now, false),
            Act::Marked => return self.go_marked(now),
            Act::Favorite => return self.favorite(),
            Act::Letter => self.pending = Some('"'),
            Act::Keep => self.keep_group(),
            Act::PrevNeeds => {
                return self.next_waiting(now, true);
            }
            Act::Nth | Act::NthOther => {
                let jump = (act == Act::Nth) == (self.tuning.digits() == Digits::Jump);
                return self.number_key(k.char()? as usize - '0' as usize, now, jump);
            }
            Act::Jump => return self.jump(),
            Act::Back => return self.back(),
            Act::Filter => self.filtering = true,
            Act::Status => self.pending = Some('f'),
            Act::Sort => self.pending = Some('o'),
            Act::Actions if self.action_pairs().is_empty() => self.say("no action for this row"),
            Act::Actions => self.pending = Some('x'),
            Act::Command => {
                self.command.reset();
                self.commanding = true;
            }
            Act::NextView | Act::PrevView => {
                let all = self.views();
                let at = all.iter().position(|v| *v == self.view).unwrap_or(0);
                let by = if act == Act::NextView {
                    1
                } else {
                    all.len() - 1
                };
                self.show(all[(at + by) % all.len()].clone());
            }
            Act::FoldToggle | Act::FoldOpen | Act::FoldClose => self.fold(act),
            Act::OpenAll => self.unfold_all(),
            Act::FoldAll => self.fold_all(),
            Act::Card => {
                self.card = !self.card;
                return Some(Effect::SavePrefs(Box::new(self.prefs())));
            }
            Act::Full => return self.open_full(now),
            Act::Answer => return self.start_answer(now),
            Act::Seen => {
                return self.current().map(|row| Effect::Seen {
                    key: row.key.clone(),
                    label: path(&labels(row, true), usize::MAX),
                    state: row.pane.state.clone(),
                });
            }
            Act::Close if !self.pending_quiet => self.say(TOO_FAST_TO_CLOSE),
            Act::Close => self.ask_close(now),
            Act::CopyMsg => return self.copy(false),
            Act::CopyPlace => return self.copy(true),
            Act::Reconnect => {
                self.link = Link::Connecting;
                return Some(Effect::Reconnect);
            }
            Act::Keys => self.keys = !self.keys,
            Act::Cancel if self.pick => return Some(Effect::Quit),
            Act::Cancel if self.keys => self.keys = false,
            Act::Cancel if self.once => return Some(Effect::Quit),
            Act::Cancel => {
                self.filter.reset();
                self.status = None;
                self.peek = None;
                self.sort = None;
                self.forget_sort();
                self.keep_selection_visible();
            }
            // `q` closes the layer in front, and quits only from the bare board.
            Act::Quit if self.keys && k.0 == KeyCode::Char('q') => self.keys = false,
            Act::Quit => return Some(Effect::Quit),
            Act::Leave => {}
        }
        None
    }
}

/// Whether report `a` came after `b`.
fn newer(a: Option<&str>, b: Option<&str>) -> bool {
    let at = |s: Option<&str>| s.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
    match (at(a), at(b)) {
        (Some(a), Some(b)) => a > b,
        _ => a != b,
    }
}

/// A field column's id, as views and sorts name it.
fn id_of(column: &Column) -> &'static str {
    match column.id {
        Col::Field(id) => id,
        _ => unreachable!("a field column"),
    }
}

fn peek(row: &Row, vt: bool, lines: usize) -> Effect {
    Effect::Peek {
        lines,
        key: row.key.clone(),
        host: row.pane.host.clone(),
        session: row.pane.session_id.clone(),
        block: row.pane.block_id.clone(),
        vt,
    }
}

fn read(row: &Row) -> Effect {
    Effect::Read {
        key: row.key.clone(),
        host: row.pane.host.clone(),
        session: row.pane.session_id.clone(),
        block: row.pane.block_id.clone(),
    }
}

#[cfg(test)]
pub mod testkit;

#[cfg(test)]
mod tests {
    use super::testkit::*;
    use super::*;

    /// Every key in the board's table does something on a board with rows: an effect, a
    /// change on screen or a word in the footer. None is listed and silently ignored.
    #[test]
    fn every_key_in_the_table_does_something() {
        for entry in keys::BOARD {
            for seq in entry.seqs {
                let did = ["local/seat-a", "mini/seat-b"].iter().any(|from| {
                    let mut app = app();
                    app.drawn.set((3, 0, 20));
                    app.selected = Some(Spot::Row((*from).into()));
                    if matches!(entry.act, Act::Cancel | Act::FoldOpen | Act::OpenAll) {
                        app.status = Some(Status::Done);
                        app.selected = Some(Spot::Group(Bucket::Status(Group::NeedsYou)));
                        app.folded.insert(Bucket::Status(Group::NeedsYou));
                    }
                    let before = state_of(&app);
                    let mut effect = None;
                    for k in seq.iter() {
                        let modifiers = if k.1 {
                            KeyModifiers::CONTROL
                        } else {
                            KeyModifiers::NONE
                        };
                        effect = key(&mut app, KeyEvent::new(k.0, modifiers));
                    }
                    effect.is_some() || state_of(&app) != before
                });
                assert!(did, "{:?} ({seq:?}) did nothing", entry.act);
            }
        }
    }

    #[test]
    fn q_closes_the_layer_in_front_and_quits_only_from_the_bare_board() {
        let mut app = app();
        press(&mut app, KeyCode::Char('?'));
        assert_eq!(press(&mut app, KeyCode::Char('q')), None);
        assert!(!app.keys, "q closes the key table");
        press(&mut app, KeyCode::Char('/'));
        assert_eq!(press(&mut app, KeyCode::Char('q')), None);
        assert_eq!(app.filter.value(), "q", "q is text in a prompt");
        press(&mut app, KeyCode::Esc);
        typed(&mut app, ":q");
        assert_eq!(
            press(&mut app, KeyCode::Enter),
            Some(Effect::Quit),
            ":q quits"
        );
        assert_eq!(press(&mut app, KeyCode::Char('q')), Some(Effect::Quit));
    }

    /// A key that is not bound does nothing and says nothing.
    #[test]
    fn a_key_no_longer_bound_does_nothing() {
        let mut app = app();
        app.selected = Some(Spot::Row("local/claude".into()));
        for code in [
            KeyCode::Char('s'),
            KeyCode::Char('S'),
            KeyCode::Char('r'),
            KeyCode::Char('Y'),
        ] {
            assert!(press(&mut app, code).is_none(), "{code:?}");
            assert_eq!(app.toast(), None, "{code:?}");
        }
        for c in ['s', 'k'] {
            assert!(key(&mut app, ctrl(c)).is_none());
            assert_eq!(app.toast(), None, "ctrl-{c}");
        }
        assert_eq!(app.sort, None);
        assert!(matches!(
            press(&mut app, KeyCode::Char('R')),
            Some(Effect::Reconnect)
        ));
        assert_eq!(app.toast(), None, "R reconnects without a note");
    }

    #[test]
    fn m_sends_seen_for_the_selected_key() {
        let mut app = app();
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(
            press(&mut app, KeyCode::Char('m')),
            Some(Effect::Seen {
                key: "local/claude".into(),
                label: "api › claude".into(),
                state: "done".into(),
            })
        );
        assert!(matches!(
            press(&mut app, KeyCode::Enter),
            Some(Effect::Jump(row)) if row.key == "local/claude"
        ));
    }

    #[test]
    fn a_new_row_in_needs_you_unfolds_it() {
        let mut app = app();
        typed(&mut app, "za");
        assert!(app.folded.contains(&Bucket::Status(Group::NeedsYou)));
        app.set_rows(rows(), hosts());
        assert!(
            app.folded.contains(&Bucket::Status(Group::NeedsYou)),
            "same rows: stays folded"
        );
        let mut more = rows();
        more.insert(0, row("mini/seat-x", "blocked", "needs_you", false));
        app.set_rows(more, hosts());
        assert!(
            !app.folded.contains(&Bucket::Status(Group::NeedsYou)),
            "a new blocked row opens it"
        );
    }
}
