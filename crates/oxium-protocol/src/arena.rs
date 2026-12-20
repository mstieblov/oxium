use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use xxhash_rust::xxh3::Xxh3;

use crate::frame::ProtocolError;

pub const NONE_IDX: u32 = u32::MAX;
const ARENA_MAGIC: &[u8; 4] = b"OXUI";
const MAX_ARENA_NODES: usize = 65_536;
const MAX_STRING_POOL_STRINGS: usize = 131_072;

pub const ROI_GRID_SIZE: usize = 16;
pub const ROI_LUMA_CELLS: usize = ROI_GRID_SIZE * ROI_GRID_SIZE;

pub mod node_flags {
    pub const VISIBLE: u32 = 1 << 0;
    pub const ENABLED: u32 = 1 << 1;
    pub const CLICKABLE: u32 = 1 << 2;
    pub const SCROLLABLE: u32 = 1 << 3;
    pub const FOCUSED: u32 = 1 << 4;
    pub const CHECKED: u32 = 1 << 5;
    pub const EDITABLE: u32 = 1 << 6;
    pub const MERGED_SEMANTICS: u32 = 1 << 7;
    pub const BUSY_LOADING: u32 = 1 << 8;
    pub const WEB_CONTENT: u32 = 1 << 9;
}

#[repr(u16)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiRole {
    Unknown = 0,
    Window = 1,
    View = 2,
    Button = 3,
    Text = 4,
    TextInput = 5,
    Image = 6,
    ScrollView = 7,
    Switch = 8,
    Checkbox = 9,
    List = 10,
    ListItem = 11,
    Dialog = 12,
    Alert = 13,
    Keyboard = 14,
}

impl UiRole {
    pub fn from_u16(v: u16) -> Self {
        match v {
            1 => Self::Window,
            2 => Self::View,
            3 => Self::Button,
            4 => Self::Text,
            5 => Self::TextInput,
            6 => Self::Image,
            7 => Self::ScrollView,
            8 => Self::Switch,
            9 => Self::Checkbox,
            10 => Self::List,
            11 => Self::ListItem,
            12 => Self::Dialog,
            13 => Self::Alert,
            14 => Self::Keyboard,
            _ => Self::Unknown,
        }
    }
}

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WindowLayer {
    App = 0,
    Modal = 1,
    SystemAlert = 2,
    Keyboard = 3,
}

impl WindowLayer {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Modal,
            2 => Self::SystemAlert,
            3 => Self::Keyboard,
            _ => Self::App,
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RectI16 {
    pub x: i16,
    pub y: i16,
    pub w: i16,
    pub h: i16,
}

const _: () = assert!(core::mem::size_of::<RectI16>() == 8);

impl RectI16 {
    pub const fn new(x: i16, y: i16, w: i16, h: i16) -> Self {
        Self { x, y, w, h }
    }

    pub fn center(&self) -> (i16, i16) {
        (
            self.x.saturating_add(self.w / 2),
            self.y.saturating_add(self.h / 2),
        )
    }

    pub fn contains(&self, px: i16, py: i16) -> bool {
        if self.w <= 0 || self.h <= 0 {
            return false;
        }
        let x2 = i32::from(self.x) + i32::from(self.w);
        let y2 = i32::from(self.y) + i32::from(self.h);
        i32::from(px) >= i32::from(self.x)
            && i32::from(px) < x2
            && i32::from(py) >= i32::from(self.y)
            && i32::from(py) < y2
    }

    pub fn area(&self) -> i32 {
        i32::from(self.w.max(0)) * i32::from(self.h.max(0))
    }
}

/// Exact 48-byte flat UI node record (cache-line dense, zero heap pointers, zero implicit padding).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FlatUiNode {
    pub parent_idx: u32,
    pub first_child_idx: u32,
    pub next_sibling_idx: u32,
    pub flags: u32,
    pub role: u16,
    pub window_layer: u8,
    pub opacity_q8: u8,
    pub bounds: RectI16,
    pub test_id_str: u32,
    pub label_str: u32,
    pub text_str: u32,
    pub placeholder_str: u32,
    pub native_class_str: u32,
}

