//! Node tree → GPUI elements. Placeholder until the styled bridge lands: structure and text only
//! (the M0 bridge is in git history at 1b96d32).

use gpui::{AnyElement, IntoElement, ParentElement as _, div};

pub use crate::tree::Node;

pub fn element(node: Node) -> AnyElement {
    match node {
        Node::Text(text) => text.into_any_element(),
        Node::Element(element) => div()
            .children(element.children.into_iter().map(self::element))
            .into_any_element(),
    }
}
