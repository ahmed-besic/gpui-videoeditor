//! The note composer: a paused click on the video opens it next to the click, says what the note
//! is on, and takes one line of text. Enter saves, Esc or a click elsewhere cancels. It exists
//! only while open.
//!
//! The text field is GPUI's input handling (as in its `input` example) cut down to one line:
//! typing and IME composition, Backspace/Delete, ←/→, Home/End and paste. While it's focused,
//! Studio's keys are off (they bind in `Studio && !NoteField`).

use std::ops::Range;

use gpui::{
    App, Bounds, ContentMask, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, FontWeight, GlobalElementId, KeyBinding, LayoutId,
    MouseButton, MouseDownEvent, Pixels, Point, ShapedLine, SharedString, Style, TextRun,
    UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, prelude::*, px, relative,
    size, svg,
};
use unicode_segmentation::UnicodeSegmentation as _;

use super::{
    Section, Studio,
    panel::{key, subject},
    theme,
    transport::{clock, span},
    worker::Target,
};

actions!(
    note_field,
    [
        Backspace, Delete, Left, Right, Home, End, Paste, Save, Cancel
    ]
);

const WIDTH: f32 = 300.;
/// The card's height: the header and field rows and the border.
const HEIGHT: f32 = 30. + 40. + 2.;
/// How far the card sits from the click.
const GAP: f32 = 14.;
const LINE_HEIGHT: f32 = 20.;
const ENTER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M12.5 3.5v4a2 2 0 0 1-2 2h-7"/><path d="M6 7l-2.5 2.5L6 12"/></svg>"##;

const PASTE: &str = if cfg!(target_os = "macos") {
    "cmd-v"
} else {
    "ctrl-v"
};

pub fn bindings() -> [KeyBinding; 9] {
    let field = Some("NoteField");
    [
        KeyBinding::new("backspace", Backspace, field),
        KeyBinding::new("delete", Delete, field),
        KeyBinding::new("left", Left, field),
        KeyBinding::new("right", Right, field),
        KeyBinding::new("home", Home, field),
        KeyBinding::new("end", End, field),
        KeyBinding::new(PASTE, Paste, field),
        KeyBinding::new("enter", Save, field),
        KeyBinding::new("escape", Cancel, field),
    ]
}

/// An open composer: where the note goes, and what's typed so far.
pub struct Composer {
    /// The paused frame.
    pub frame: u32,
    /// The section selected when it opened: the note goes on it instead of the frame.
    pub section: Option<Section>,
    /// The click, in video px.
    pub at: Point<Pixels>,
    /// What the click landed on: settled on the first still of `frame` shown after the click and
    /// kept, so a reload while typing can't move the note to another element.
    pub target: Option<Option<Target>>,
    pub field: Entity<NoteField>,
}

