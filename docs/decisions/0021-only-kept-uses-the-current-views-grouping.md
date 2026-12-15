# 21. Only-kept uses the current view's grouping

**Status:** Accepted, 2026-12-15

## Context

[20](0020-the-board-can-show-only-the-groups-you-keep.md) kept one set per grouping and, while only-kept was on, showed a row only when its group was kept in every grouping that had kept groups. Keeping a few rigs, then `f+` in the rig view, hid them: an older project keep and the session keeps were and-ed in, and one rig survived. The sets were doing what was written down. What the user did was ask for the rigs kept in the view on screen.

## Decision

- **The current view only.** While only-kept is on, a row shows when its group is kept in the current view's grouping. Sets kept under other groupings stay saved and apply again when that view is current. The top bar names that grouping's count (`only 6 rigs`), not the sum across views.
- **A view with nothing kept of its own.** `f+` there says that nothing is kept in this view, and, when other views hold keeps, where they are (`nothing is kept in this view; 3 sessions are kept in the session view; press + on a group to keep it`). With nothing kept anywhere it says how to keep a group. It does not turn the switch and does not borrow another view's set. Borrowing is the bug: a view you have not kept anything in should show all its rows. The `table` view is the same case, since it has no groups.
- **`--keep` stays and-ed.** Several `--keep` flags name the groupings on purpose, so `ls`, `board` and `pick` still and them for that run, and that run is not saved. `:unkeep` still drops every set.

## Consequences

`board.json` is unchanged. `+`, the `+` on a header, and `:unkeep` are unchanged. Switching view with only-kept on does not turn the switch off.

## Supersedes

The and-across-views sentence of [20](0020-the-board-can-show-only-the-groups-you-keep.md). The rest of 20 stands.
