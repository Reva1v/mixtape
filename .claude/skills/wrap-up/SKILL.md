---
name: wrap-up
description: End the working day on Mixtape and Mixtape Android without losing anything. Use when the owner stops («заканчивай», «на сегодня всё», «хочу выключать комп», «запиши и запушь») while agents, builds or branches are open.
---

# Wrap up

The owner is waiting to switch the PC off: minutes, not another build. «Побыстрее» → stop agents at once (TaskStop) and commit for
them; «потихоньку» → give each a message to commit and report without new builds.

1. **Agents.** Each commits to its own branch, `wip(…)` when unverified, and says what was tested, what was written and never
   built, what was not started, and the exact next command. That last part is what the next session cannot find out by itself.
2. **Processes.** Stop what this session started, by PID or task id: watchdog jobs, emulator (`adb emu kill`), `room_host`, dev
   servers, headless Chrome. Other sessions build on this PC too: check the command line before stopping anything.
3. **Commit and push** `main` and the work branches of both repositories, and the claude-toolbox if this session changed it. A local
   `[patch]` in `src-tauri/.cargo/config.toml`, its `Cargo.lock` and line endings of `gen/android` stay uncommitted. Partly done
   tasks get a dated note in their line of `tasks.md`.
4. **Handoff**: one file, `~/claude-rescue-<date>/handoff-mixtape.md`, rewritten rather than appended: branches with their
   last commit and state, next steps in order, questions the owner has not answered, temporary folders. Scripts worth keeping go beside
   it, the scratchpad may be cleared. The memory file `rooms-phone-handoff` (or its successor) points there.
5. **Disk**: remove `target/debug` and worktree targets nobody needs next time (skill `clean-cache` for more).

Done when both repositories show no unpushed commits, no process of this session is left, and the owner has read in Russian, in a few
lines: it is safe to switch off, what is ready, what is not, what is waiting for his answer.
