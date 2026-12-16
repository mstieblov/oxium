use serde::{Deserialize, Serialize};

use crate::arena::{UiArenaSnapshot, UiRole};

/// Cross-platform UI element selector normalized across Android (Views/Compose) & iOS (UIKit/SwiftUI) & React Native.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Selector {
    TestId(String),
    Text(String),
    TextContains(String),
    Label(String),
    Placeholder(String),
    Role(UiRole),
    All(Vec<Selector>),
    Within {
        ancestor: Box<Selector>,
        target: Box<Selector>,
    },
}

impl Selector {
    pub fn test_id(id: impl Into<String>) -> Self {
        Self::TestId(id.into())
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    pub fn text_contains(sub: impl Into<String>) -> Self {
        Self::TextContains(sub.into())
    }

    pub fn label(label: impl Into<String>) -> Self {
        Self::Label(label.into())
    }

    pub fn placeholder(ph: impl Into<String>) -> Self {
        Self::Placeholder(ph.into())
    }

    pub fn role(role: UiRole) -> Self {
        Self::Role(role)
    }

    pub fn and(self, other: Selector) -> Self {
        match self {
            Self::All(mut list) => {
                list.push(other);
                Self::All(list)
            }
            first => Self::All(vec![first, other]),
        }
    }

    /// Evaluates the selector against a `UiArenaSnapshot`, returning all matching visible node indices.
    pub fn resolve(&self, arena: &UiArenaSnapshot) -> Vec<usize> {
        match self {
            Self::Within { ancestor, target } => {
                let ancestors = ancestor.resolve(arena);
                if ancestors.is_empty() {
                    return Vec::new();
                }
                target
                    .resolve(arena)
                    .into_iter()
                    .filter(|&idx| ancestors.iter().any(|&anc| arena.is_ancestor(anc, idx)))
                    .collect()
            }
            _ => (0..arena.nodes.len())
                .filter(|&idx| arena.nodes[idx].is_visible() && self.matches_node(arena, idx))
                .collect(),
        }
    }

    fn matches_node(&self, arena: &UiArenaSnapshot, idx: usize) -> bool {
        let node = &arena.nodes[idx];
        match self {
            Self::TestId(expected) => arena
                .node_test_id(idx)
                .is_some_and(|tid| tid == expected || tid.ends_with(&format!(":id/{expected}"))),
            Self::Text(expected) => arena.node_text(idx).is_some_and(|t| t == expected),
            Self::TextContains(sub) => arena.node_text(idx).is_some_and(|t| t.contains(sub)),
            Self::Label(expected) => arena.node_label(idx).is_some_and(|l| l == expected),
            Self::Placeholder(expected) => {
                arena.node_placeholder(idx).is_some_and(|p| p == expected)
            }
            Self::Role(expected) => node.role_enum() == *expected,
            Self::All(preds) => preds.iter().all(|p| p.matches_node(arena, idx)),
            Self::Within { ancestor, target } => {
                target.matches_node(arena, idx)
                    && ancestor
                        .resolve(arena)
                        .into_iter()
                        .any(|anc| arena.is_ancestor(anc, idx))
            }
        }
    }

    /// Renders this selector as idiomatic Python Oxium DSL code (`app.id("...")`, `app.text("...")`, etc.).
    pub fn to_python_expr(&self, receiver: &str) -> String {
        match self {
            Self::TestId(id) => format!("{receiver}.id({id:?})"),
            Self::Text(t) => format!("{receiver}.text({t:?})"),
            Self::TextContains(t) => format!("{receiver}.text_contains({t:?})"),
            Self::Label(l) => format!("{receiver}.label({l:?})"),
            Self::Placeholder(p) => format!("{receiver}.placeholder({p:?})"),
            Self::Role(r) => format!("{receiver}.role({:?})", role_snake_name(*r)),
            Self::All(items) if items.len() == 2 => {
                if let (Self::Role(r), Self::Text(t)) = (&items[0], &items[1]) {
                    return format!("{receiver}.role({:?}, text={t:?})", role_snake_name(*r));
                }
                items[0].to_python_expr(receiver)
            }
            _ => format!("{receiver}.id(\"unknown\")"),
        }
    }

    /// Renders this selector as idiomatic TypeScript Oxium DSL code (`app.id("...")`, `app.role("button", { text: "..." })`).
    pub fn to_ts_expr(&self, receiver: &str) -> String {
        match self {
            Self::TestId(id) => format!("{receiver}.id({id:?})"),
            Self::Text(t) => format!("{receiver}.text({t:?})"),
            Self::TextContains(t) => format!("{receiver}.textContains({t:?})"),
            Self::Label(l) => format!("{receiver}.label({l:?})"),
            Self::Placeholder(p) => format!("{receiver}.placeholder({p:?})"),
            Self::Role(r) => format!("{receiver}.role({:?})", role_snake_name(*r)),
            Self::All(items) if items.len() == 2 => {
                if let (Self::Role(r), Self::Text(t)) = (&items[0], &items[1]) {
                    return format!(
                        "{receiver}.role({:?}, {{ text: {t:?} }})",
                        role_snake_name(*r)
                    );
                }
                items[0].to_ts_expr(receiver)
            }
            _ => format!("{receiver}.id(\"unknown\")"),
        }
    }
}

fn role_snake_name(r: UiRole) -> &'static str {
    match r {
        UiRole::Unknown => "unknown",
        UiRole::Window => "window",
        UiRole::View => "view",
        UiRole::Button => "button",
        UiRole::Text => "text",
        UiRole::TextInput => "text_input",
        UiRole::Image => "image",
        UiRole::ScrollView => "scroll_view",
        UiRole::Switch => "switch",
        UiRole::Checkbox => "checkbox",
        UiRole::List => "list",
        UiRole::ListItem => "list_item",
        UiRole::Dialog => "dialog",
        UiRole::Alert => "alert",
        UiRole::Keyboard => "keyboard",
    }
}

/// Synthesizes the highest-confidence resilient `Selector` for a hit-tested node during recording.
/// Prefers candidates that resolve uniquely (`resolve(arena).len() == 1`) so duplicate component-library
/// IDs (such as React Native Elements `RNE__Input__text-input`) fall back to unique `label` / `text` / `placeholder`.
pub fn synthesize_resilient_selector(arena: &UiArenaSnapshot, idx: usize) -> Selector {
    let mut candidates = Vec::with_capacity(5);
    if let Some(tid) = arena.node_test_id(idx) {
        let short_id = tid.rsplit_once(":id/").map_or(tid, |(_, suffix)| suffix);
        candidates.push(Selector::test_id(short_id));
    }
    if let Some(label) = arena.node_label(idx) {
        candidates.push(Selector::label(label));
    }
    let role = arena.nodes[idx].role_enum();
    if let Some(text) = arena.node_text(idx) {
        if role != UiRole::Unknown && role != UiRole::View {
            candidates.push(Selector::All(vec![Selector::Role(role), Selector::text(text)]));
        }
        candidates.push(Selector::text(text));
    }
    if let Some(ph) = arena.node_placeholder(idx) {
        candidates.push(Selector::placeholder(ph));
    }
    candidates.push(Selector::Role(role));

    for cand in &candidates {
        if cand.resolve(arena).len() == 1 {
            return cand.clone();
        }
    }
    candidates
        .into_iter()
        .next()
        .unwrap_or(Selector::Role(role))
}