const _: () = assert!(core::mem::size_of::<FlatUiNode>() == FlatUiNode::WIRE_SIZE);

impl FlatUiNode {
    pub const WIRE_SIZE: usize = 48;

    pub fn is_visible(&self) -> bool {
        (self.flags & node_flags::VISIBLE) != 0 && self.opacity_q8 > 0 && self.bounds.area() > 0
    }

    pub fn is_enabled(&self) -> bool {
        (self.flags & node_flags::ENABLED) != 0
    }

    pub fn is_clickable(&self) -> bool {
        (self.flags & node_flags::CLICKABLE) != 0
    }

    pub fn is_checked(&self) -> bool {
        (self.flags & node_flags::CHECKED) != 0
    }

    pub fn is_focused(&self) -> bool {
        (self.flags & node_flags::FOCUSED) != 0
    }

    pub fn is_busy_loading(&self) -> bool {
        (self.flags & node_flags::BUSY_LOADING) != 0
    }

    pub fn is_web_content(&self) -> bool {
        (self.flags & node_flags::WEB_CONTENT) != 0
    }

    pub fn role_enum(&self) -> UiRole {
        UiRole::from_u16(self.role)
    }

    pub fn layer_enum(&self) -> WindowLayer {
        WindowLayer::from_u8(self.window_layer)
    }

    pub fn to_le_bytes(self) -> [u8; Self::WIRE_SIZE] {
        let mut b = [0u8; Self::WIRE_SIZE];
        b[0..4].copy_from_slice(&self.parent_idx.to_le_bytes());
        b[4..8].copy_from_slice(&self.first_child_idx.to_le_bytes());
        b[8..12].copy_from_slice(&self.next_sibling_idx.to_le_bytes());
        b[12..16].copy_from_slice(&self.flags.to_le_bytes());
        b[16..18].copy_from_slice(&self.role.to_le_bytes());
        b[18] = self.window_layer;
        b[19] = self.opacity_q8;
        b[20..22].copy_from_slice(&self.bounds.x.to_le_bytes());
        b[22..24].copy_from_slice(&self.bounds.y.to_le_bytes());
        b[24..26].copy_from_slice(&self.bounds.w.to_le_bytes());
        b[26..28].copy_from_slice(&self.bounds.h.to_le_bytes());
        b[28..32].copy_from_slice(&self.test_id_str.to_le_bytes());
        b[32..36].copy_from_slice(&self.label_str.to_le_bytes());
        b[36..40].copy_from_slice(&self.text_str.to_le_bytes());
        b[40..44].copy_from_slice(&self.placeholder_str.to_le_bytes());
        b[44..48].copy_from_slice(&self.native_class_str.to_le_bytes());
        b
    }

    pub fn from_le_bytes(b: [u8; Self::WIRE_SIZE]) -> Self {
        Self {
            parent_idx: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            first_child_idx: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            next_sibling_idx: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            flags: u32::from_le_bytes([b[12], b[13], b[14], b[15]]),
            role: u16::from_le_bytes([b[16], b[17]]),
            window_layer: b[18],
            opacity_q8: b[19],
            bounds: RectI16 {
                x: i16::from_le_bytes([b[20], b[21]]),
                y: i16::from_le_bytes([b[22], b[23]]),
                w: i16::from_le_bytes([b[24], b[25]]),
                h: i16::from_le_bytes([b[26], b[27]]),
            },
            test_id_str: u32::from_le_bytes([b[28], b[29], b[30], b[31]]),
            label_str: u32::from_le_bytes([b[32], b[33], b[34], b[35]]),
            text_str: u32::from_le_bytes([b[36], b[37], b[38], b[39]]),
            placeholder_str: u32::from_le_bytes([b[40], b[41], b[42], b[43]]),
            native_class_str: u32::from_le_bytes([b[44], b[45], b[46], b[47]]),
        }
    }
}

