//! The plain-data node tree a scene returns each frame (contract: docs/architecture.md).
//! Unknown element types and props are errors.

use std::fmt;

use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor, value::MapAccessDeserializer},
};
use serde_json::{Map, Value};

/// Text, or an element.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Text(String),
    Element(Element),
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "RawElement")]
pub struct Element {
    pub kind: Kind,
    /// Tailwind classes; empty when absent.
    pub class: String,
    /// Style overrides with camelCase keys; values are strings or numbers.
    pub style: Map<String, Value>,
    pub id: Option<String>,
    pub children: Vec<Node>,
}

/// The element type and its type-specific props. Times are in seconds.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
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
    },
}

/// Props every element accepts.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Common {
    #[serde(default)]
    class: String,
    #[serde(default)]
    style: Map<String, Value>,
    id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawElement {
    #[serde(rename = "type")]
    tag: String,
    #[serde(default)]
    props: Map<String, Value>,
    #[serde(default)]
    children: Vec<Node>,
}

impl TryFrom<RawElement> for Element {
    type Error = String;

    fn try_from(
        RawElement {
            tag,
            props,
            children,
        }: RawElement,
    ) -> Result<Self, String> {
        let error = |e: serde_json::Error| format!("<{tag}>: {e}");
        let (common, mut specific): (Map<_, _>, Map<_, _>) = props
            .into_iter()
            .partition(|(key, _)| matches!(key.as_str(), "class" | "style" | "id"));
        let Common { class, style, id } =
            serde_json::from_value(Value::Object(common)).map_err(error)?;
        specific.insert("type".into(), Value::String(tag.clone()));
        let kind = serde_json::from_value(Value::Object(specific)).map_err(error)?;
        Ok(Self {
            kind,
            class,
            style,
            id,
            children,
        })
    }
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NodeVisitor;
        impl<'de> Visitor<'de> for NodeVisitor {
            type Value = Node;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a string or an element")
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<Node, E> {
                Ok(Node::Text(text.into()))
            }

            fn visit_string<E: de::Error>(self, text: String) -> Result<Node, E> {
                Ok(Node::Text(text))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Node, A::Error> {
                Element::deserialize(MapAccessDeserializer::new(map)).map(Node::Element)
            }
        }
        deserializer.deserialize_any(NodeVisitor)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_elements_with_common_and_specific_props() {
        let node: Node = serde_json::from_value(json!({
            "type": "div",
            "props": { "class": "flex", "style": { "opacity": 0.5 } },
            "children": ["hi", { "type": "img", "props": { "src": "a.png", "id": "logo" }, "children": [] }],
        }))
        .unwrap();
        let Node::Element(div) = node else {
            panic!("expected an element")
        };
        assert_eq!((div.kind, div.class.as_str()), (Kind::Div {}, "flex"));
        assert_eq!(div.style["opacity"], json!(0.5));
        assert_eq!(div.children[0], Node::Text("hi".into()));
        let Node::Element(img) = &div.children[1] else {
            panic!("expected an element")
        };
        assert_eq!(
            (&img.kind, img.id.as_deref()),
            (
                &Kind::Img {
                    src: "a.png".into()
                },
                Some("logo")
            )
        );
    }

    #[test]
    fn rejects_unknown_types_and_props() {
        for (node, message) in [
            (
                json!({ "type": "p", "props": {}, "children": [] }),
                "unknown variant `p`",
            ),
            (
                json!({ "type": "div", "props": { "onClick": 1 }, "children": [] }),
                "unknown field `onClick`",
            ),
            (
                json!({ "type": "img", "props": { "src": "a.png", "alt": "" }, "children": [] }),
                "unknown field `alt`",
            ),
            (
                json!({ "type": "video", "props": { "src": "a.mp4", "time": 0, "rate": 1, "volume": 1, "muted": false }, "children": [] }),
                "missing field `key`",
            ),
        ] {
            let error = serde_json::from_value::<Node>(node)
                .unwrap_err()
                .to_string();
            assert!(error.contains(message), "{error}");
        }
    }
}
