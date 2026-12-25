# 22. serve rolls its log and history while it runs

**Status:** Accepted, 2026-12-25

## Context

`serve.log` was cleared only when a client started serve, and `transitions.jsonl` rolled only at a start. A serve runs for weeks, so both grew past their limits, and the restart after a crash deleted an over-limit log with the crash in it.

## Decision

- **One older file each.** Over its limit a file is renamed to `FILE.1`, replacing the last one, and a new one takes its name. That keeps a crash's last lines on disk and bounds the space at twice the limit, with nothing to number or prune.
- **The same process writes and rolls.** serve rolls the history before an append and checks its log each second. A client rolls the log before it starts serve. Nothing else is needed: no timer, helper or log daemon.
- **A rename, then `dup2`.** serve's stderr is the open file, so a rename alone would keep writing to the old one. serve opens the new file and moves its stderr to it, holding its own stderr lock, since macOS refuses a write that meets `dup2`.
- **A busy lock is skipped.** Two rolls at once would put the new, empty file over the older one, so a roll locks the file. It never waits: serve has one thread for requests, and another program can hold the lock. serve looks again a second later.

## Consequences

- `serve.log.1` is one more file in the state dir, named in [system architecture](../system-architecture.md#files).
- A roll that fails leaves the lines going to the same file, which then stays over its limit until a roll works.
- The log can pass its limit by what is written within a second.

## Supersedes

None.