/// The composer card next to the click at `pin` (relative to the canvas area of `area` size),
/// kept inside the area.
pub fn render(
    studio: &Studio,
    composer: &Composer,
    pin: Point<Pixels>,
    area: gpui::Size<Pixels>,
    cx: &Context<Studio>,
) -> impl IntoElement {
    let (w, h) = (px(WIDTH), px(HEIGHT));
    let right = pin.x + px(GAP);
    let x = match right + w > area.width {
        true => pin.x - px(GAP) - w,
        false => right,
    };
    // Not `clamp`: an area smaller than the card has no room, and then the card sits at 0.
    let x = px(0.).max(x.min(area.width - w));
    let y = px(0.).max((pin.y - px(15.)).min(area.height - h));
    let time = studio.meta.map(|m| {
        let at = |frame: u32| f64::from(frame) / m.fps;
        match composer.section {
            Some(s) => span(at(s.from), at(s.to)),
            None => clock(at(composer.frame)).to_string(),
        }
    });
    let target = studio.composing_target();
    let on = subject(
        target.map(|t| t.path.as_str()),
        target.and_then(|t| t.text.as_deref()),
    );
    let empty = composer.field.read(cx).content.trim().is_empty();
    div()
        .id("composer")
        .absolute()
        .left(x)
        .top(y)
        .w(w)
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded_lg()
        .border_1()
        .border_color(theme::LINE_STRONG)
        .bg(theme::PANEL)
        .shadow_lg()
        .occlude()
        .cursor_default()
        .on_mouse_down_out(cx.listener(|this, _, window, cx| {
            // A click elsewhere only closes the composer.
            cx.stop_propagation();
            this.close_composer(window, cx);
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .h(px(30.))
                .px_3()
                .border_b_1()
                .border_color(theme::LINE)
                .text_size(px(theme::SMALL))
                // A dot for a frame, a bar for a section, as on the timeline.
                .child(
                    div()
                        .flex_none()
                        .map(|d| match composer.section {
                            Some(_) => d.w(px(12.)).h(px(3.)),
                            None => d.size(px(6.)),
                        })
                        .rounded_full()
                        .bg(theme::ACCENT),
                )
                .children(time.map(|time| {
                    div()
                        .flex_none()
                        .font_family(theme::MONO)
                        .text_color(theme::MUTED)
                        .child(time)
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::FAINT)
                        .child(on.unwrap_or_else(|| "Whole frame".into())),
                )
                .child(key("Esc")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .h(px(40.))
                .pl_3()
                .pr(px(6.))
                .child(div().flex_1().min_w_0().child(composer.field.clone()))
                .child(
                    div()
                        .id("save")
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .h(px(26.))
                        .px_2()
                        .rounded(px(5.))
                        .text_size(px(theme::SMALL))
                        .font_weight(FontWeight::MEDIUM)
                        .map(|d| match empty {
                            true => d
                                .border_1()
                                .border_color(theme::LINE_STRONG)
                                .text_color(theme::FAINT),
                            false => d
                                .cursor_pointer()
                                .bg(theme::TEXT)
                                .text_color(theme::BG)
                                .hover(|s| s.bg(theme::MUTED)),
                        })
                        .on_click(cx.listener(|this, _, window, cx| this.save_note(window, cx)))
                        .child("Save")
                        .child(svg().data(ENTER).size(px(12.)).text_color(match empty {
                            true => theme::FAINT,
                            false => theme::BG,
                        })),
                ),
        )
}

/// One line of text input.
pub struct NoteField {
    focus: FocusHandle,
    pub content: SharedString,
    /// The cursor, or what IME composition selected; byte offsets.
    selected: Range<usize>,
    /// Text being composed with an IME.
    marked: Option<Range<usize>>,
    /// How far the line is scrolled left, so the cursor stays in view.
    scroll: Pixels,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
}

impl NoteField {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            focus,
            content: SharedString::default(),
            selected: 0..0,
            marked: None,
            scroll: px(0.),
            last_layout: None,
            last_bounds: None,
        }
    }

    fn cursor(&self) -> usize {
        self.selected.end
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected = offset..offset;
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        let to = match self.selected.is_empty() {
            true => self.previous(self.cursor()),
            false => self.selected.start,
        };
        self.move_to(to, window, cx);
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        let to = match self.selected.is_empty() {
            true => self.next(self.cursor()),
            false => self.selected.end,
        };
        self.move_to(to, window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            self.selected = self.previous(self.cursor())..self.cursor();
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            self.selected = self.cursor()..self.next(self.cursor());
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            // One line: line breaks become spaces; other spacing is kept as pasted.
            let line = text.replace("\r\n", " ").replace(['\n', '\r'], " ");
            self.replace_text_in_range(None, &line, window, cx);
        }
    }

    fn click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(bounds), Some(line)) = (self.last_bounds, &self.last_layout) else {
            return;
        };
        let offset = match self.content.is_empty() {
            true => 0,
            false => line.closest_index_for_x(event.position.x - bounds.left() + self.scroll),
        };
        self.move_to(offset, window, cx);
    }

    fn previous(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(i, _)| (i < offset).then_some(i))
            .unwrap_or(0)
    }

    fn next(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(i, _)| (i > offset).then_some(i))
            .unwrap_or(self.content.len())
    }

    fn utf16_offset(&self, offset: usize) -> usize {
        self.content[..offset].encode_utf16().count()
    }

    fn utf8_offset(&self, offset: usize) -> usize {
        let mut units = 0;
        for (i, ch) in self.content.char_indices() {
            if units >= offset {
                return i;
            }
            units += ch.len_utf16();
        }
        self.content.len()
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.utf16_offset(range.start)..self.utf16_offset(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.utf8_offset(range.start)..self.utf8_offset(range.end)
    }
}

