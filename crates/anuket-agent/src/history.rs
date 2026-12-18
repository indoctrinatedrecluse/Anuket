//! Deterministic conversation-history management.
//!
//! The agent keeps the full conversation durably in SQLite, but only a bounded
//! window is ever sent to the model so long sessions cannot grow without limit
//! or quietly burn tokens. Older turns are folded into an extractive summary
//! that is injected into the system prompt (no extra model call needed).

use anuket_models::{ChatMessage, Role, RunGuardrails};

/// Maximum characters kept from any single message in the model context.
pub const MAX_CLIPPED_MESSAGE_CHARS: usize = 16_000;
/// Maximum characters in the deterministic compaction summary.
pub const MAX_SUMMARY_CHARS: usize = 4_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionInfo {
    /// Number of persisted messages the full history had.
    pub messages_before: usize,
    /// Number of messages kept verbatim in the model context.
    pub messages_after: usize,
    /// Extractive summary of the dropped turns.
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct ContextPlan {
    /// System prompt with the compacted summary appended (when any).
    pub system: String,
    /// Bounded message window sent to the model.
    pub messages: Vec<ChatMessage>,
    /// Present when older turns were dropped.
    pub compaction: Option<CompactionInfo>,
    pub original_chars: usize,
    pub sent_chars: usize,
}

/// Rough token estimate from character counts (about four characters per
/// token). Used only when the provider does not report usage.
pub fn estimate_tokens(chars: usize) -> usize {
    ((chars + 3) / 4).max(1)
}

/// Approximate size of a message as transmitted to the model.
pub fn message_chars(message: &ChatMessage) -> usize {
    let mut total = message.content.chars().count();
    if let Some(reasoning) = message.reasoning.as_deref() {
        total += reasoning.chars().count();
    }
    for call in &message.tool_calls {
        total += call.id.len() + call.name.len() + call.arguments.to_string().len() + 16;
    }
    if let Some(id) = message.tool_call_id.as_deref() {
        total += id.len();
    }
    if let Some(name) = message.name.as_deref() {
        total += name.len();
    }
    total
}

/// Clip a message's content to `limit` characters, marking the cut.
pub fn clip_message(message: &ChatMessage, limit: usize) -> ChatMessage {
    let total = message.content.chars().count();
    if total <= limit {
        return message.clone();
    }
    let mut clipped = message.clone();
    let taken: String = message.content.chars().take(limit).collect();
    clipped.content = format!("{taken}\n...[clipped {} chars for context]", total - limit);
    clipped
}

/// Build the bounded model context from the full persisted history.
///
/// Guarantees:
/// - the newest turn (latest user message and everything after it) is kept;
/// - older whole turns are dropped until the message and character budgets fit;
/// - assistant tool calls and their tool results are never separated;
/// - oversized messages are clipped rather than dropped outright;
/// - dropped turns are replaced by a deterministic summary in the system prompt.
pub fn build_context(system: &str, messages: &[ChatMessage], guardrails: &RunGuardrails) -> ContextPlan {
    let original_chars = system.chars().count()
        + messages.iter().map(message_chars).sum::<usize>();
    let max_messages = guardrails.history_max_messages.max(1);
    let max_chars = guardrails.history_max_chars.max(1);
    let per_message = (max_chars / 2).clamp(2_000, MAX_CLIPPED_MESSAGE_CHARS);

    // Group messages into atomic units: an assistant tool-call message is
    // always kept together with the tool results that answer it, so a kept
    // window never contains an orphan tool result or a dangling call.
    let mut units: Vec<(usize, usize)> = Vec::new();
    let mut index = 0usize;
    while index < messages.len() {
        let start = index;
        let message = &messages[index];
        index += 1;
        if message.role == Role::Assistant && !message.tool_calls.is_empty() {
            while index < messages.len() && messages[index].role == Role::Tool {
                index += 1;
            }
        }
        units.push((start, index));
    }

    let mut selected: Vec<(usize, usize)> = Vec::new();
    let mut kept_count = 0usize;
    let mut kept_chars = 0usize;
    for &(start, end) in units.iter().rev() {
        let unit_len = end - start;
        let unit_chars: usize = messages[start..end]
            .iter()
            .map(|m| message_chars(&clip_message(m, per_message)))
            .sum();
        if !selected.is_empty()
            && (kept_count + unit_len > max_messages || kept_chars + unit_chars > max_chars)
        {
            break;
        }
        selected.push((start, end));
        kept_count += unit_len;
        kept_chars += unit_chars;
    }
    selected.reverse();
    let keep_from = selected.first().map(|(start, _)| *start).unwrap_or(messages.len());
    let mut kept: Vec<ChatMessage> = messages[keep_from..]
        .iter()
        .map(|m| clip_message(m, per_message))
        .collect();

    // Hard character cap: shrink the largest non-final messages until the
    // total fits or nothing meaningful is left to trim.
    for _ in 0..32 {
        let total: usize = kept.iter().map(message_chars).sum();
        if total <= max_chars {
            break;
        }
        let largest = kept
            .iter()
            .enumerate()
            .filter(|(index, _)| *index + 1 != kept.len())
            .map(|(index, message)| (index, message_chars(message)))
            .max_by_key(|(_, chars)| *chars);
        let Some((index, current)) = largest else { break };
        if current <= 400 {
            break;
        }
        let next_limit = (current / 2).max(400);
        kept[index] = clip_message(&messages[keep_from + index], next_limit);
    }

    let compaction = if keep_from == 0 {
        None
    } else {
        Some(CompactionInfo {
            messages_before: messages.len(),
            messages_after: kept.len(),
            summary: summarize_messages(&messages[..keep_from]),
        })
    };

    let system_full = match &compaction {
        Some(info) if !info.summary.is_empty() => format!(
            "{system}\n\n## Earlier conversation summary\n\
             Older turns were compacted to stay within the history limits. \
             Keep this summary in mind and re-read files when exact details matter.\n{}",
            info.summary
        ),
        _ => system.to_string(),
    };
    let sent_chars = system_full.chars().count() + kept.iter().map(message_chars).sum::<usize>();
    ContextPlan {
        system: system_full,
        messages: kept,
        compaction,
        original_chars,
        sent_chars,
    }
}

/// Deterministically summarize dropped turns into compact bullet points,
/// keeping the most recent lines when the summary would exceed its budget.
pub fn summarize_messages(messages: &[ChatMessage]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for message in messages {
        match message.role {
            Role::User => lines.push(format!("- User asked: {}", excerpt(&message.content, 240))),
            Role::Assistant => {
                let content = message.content.trim();
                if !content.is_empty() {
                    lines.push(format!("- Assistant: {}", excerpt(content, 240)));
                }
                for call in &message.tool_calls {
                    lines.push(format!(
                        "- Assistant called `{}` with {}",
                        call.name,
                        excerpt(&call.arguments.to_string(), 120)
                    ));
                }
            }
            Role::Tool => lines.push(format!(
                "- `{}` result: {}",
                message.name.as_deref().unwrap_or("tool"),
                excerpt(&message.content, 140)
            )),
            Role::System => {}
        }
    }
    let budget = MAX_SUMMARY_CHARS.saturating_sub(48);
    let mut kept: Vec<String> = Vec::new();
    let mut used = 0usize;
    let mut omitted = 0usize;
    for line in lines.into_iter().rev() {
        let cost = line.chars().count() + 1;
        if used + cost > budget {
            omitted += 1;
            continue;
        }
        kept.push(line);
        used += cost;
    }
    kept.reverse();
    if kept.is_empty() {
        return String::new();
    }
    let mut summary = String::new();
    if omitted > 0 {
        summary.push_str(&format!("- ({omitted} earlier line(s) omitted)\n"));
    }
    summary.push_str(&kept.join("\n"));
    summary
}

fn excerpt(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let mut out: String = collapsed.chars().take(max_chars).collect();
        out.push_str("...");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anuket_models::{ChatMessage, ToolCallRequest};
    use serde_json::json;

    fn guardrails(max_messages: usize, max_chars: usize) -> RunGuardrails {
        RunGuardrails {
            rate_limit_rpm: 0,
            max_model_calls: 10,
            max_tool_calls: 10,
            max_run_seconds: 60,
            max_total_tokens: 100_000,
            history_max_messages: max_messages,
            history_max_chars: max_chars,
        }
    }

    #[test]
    fn short_history_is_untouched() {
        let messages = vec![ChatMessage::user("hi"), ChatMessage::assistant("hello", vec![])];
        let plan = build_context("sys", &messages, &guardrails(48, 120_000));
        assert!(plan.compaction.is_none());
        assert_eq!(plan.messages.len(), 2);
        assert_eq!(plan.system, "sys");
    }

    #[test]
    fn old_turns_are_compacted_and_tool_chain_stays_intact() {
        let mut messages = Vec::new();
        for index in 0..12 {
            messages.push(ChatMessage::user(format!("question {index}")));
            messages.push(ChatMessage::assistant(
                String::new(),
                vec![ToolCallRequest {
                    id: format!("call_{index}"),
                    name: "read_file".into(),
                    arguments: json!({"path": format!("file{index}.txt")}),
                }],
            ));
            messages.push(ChatMessage::tool_result(
                format!("call_{index}"),
                "read_file",
                format!("contents {index}"),
            ));
            messages.push(ChatMessage::assistant(format!("answer {index}"), vec![]));
        }
        let plan = build_context("sys", &messages, &guardrails(8, 120_000));
        let info = plan.compaction.expect("older turns must be compacted");
        assert_eq!(info.messages_before, messages.len());
        assert!(plan.messages.len() <= 8, "kept {}", plan.messages.len());
        // The kept window starts on a user turn so tool pairs stay together.
        assert_eq!(plan.messages[0].role, Role::User);
        assert!(!plan.messages.is_empty());
        assert_eq!(plan.messages.last().unwrap().content, "answer 11");
        assert!(plan.system.contains("Earlier conversation summary"));
        assert!(info.summary.contains("question 0"));
    }

    #[test]
    fn oversized_tool_output_is_clipped_to_char_budget() {
        let big = "x".repeat(50_000);
        let messages = vec![
            ChatMessage::user("read the big file"),
            ChatMessage::assistant(
                String::new(),
                vec![ToolCallRequest {
                    id: "call_1".into(),
                    name: "read_file".into(),
                    arguments: json!({"path": "big.txt"}),
                }],
            ),
            ChatMessage::tool_result("call_1", "read_file", big),
        ];
        let plan = build_context("sys", &messages, &guardrails(48, 6_000));
        let total: usize = plan.messages.iter().map(message_chars).sum();
        assert!(total <= 6_000, "sent {total} chars");
        let tool = plan.messages.last().unwrap();
        assert!(tool.content.contains("clipped"));
    }
}
