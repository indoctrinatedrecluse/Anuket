# Demo Workspace Notes

The demo exists to give Anuket a small, realistic workspace with several
languages and cross-file references.

## Flows

1. `src/main.rs` opens the `storage` journal and registers two tools on the
   `agent`, then runs one task.
2. `src/agent.rs` plans tool calls, skips workspace-mutating calls until
   approval is granted, and records every outcome.
3. `src/storage.rs` appends `kind | detail` records and can export them as
   Markdown.
4. `web/app.ts` renders the same records in a browser viewer styled by
   `web/styles.css`.
5. `data/schema.sql` stores the journal in SQL with a `journal_view` used by
   the viewer.
6. `scripts/check.py` verifies the files, the SQL columns and the viewer
   functions are all present.

## Extension ideas

- Add a `git diff` tool that captures diffs for the Task Review surface.
- Record approval decisions before running gated commands.
- Persist multiple tasks and let Agent Zeta show the queue.