impl EntityInputHandler for NoteField {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range);
        actual.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected),
            reversed: false,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = self.range_from_utf16(&range);
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.utf16_offset(self.content.len()))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_and_mark_text_in_range(range, text, None, window, cx);
        self.marked = None;
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .map(|range| self.range_from_utf16(&range))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone());
        // One line: a newline from an IME or a paste becomes a space.
        let text = text.replace(['\n', '\r'], " ");
        self.content = format!(
            "{}{text}{}",
            &self.content[..range.start],
            &self.content[range.end..]
        )
        .into();
        let end = range.start + text.len();
        self.marked = (!text.is_empty()).then_some(range.start..end);
        self.selected = match selected {
            // Relative to the inserted text, in UTF-16.
            Some(selected) => {
                let start = self.utf16_offset(range.start);
                let len = text.encode_utf16().count();
                self.range_from_utf16(
                    &(start + selected.start.min(len)..start + selected.end.min(len)),
                )
            }
            None => end..end,
        };
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.last_layout.as_ref()?;
        let range = self.range_from_utf16(&range);
        let left = bounds.left() - self.scroll;
        Some(Bounds::from_corners(
            point(left + line.x_for_index(range.start), bounds.top()),
            point(left + line.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let local = self.last_bounds?.localize(&point)?;
        let index = self
            .last_layout
            .as_ref()?
            .closest_index_for_x(local.x + self.scroll);
        Some(self.utf16_offset(index))
    }
}

impl Render for NoteField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("NoteField")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(|this, _: &Home, window, cx| this.move_to(0, window, cx)))
            .on_action(
                cx.listener(|this, _: &End, window, cx| {
                    this.move_to(this.content.len(), window, cx)
                }),
            )
            .on_action(cx.listener(Self::paste))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::click))
            .text_size(px(theme::TEXT_SIZE))
            .line_height(px(LINE_HEIGHT))
            .child(Line { field: cx.entity() })
    }
}

/// The field's text, caret and IME underline, painted as one shaped line.
struct Line {
    field: Entity<NoteField>,
}

struct Shaped {
    line: ShapedLine,
    caret: Option<Bounds<Pixels>>,
    selection: Option<Bounds<Pixels>>,
}

impl Element for Line {
    type RequestLayoutState = ();
    type PrepaintState = Shaped;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Shaped {
        let field = self.field.read(cx);
        let style = window.text_style();
        let (text, color) = match field.content.is_empty() {
            true => (SharedString::from("Add a note"), theme::FAINT.into()),
            false => (field.content.clone(), style.color),
        };
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match &field.marked {
            Some(marked) => vec![
                TextRun {
                    len: marked.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked.len(),
                    underline: Some(UnderlineStyle {
                        color: Some(color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: text.len() - marked.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect(),
            None => vec![run],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(text, font_size, &runs, None);

        // Keep the caret in view: scroll just enough when it leaves the field.
        let caret_x = line.x_for_index(field.cursor());
        let width = bounds.size.width - px(2.);
        let scroll = field
            .scroll
            .min(caret_x)
            .max(caret_x - width)
            .min((line.width - width).max(px(0.)))
            .max(px(0.));
        let selected = field.selected.clone();
        self.field.update(cx, |field, _| field.scroll = scroll);
        let left = bounds.left() - scroll;
        let (caret, selection) = match selected.is_empty() {
            true => (
                Some(Bounds::new(
                    point(left + caret_x, bounds.top() + px(2.)),
                    size(px(1.5), bounds.size.height - px(4.)),
                )),
                None,
            ),
            false => (
                None,
                Some(Bounds::from_corners(
                    point(left + line.x_for_index(selected.start), bounds.top()),
                    point(left + line.x_for_index(selected.end), bounds.bottom()),
                )),
            ),
        };
        Shaped {
            line,
            caret,
            selection,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        shaped: &mut Shaped,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.field.read(cx).focus.clone();
        let scroll = self.field.read(cx).scroll;
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.field.clone()),
            cx,
        );
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = shaped.selection {
                window.paint_quad(fill(selection, theme::alpha(theme::ACCENT, 0.3)));
            }
            let origin = point(bounds.left() - scroll, bounds.top());
            // Fails only when a glyph can't be rasterized; the field then shows nothing new.
            let _ = shaped.line.paint(
                origin,
                window.line_height(),
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
            if let Some(caret) = shaped.caret.filter(|_| focus.is_focused(window)) {
                window.paint_quad(fill(caret, theme::ACCENT));
            }
        });
        let line = shaped.line.clone();
        self.field.update(cx, |field, _| {
            field.last_layout = Some(line);
            field.last_bounds = Some(bounds);
        });
    }
}
