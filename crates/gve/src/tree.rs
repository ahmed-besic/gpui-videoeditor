//! The plain-data node tree a scene returns each frame (contract: docs/architecture.md).
//! Decoded directly from QuickJS values in `js::mod`; unknown element types and props are errors.

use serde_json::{Map, Value};

/// Text, or an element.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Text(String),
    Element(Element),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub kind: Kind,
    /// Tailwind classes; empty when absent.
    pub class: String,
    /// Style overrides with camelCase keys; values are strings or numbers.
    pub style: Map<String, Value>,
    pub id: Option<String>,
    pub children: Vec<Node>,
    pub source: Source,
}

/// Where an element's JSX is (`scene.tsx:12:5`), in a scene loaded with `Scene::load_with_sources`.
/// Always equal: moving code doesn't change the picture.
#[derive(Clone, Debug, Default)]
pub struct Source(pub Option<String>);

impl PartialEq for Source {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Element {
    pub fn new(kind: Kind, class: impl Into<String>, children: Vec<Node>) -> Self {
        Self {
            kind,
            class: class.into(),
            style: Map::new(),
            id: None,
            children,
            source: Source::default(),
        }
    }
}

/// The element type and its type-specific props. Times are in seconds.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Div {},
    Span {},
    Img {
        src: String,
    },
    Svg {
        markup: String,
    },
    Video {
        src: String,
        /// Seconds into the media file.
        time: f64,
        rate: f64,
        volume: f64,
        muted: bool,
        /// Stable across frames, so the mixer can stitch the clip's audio.
        key: String,
    },
    Audio {
        src: String,
        /// Seconds into the media file.
        time: f64,
        rate: f64,
        volume: f64,
        /// Stable across frames, so the mixer can stitch per-frame slices.
        key: String,
    },
    Sequence {
        name: String,
        /// Absolute start.
        from: f64,
        duration: f64,
        /// In a running `TransitionSeries` transition to the next sequence. Changes nothing drawn.
        exiting: bool,
    },
}
