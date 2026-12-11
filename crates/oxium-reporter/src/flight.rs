use std::collections::VecDeque;

use oxium_protocol::{AtomicAction, NONE_IDX, RectI16, UiArenaSnapshot};
use serde::{Deserialize, Serialize};

/// One frame inside the zero-disk-I/O in-RAM screen-recording ring buffer.
#[derive(Clone, Debug)]
pub struct RingFrame {
    pub captured_mono_ms: u64,
    pub label: String,
    pub png_bytes: Vec<u8>,
}

/// Traced execution span for a single atomic UI action.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActionStepTrace {
    pub step_index: usize,
    pub started_mono_ms: u64,
    pub duration_ms: u64,
    pub selector_expr: String,
    pub action: AtomicAction,
    pub ok: bool,
    pub settled_frames: u8,
    pub matched_bounds: Option<RectI16>,
    pub error_diagnostic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_screenshot_b64: Option<String>,
}

/// Bounded in-RAM flight recorder maintained per active test.
/// Discarded in `O(1)` with zero disk writes if the test passes and policy is `on-failure`.
pub struct FlightRecorder {
    ring_window_ms: u64,
    max_frames: usize,
    frames: VecDeque<RingFrame>,
    pub test_name: String,
    pub test_started_mono_ms: u64,
    pub steps: Vec<ActionStepTrace>,
}

impl FlightRecorder {
    pub fn new(
        test_name: impl Into<String>,
        started_mono_ms: u64,
        ring_buffer_secs: u64,
        max_frames: usize,
    ) -> Self {
        Self {
            ring_window_ms: ring_buffer_secs.saturating_mul(1_000).max(1_000),
            max_frames: max_frames.max(8),
            frames: VecDeque::with_capacity(max_frames.min(128)),
            test_name: test_name.into(),
            test_started_mono_ms: started_mono_ms,
            steps: Vec::new(),
        }
    }

    pub fn push_frame(&mut self, mono_ms: u64, label: impl Into<String>, png_bytes: Vec<u8>) {
        let cutoff = mono_ms.saturating_sub(self.ring_window_ms);
        while let Some(front) = self.frames.front() {
            if front.captured_mono_ms < cutoff || self.frames.len() >= self.max_frames {
                self.frames.pop_front();
            } else {
                break;
            }
        }
        self.frames.push_back(RingFrame {
            captured_mono_ms: mono_ms,
            label: label.into(),
            png_bytes,
        });
    }

    pub fn push_step(&mut self, step: ActionStepTrace) {
        self.steps.push(step);
    }

    pub fn frames(&self) -> &VecDeque<RingFrame> {
        &self.frames
    }
}

/// Formats a `UiArenaSnapshot` into a human-readable ASCII tree dump for fast CI failure triage.
pub fn format_arena_hierarchy_tree(arena: &UiArenaSnapshot) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Oxium UI Arena Dump | screen={}x{} | active_package={:?} | nodes={}\n",
        arena.screen_width,
        arena.screen_height,
        arena.active_package().unwrap_or("<unknown>"),
        arena.nodes.len()
    ));
    out.push_str("--------------------------------------------------------------------------------\n");

    fn walk(arena: &UiArenaSnapshot, idx: usize, depth: usize, out: &mut String, visited: &mut usize) {
        if *visited > arena.nodes.len() || idx >= arena.nodes.len() {
            return;
        }
        *visited += 1;
        let node = &arena.nodes[idx];
        let indent = "  ".repeat(depth.min(24));
        let b = node.bounds;
        out.push_str(&format!(
            "{indent}[{idx:03}] {:?} ({},{} {}x{}) vis={}",
            node.role_enum(),
            b.x,
            b.y,
            b.w,
            b.h,
            node.is_visible()
        ));
        if let Some(tid) = arena.node_test_id(idx) {
            out.push_str(&format!(" id={tid:?}"));
        }
        if let Some(txt) = arena.node_text(idx) {
            out.push_str(&format!(" text={txt:?}"));
        }
        if let Some(lbl) = arena.node_label(idx) {
            out.push_str(&format!(" label={lbl:?}"));
        }
        if let Some(ph) = arena.node_placeholder(idx) {
            out.push_str(&format!(" placeholder={ph:?}"));
        }
        out.push('\n');

        let mut child = node.first_child_idx;
        while child != NONE_IDX {
            walk(arena, child as usize, depth + 1, out, visited);
            child = arena.nodes[child as usize].next_sibling_idx;
        }
    }

    let mut visited = 0usize;
    for (idx, node) in arena.nodes.iter().enumerate() {
        if node.parent_idx == NONE_IDX {
            walk(arena, idx, 0, &mut out, &mut visited);
        }
    }
    out
}