/// Deduplicated UTF-8 string pool stored as contiguous bytes + end-offset table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StringPool {
    end_offsets: Vec<u32>,
    bytes: Vec<u8>,
    intern_map: HashMap<String, u32>,
}

impl StringPool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern_opt(&mut self, value: Option<&str>) -> u32 {
        match value {
            None | Some("") => NONE_IDX,
            Some(s) => self.intern(s),
        }
    }

    pub fn intern(&mut self, value: &str) -> u32 {
        if value.is_empty() {
            return NONE_IDX;
        }
        if let Some(&id) = self.intern_map.get(value) {
            return id;
        }
        let id = self.end_offsets.len() as u32;
        self.bytes.extend_from_slice(value.as_bytes());
        self.end_offsets.push(self.bytes.len() as u32);
        self.intern_map.insert(value.to_owned(), id);
        id
    }

    pub fn get(&self, id: u32) -> Option<&str> {
        if id == NONE_IDX {
            return None;
        }
        let idx = id as usize;
        if idx >= self.end_offsets.len() {
            return None;
        }
        let start = if idx == 0 {
            0
        } else {
            self.end_offsets[idx - 1] as usize
        };
        let end = self.end_offsets[idx] as usize;
        std::str::from_utf8(&self.bytes[start..end]).ok()
    }

    pub fn len(&self) -> usize {
        self.end_offsets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.end_offsets.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiArenaSnapshot {
    pub captured_mono_ms: u64,
    pub screen_width: u16,
    pub screen_height: u16,
    pub active_package_str: u32,
    pub nodes: Vec<FlatUiNode>,
    pub strings: StringPool,
}

#[derive(Clone, Debug)]
pub struct NodeBuilder<'a> {
    pub parent_idx: Option<u32>,
    pub role: UiRole,
    pub window_layer: WindowLayer,
    pub flags: u32,
    pub opacity_q8: u8,
    pub bounds: RectI16,
    pub test_id: Option<&'a str>,
    pub label: Option<&'a str>,
    pub text: Option<&'a str>,
    pub placeholder: Option<&'a str>,
    pub native_class: Option<&'a str>,
}

impl<'a> Default for NodeBuilder<'a> {
    fn default() -> Self {
        Self {
            parent_idx: None,
            role: UiRole::View,
            window_layer: WindowLayer::App,
            flags: node_flags::VISIBLE | node_flags::ENABLED,
            opacity_q8: 255,
            bounds: RectI16::new(0, 0, 1080, 2400),
            test_id: None,
            label: None,
            text: None,
            placeholder: None,
            native_class: None,
        }
    }
}

impl UiArenaSnapshot {
    pub fn new(captured_mono_ms: u64, screen_width: u16, screen_height: u16, package: &str) -> Self {
        let mut strings = StringPool::new();
        let active_package_str = strings.intern_opt(Some(package));
        Self {
            captured_mono_ms,
            screen_width,
            screen_height,
            active_package_str,
            nodes: Vec::new(),
            strings,
        }
    }

    pub fn push_node(&mut self, spec: NodeBuilder<'_>) -> u32 {
        let new_idx = self.nodes.len() as u32;
        let parent_idx = spec.parent_idx.unwrap_or(NONE_IDX);
        let node = FlatUiNode {
            parent_idx,
            first_child_idx: NONE_IDX,
            next_sibling_idx: NONE_IDX,
            flags: spec.flags,
            role: spec.role as u16,
            window_layer: spec.window_layer as u8,
            opacity_q8: spec.opacity_q8,
            bounds: spec.bounds,
            test_id_str: self.strings.intern_opt(spec.test_id),
            label_str: self.strings.intern_opt(spec.label),
            text_str: self.strings.intern_opt(spec.text),
            placeholder_str: self.strings.intern_opt(spec.placeholder),
            native_class_str: self.strings.intern_opt(spec.native_class),
        };
        self.nodes.push(node);

        if parent_idx != NONE_IDX {
            let p = parent_idx as usize;
            let first = self.nodes[p].first_child_idx;
            if first == NONE_IDX {
                self.nodes[p].first_child_idx = new_idx;
            } else {
                let mut cur = first as usize;
                while self.nodes[cur].next_sibling_idx != NONE_IDX {
                    cur = self.nodes[cur].next_sibling_idx as usize;
                }
                self.nodes[cur].next_sibling_idx = new_idx;
            }
        }
        new_idx
    }

