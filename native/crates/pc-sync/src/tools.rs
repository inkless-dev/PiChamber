//! Tool part reducer: port of `reduceTool` in `reducers/streamReducers.ts`.

use pc_protocol::payloads::ToolUpdatePayload;

use crate::model::{Ms, Part, PartBody, ToolCall, to_client_timestamp};
use crate::reducer::{resolve_assistant, set_message_streaming, settle_thinking};
use crate::transcript::Transcript;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolPhase {
    Start,
    Update,
    End,
}

fn find_tool_part(t: &Transcript, part_id: &str, call_id: &str) -> Option<(usize, usize)> {
    let by_id = t
        .messages
        .iter()
        .enumerate()
        .find_map(|(mi, m)| m.part_position(part_id).map(|pi| (mi, pi)));
    by_id.or_else(|| {
        t.messages.iter().enumerate().find_map(|(mi, m)| {
            m.parts
                .iter()
                .position(|p| p.tool().is_some_and(|tool| tool.tool_call_id == call_id))
                .map(|pi| (mi, pi))
        })
    })
}

/// `reduceTool`: tool updates are cumulative snapshots; the newest wins and
/// fields it omits keep their previous values.
pub(crate) fn reduce_tool(
    t: &mut Transcript,
    phase: ToolPhase,
    p: &ToolUpdatePayload,
    now: Ms,
) -> bool {
    let raw = t
        .tools_by_call_id
        .get(&p.tool_call_id)
        .cloned()
        .unwrap_or_else(|| p.message_id.clone());
    let Some(position) = resolve_assistant(t, &raw) else {
        return false;
    };
    settle_thinking(t, position);
    let started_at = to_client_timestamp(p.started_at, p.server_now, now);
    let ended_at = to_client_timestamp(p.ended_at, p.server_now, now);
    let canonical = t.messages[position].id.clone();
    if phase != ToolPhase::End {
        set_message_streaming(t, position, true);
        t.add_streaming(&canonical);
    }
    let Some((mi, pi)) = find_tool_part(t, &p.part_id, &p.tool_call_id) else {
        if phase != ToolPhase::Start {
            return false;
        }
        let message = &mut t.messages[position];
        message.parts.push(Part {
            id: p.part_id.clone(),
            aliases: Vec::new(),
            index: message.parts.len() as u32,
            streaming: false,
            body: PartBody::Tool(Box::new(ToolCall {
                tool_call_id: p.tool_call_id.clone(),
                name: p.name.clone(),
                input: p.input.clone(),
                output: None,
                render: p.render.clone(),
                error: None,
                metadata: None,
                is_error: None,
                state: p.state.clone(),
                started_at,
                ended_at: None,
            })),
        });
        t.tools_by_call_id.insert(p.tool_call_id.clone(), canonical);
        t.mark_structure(position);
        return true;
    };
    let part = &mut t.messages[mi].parts[pi];
    let PartBody::Tool(tool) = &mut part.body else {
        return false;
    };
    tool.tool_call_id.clone_from(&p.tool_call_id);
    tool.name.clone_from(&p.name);
    merge(&mut tool.input, &p.input);
    merge(&mut tool.output, &p.output);
    merge(&mut tool.error, &p.error);
    merge(&mut tool.metadata, &p.metadata);
    merge(&mut tool.is_error, &p.is_error);
    if let Some(render) = &p.render {
        let previous = tool.render.get_or_insert_with(Default::default);
        merge(&mut previous.call, &render.call);
        merge(&mut previous.result, &render.result);
        merge(&mut previous.result_expanded, &render.result_expanded);
    }
    tool.state = p.state.clone();
    merge(&mut tool.started_at, &started_at);
    merge(&mut tool.ended_at, &ended_at);
    if phase == ToolPhase::End {
        part.streaming = false;
    }
    t.mark_structure(mi);
    true
}

fn merge<T: Clone>(slot: &mut Option<T>, value: &Option<T>) {
    if value.is_some() {
        slot.clone_from(value);
    }
}
