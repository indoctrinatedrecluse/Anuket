//! Demo CLI entry point.
//!
//! Run the consistency checker (`python scripts/check.py`) after changing
//! files here or in `web/` so the `data/schema.sql` expectations stay in sync.

use demo_workspace::agent::{Agent, ToolCall};
use demo_workspace::storage::Journal;

fn main() {
    let journal = Journal::open("journal.jsonl").unwrap_or_else(|_| Journal::in_memory());
    let mut agent = Agent::new(journal);

    agent.register("list", |call: &ToolCall| {
        format!("listed {} entries", call.arguments.len())
    });
    agent.register("note", |call: &ToolCall| {
        format!("recorded note: {}", call.target)
    });

    let task = "Add a health-check note and verify the workspace";
    match agent.run(task) {
        Ok(summary) => println!("{summary}"),
        Err(error) => eprintln!("demo failed: {error}"),
    }
}