    pub fn active_package(&self) -> Option<&str> {
        self.strings.get(self.active_package_str)
    }

    pub fn node_test_id(&self, idx: usize) -> Option<&str> {
        self.nodes.get(idx).and_then(|n| self.strings.get(n.test_id_str))
    }

    pub fn node_label(&self, idx: usize) -> Option<&str> {
        self.nodes.get(idx).and_then(|n| self.strings.get(n.label_str))
    }

    pub fn node_text(&self, idx: usize) -> Option<&str> {
        self.nodes.get(idx).and_then(|n| self.strings.get(n.text_str))
    }

    pub fn node_placeholder(&self, idx: usize) -> Option<&str> {
        self.nodes.get(idx).and_then(|n| self.strings.get(n.placeholder_str))
    }

    pub fn is_ancestor(&self, ancestor_idx: usize, mut node_idx: usize) -> bool {
        let mut hops = 0usize;
        while hops <= self.nodes.len() {
            let parent = self.nodes[node_idx].parent_idx;
            if parent == NONE_IDX {
                return false;
            }
            if parent as usize == ancestor_idx {
                return true;
            }
            node_idx = parent as usize;
            hops += 1;
        }
        false
    }

    /// Computes a fast 64-bit XXH3 hash over visible structural layout & geometry for UI settling gates.
    /// Excludes passive `com.android.systemui` status/navigation chrome when app or modal nodes exist.
    pub fn structural_quiescence_hash(&self) -> u64 {
        let has_app_or_modal = self
            .nodes
            .iter()
            .any(|n| n.is_visible() && n.layer_enum() <= WindowLayer::Modal);

        let mut hasher = Xxh3::new();
        hasher.update(&self.screen_width.to_le_bytes());
        hasher.update(&self.screen_height.to_le_bytes());
        for node in &self.nodes {
            if !node.is_visible() {
                continue;
            }
            if has_app_or_modal
                && node.layer_enum() == WindowLayer::SystemAlert
                && !matches!(node.role_enum(), UiRole::Dialog | UiRole::Alert)
                && !node.is_focused()
                && self
                    .strings
                    .get(node.test_id_str)
                    .is_some_and(|s| s.starts_with("com.android.systemui"))
            {
                continue;
            }
            hasher.update(&node.role.to_le_bytes());
            hasher.update(&[node.window_layer, node.opacity_q8]);
            hasher.update(&node.flags.to_le_bytes());
            hasher.update(&node.bounds.x.to_le_bytes());
            hasher.update(&node.bounds.y.to_le_bytes());
            hasher.update(&node.bounds.w.to_le_bytes());
            hasher.update(&node.bounds.h.to_le_bytes());
            if let Some(tid) = self.strings.get(node.test_id_str) {
                hasher.update(tid.as_bytes());
            }
            if let Some(lbl) = self.strings.get(node.label_str) {
                hasher.update(lbl.as_bytes());
            }
            if let Some(txt) = self.strings.get(node.text_str) {
                hasher.update(txt.as_bytes());
            }
        }
        hasher.digest()
    }

    /// Returns `Some(occluder_idx)` if `target_idx`'s center `(cx, cy)` is occluded by a visible
    /// higher-layer node or a same-layer higher-Z active blocker (clickable, `Dialog`/`Alert`, or `BUSY_LOADING`).
    pub fn is_target_occluded(&self, target_idx: usize) -> Option<usize> {
        let target = self.nodes.get(target_idx)?;
        let (cx, cy) = target.bounds.center();
        let target_layer = target.layer_enum();

        let mut same_layer_blocker: Option<usize> = None;
        for (idx, node) in self.nodes.iter().enumerate() {
            if idx == target_idx || !node.is_visible() || !node.bounds.contains(cx, cy) {
                continue;
            }
            let layer = node.layer_enum();
            if layer > target_layer && !self.is_ancestor(idx, target_idx) {
                return Some(idx);
            }
            if layer == target_layer
                && idx > target_idx
                && !self.is_ancestor(target_idx, idx)
                && !self.is_ancestor(idx, target_idx)
            {
                let is_blocker = node.is_clickable()
                    || matches!(node.role_enum(), UiRole::Dialog | UiRole::Alert)
                    || node.is_busy_loading();
                if is_blocker {
                    same_layer_blocker = Some(idx);
                }
            }
        }
        same_layer_blocker
    }

    /// Returns `true` if any visible `BUSY_LOADING` node exists in an `App` or `Modal` window.
    pub fn has_busy_loading_in_active_layers(&self) -> bool {
        self.nodes
            .iter()
            .any(|n| n.is_visible() && n.is_busy_loading() && n.layer_enum() <= WindowLayer::Modal)
    }

    /// Returns `true` if `target_idx` or any of its ancestors is flagged `WEB_CONTENT`.
    pub fn has_web_content_ancestor_or_self(&self, mut node_idx: usize) -> bool {
        let mut hops = 0usize;
        while hops <= self.nodes.len() {
            let Some(node) = self.nodes.get(node_idx) else {
                return false;
            };
            if node.is_web_content() {
                return true;
            }
            let parent = node.parent_idx;
            if parent == NONE_IDX {
                return false;
            }
            node_idx = parent as usize;
            hops += 1;
        }
        false
    }

    /// Resolves a screen coordinate `(x, y)` to the best interactive target node index (for Recorder & occlusion checks).
    pub fn hit_test(&self, x: i16, y: i16) -> Option<usize> {
        let mut best: Option<(WindowLayer, bool, i32, usize)> = None;
        for (idx, node) in self.nodes.iter().enumerate() {
            if !node.is_visible() || !node.bounds.contains(x, y) {
                continue;
            }
            let layer = node.layer_enum();
            let interactive = node.is_clickable()
                || matches!(
                    node.role_enum(),
                    UiRole::Button | UiRole::TextInput | UiRole::Switch | UiRole::Checkbox
                )
                || node.test_id_str != NONE_IDX;
            let area = node.bounds.area();

            let replace = match best {
                None => true,
                Some((b_layer, b_inter, b_area, _)) => {
                    if layer != b_layer {
                        layer > b_layer
                    } else if interactive != b_inter {
                        interactive
                    } else {
                        area <= b_area
                    }
                }
            };
            if replace {
                best = Some((layer, interactive, area, idx));
            }
        }
        best.map(|(_, _, _, idx)| idx)
    }

    /// Encodes the entire UI arena + interned string pool into a contiguous little-endian binary buffer.
    pub fn to_wire_bytes(&self) -> Vec<u8> {
        let node_count = self.nodes.len() as u32;
        let str_count = self.strings.end_offsets.len() as u32;
        let str_byte_len = self.strings.bytes.len() as u32;
        let total = 28
            + (self.nodes.len() * FlatUiNode::WIRE_SIZE)
            + (self.strings.end_offsets.len() * 4)
            + self.strings.bytes.len();
        let mut out = Vec::with_capacity(total);

        out.extend_from_slice(ARENA_MAGIC);
        out.extend_from_slice(&self.captured_mono_ms.to_le_bytes());
        out.extend_from_slice(&self.screen_width.to_le_bytes());
        out.extend_from_slice(&self.screen_height.to_le_bytes());
        out.extend_from_slice(&self.active_package_str.to_le_bytes());
        out.extend_from_slice(&node_count.to_le_bytes());
        out.extend_from_slice(&str_count.to_le_bytes());
        out.extend_from_slice(&str_byte_len.to_le_bytes());

        for node in &self.nodes {
            out.extend_from_slice(&node.to_le_bytes());
        }
        for &end_off in &self.strings.end_offsets {
            out.extend_from_slice(&end_off.to_le_bytes());
        }
        out.extend_from_slice(&self.strings.bytes);
        out
    }

    /// Decodes and strictly validates all node indices and UTF-8 string pool bounds.
    pub fn from_wire_bytes(buf: &[u8]) -> Result<Self, ProtocolError> {
        if buf.len() < 32 {
            return Err(ProtocolError::CorruptArena("header truncated".into()));
        }
        if &buf[0..4] != ARENA_MAGIC {
            return Err(ProtocolError::CorruptArena("bad arena magic".into()));
        }
        let captured_mono_ms = u64::from_le_bytes(buf[4..12].try_into().unwrap());
        let screen_width = u16::from_le_bytes([buf[12], buf[13]]);
        let screen_height = u16::from_le_bytes([buf[14], buf[15]]);
        let active_package_str = u32::from_le_bytes(buf[16..20].try_into().unwrap());
        let node_count = u32::from_le_bytes(buf[20..24].try_into().unwrap()) as usize;
        let str_count = u32::from_le_bytes(buf[24..28].try_into().unwrap()) as usize;
        let str_byte_len = u32::from_le_bytes(buf[28..32].try_into().unwrap()) as usize;

        if node_count > MAX_ARENA_NODES {
            return Err(ProtocolError::CorruptArena(format!(
                "node_count {node_count} exceeds limit"
            )));
        }
        if str_count > MAX_STRING_POOL_STRINGS {
            return Err(ProtocolError::CorruptArena(format!(
                "str_count {str_count} exceeds limit"
            )));
        }

        let nodes_bytes = node_count
            .checked_mul(FlatUiNode::WIRE_SIZE)
            .ok_or_else(|| ProtocolError::CorruptArena("nodes size overflow".into()))?;
        let offsets_bytes = str_count
            .checked_mul(4)
            .ok_or_else(|| ProtocolError::CorruptArena("offsets size overflow".into()))?;
        let expected_total = 32usize
            .checked_add(nodes_bytes)
            .and_then(|v| v.checked_add(offsets_bytes))
            .and_then(|v| v.checked_add(str_byte_len))
            .ok_or_else(|| ProtocolError::CorruptArena("total size overflow".into()))?;

        if buf.len() != expected_total {
            return Err(ProtocolError::CorruptArena(format!(
                "byte length mismatch: expected {expected_total}, got {}",
                buf.len()
            )));
        }

        let mut cursor = 32usize;
        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            let mut raw = [0u8; FlatUiNode::WIRE_SIZE];
            raw.copy_from_slice(&buf[cursor..cursor + FlatUiNode::WIRE_SIZE]);
            nodes.push(FlatUiNode::from_le_bytes(raw));
            cursor += FlatUiNode::WIRE_SIZE;
        }

        let mut end_offsets = Vec::with_capacity(str_count);
        let mut prev_end = 0u32;
        for _ in 0..str_count {
            let end_off = u32::from_le_bytes(buf[cursor..cursor + 4].try_into().unwrap());
            if end_off < prev_end || (end_off as usize) > str_byte_len {
                return Err(ProtocolError::CorruptArena(
                    "non-monotonic or out-of-bounds string offset".into(),
                ));
            }
            end_offsets.push(end_off);
            prev_end = end_off;
            cursor += 4;
        }

        let str_bytes = buf[cursor..cursor + str_byte_len].to_vec();
        let _ = std::str::from_utf8(&str_bytes)
            .map_err(|_| ProtocolError::CorruptArena("invalid UTF-8 in string pool".into()))?;

        let mut intern_map = HashMap::with_capacity(str_count);
        let mut start = 0usize;
        for (i, &end_u32) in end_offsets.iter().enumerate() {
            let end = end_u32 as usize;
            let s = std::str::from_utf8(&str_bytes[start..end]).unwrap();
            intern_map.insert(s.to_owned(), i as u32);
            start = end;
        }

        let check_idx = |idx: u32, field: &str| -> Result<(), ProtocolError> {
            if idx != NONE_IDX && (idx as usize) >= node_count {
                return Err(ProtocolError::CorruptArena(format!(
                    "{field} index {idx} >= node_count {node_count}"
                )));
            }
            Ok(())
        };
        let check_str = |sid: u32, field: &str| -> Result<(), ProtocolError> {
            if sid != NONE_IDX && (sid as usize) >= str_count {
                return Err(ProtocolError::CorruptArena(format!(
                    "{field} string id {sid} >= str_count {str_count}"
                )));
            }
            Ok(())
        };

        check_str(active_package_str, "active_package_str")?;
        for node in &nodes {
            check_idx(node.parent_idx, "parent_idx")?;
            check_idx(node.first_child_idx, "first_child_idx")?;
            check_idx(node.next_sibling_idx, "next_sibling_idx")?;
            check_str(node.test_id_str, "test_id_str")?;
            check_str(node.label_str, "label_str")?;
            check_str(node.text_str, "text_str")?;
            check_str(node.placeholder_str, "placeholder_str")?;
            check_str(node.native_class_str, "native_class_str")?;
        }

        Ok(Self {
            captured_mono_ms,
            screen_width,
            screen_height,
            active_package_str,
            nodes,
            strings: StringPool {
                end_offsets,
                bytes: str_bytes,
                intern_map,
            },
        })
    }
}

/// Computes the clamped screen-space Region-of-Interest (ROI) for Tier 2 `16x16` luma sampling.
/// Expands element targets by `24px` (`48px` inside `WEB_CONTENT`); returns `[0, 0.08*H .. W, 0.92*H]`
/// when `target` is `None`.
pub fn compute_roi_bounds(
    target: Option<RectI16>,
    screen_w: u16,
    screen_h: u16,
    is_web_content: bool,
) -> Option<RectI16> {
    if screen_w == 0 || screen_h == 0 {
        return None;
    }
    let sw = i32::from(screen_w);
    let sh = i32::from(screen_h);

    let (x0, y0, x1, y1) = match target {
        Some(rect) => {
            let margin = if is_web_content { 48i32 } else { 24i32 };
            let rx0 = i32::from(rect.x).saturating_sub(margin);
            let ry0 = i32::from(rect.y).saturating_sub(margin);
            let rx1 = i32::from(rect.x)
                .saturating_add(i32::from(rect.w.max(0)))
                .saturating_add(margin);
            let ry1 = i32::from(rect.y)
                .saturating_add(i32::from(rect.h.max(0)))
                .saturating_add(margin);
            (rx0, ry0, rx1, ry1)
        }
        None => {
            let top = (sh * 8) / 100;
            let bottom = (sh * 92) / 100;
            (0, top, sw, bottom)
        }
    };

    let cx0 = x0.clamp(0, sw);
    let cy0 = y0.clamp(0, sh);
    let cx1 = x1.clamp(0, sw);
    let cy1 = y1.clamp(0, sh);
    let w = cx1 - cx0;
    let h = cy1 - cy0;
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(RectI16::new(
        cx0.min(i32::from(i16::MAX)) as i16,
        cy0.min(i32::from(i16::MAX)) as i16,
        w.min(i32::from(i16::MAX)) as i16,
        h.min(i32::from(i16::MAX)) as i16,
    ))
}

/// Evaluates whether two `16x16` quantized luma samples (`u8[256]`) are visually settled.
/// Requires `>= 252 / 256` cells with `|prev[i] - curr[i]| <= 6`; non-`TextInput` ROIs also reject
/// any cell with delta `> 32`.
pub fn is_roi_luma_settled(
    prev: &[u8; ROI_LUMA_CELLS],
    curr: &[u8; ROI_LUMA_CELLS],
    is_text_input: bool,
) -> bool {
    let mut stable_cells = 0usize;
    for i in 0..ROI_LUMA_CELLS {
        let diff = prev[i].abs_diff(curr[i]);
        if diff <= 6 {
            stable_cells += 1;
        } else if !is_text_input && diff > 32 {
            return false;
        }
    }
    stable_cells >= 252
}
