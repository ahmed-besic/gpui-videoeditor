// todo("windows"): remove
#![cfg_attr(windows, allow(dead_code))]

mod bounds_tree;

use bounds_tree::BoundsTree;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    AtlasTextureId, AtlasTile, Background, BlendMode, Bounds, ColorFilter, Corners, Edges, Hsla,
    Path, PathCurve, PathTile, Pixels, Point, ScaledPixels, TimedTransformation,
    TransformationMatrix, color::BackgroundTag, path::PathTiles,
};
use gpui_util::collections::FxHashMap;
use smallvec::SmallVec;
use std::{
    collections::VecDeque, fmt::Debug, iter::Peekable, ops::Range, rc::Rc, slice, time::Duration,
};

#[expect(missing_docs)]
pub type DrawOrder = u32;

/// Indicates which region of the window is visible. Content falling outside of this mask will not be
/// rendered. Currently, only rectangular content masks are supported, but we give the mask its own type
/// to leave room to support more complex shapes in the future.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct ContentMask<P: Clone + Debug + Default + PartialEq> {
    /// The bounds
    pub bounds: Bounds<P>,
}

impl ContentMask<Pixels> {
    /// Scale the content mask's pixel units by the given scaling factor.
    pub fn scale(&self, factor: f32) -> ContentMask<ScaledPixels> {
        ContentMask {
            bounds: self.bounds.scale(factor),
        }
    }

    /// Intersect the content mask with the given content mask.
    pub fn intersect(&self, other: &Self) -> Self {
        let bounds = self.bounds.intersect(&other.bounds);
        ContentMask { bounds }
    }
}

/// A boolean stored as a `u32` so that GPU-facing structs contain no
/// compiler-inserted padding bytes, which would be undefined behavior to
/// reinterpret as `&[u8]` when writing instance buffers. Guaranteed to be
/// `0` or `1` by construction; shaders read it as a `u32`/`uint`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct PaddedBool32(u32);

impl From<bool> for PaddedBool32 {
    fn from(value: bool) -> Self {
        PaddedBool32(value as u32)
    }
}

impl PaddedBool32 {
    /// The wrapped boolean.
    pub fn as_bool(self) -> bool {
        self.0 != 0
    }
}

struct Layer {
    /// Index of the layer's `StartLayer` in the scene's paint operations.
    start: usize,
    primitives: SmallVec<[Range<usize>; 1]>,
    bounds: Bounds<ScaledPixels>,
    max_kind: PrimitiveKind,
    max_shared_kind: PrimitiveKind,
    /// Whether a native view was painted in the layer, which then can't be
    /// drawn as one: what was painted after the view has to cover it.
    has_native_view: bool,
}

#[derive(Default)]
#[expect(missing_docs)]
pub struct Scene {
    pub(crate) paint_operations: Vec<PaintOperation>,
    primitive_bounds: BoundsTree,
    layer_stack: Vec<usize>,
    layers: VecDeque<Layer>,
    pub shadows: Vec<Shadow>,
    pub quads: Vec<Quad>,
    pub paths: Vec<PaintedPath>,
    pub underlines: Vec<Underline>,
    pub monochrome_sprites: Vec<MonochromeSprite>,
    pub subpixel_sprites: Vec<SubpixelSprite>,
    pub polychrome_sprites: Vec<PolychromeSprite>,
    pub surfaces: Vec<PaintSurface>,
    pub native_views: Vec<PaintNativeView>,
    pub backdrop_blurs: Vec<BackdropBlur>,
    pub effect_layers: Vec<EffectLayer>,
    /// How many rows the colors of the quads' multi-stop and radial gradients take, without the
    /// effect layers'.
    pub ramps: u32,
    animations: Vec<SpriteAnimation>,
    /// The scenes that the effect layers being painted interrupted, innermost last.
    effect_parents: Vec<Scene>,
}

#[expect(missing_docs)]
impl Scene {
    pub fn clear(&mut self) {
        self.paint_operations.clear();
        self.primitive_bounds.clear();
        self.layer_stack.clear();
        self.layers.clear();
        self.paths.clear();
        self.shadows.clear();
        self.quads.clear();
        self.underlines.clear();
        self.monochrome_sprites.clear();
        self.subpixel_sprites.clear();
        self.polychrome_sprites.clear();
        self.surfaces.clear();
        self.native_views.clear();
        self.backdrop_blurs.clear();
        self.effect_layers.clear();
        self.animations.clear();
        self.effect_parents.clear();
    }

    /// Inserts a sprite that [`Self::advance_animations`] keeps moving. The
    /// sprite's color is taken as its color before the animation's alpha.
    pub(crate) fn insert_animated_sprite(
        &mut self,
        mut sprite: MonochromeSprite,
        mut animation: SpriteAnimation,
    ) {
        sprite.animation = SpriteAnimationId(self.animations.len() as u32);
        animation.base_color = sprite.color;
        if self.try_insert_primitive(sprite.into()) {
            self.animations.push(animation);
        }
    }

    /// How long the window may wait between presents of this scene while only
    /// its animations need a frame: `None` when nothing in it animates, and
    /// zero when an animation wants every frame.
    pub(crate) fn animation_frame_interval(&self) -> Option<Duration> {
        self.animations
            .iter()
            .map(|animation| {
                animation
                    .transformation
                    .min_frame_interval()
                    .unwrap_or_default()
            })
            .min()
    }

    /// Moves every animated sprite to its pose at `elapsed` time on the app's
    /// synced animation clock, without the scene being rebuilt.
    pub(crate) fn advance_animations(&mut self, elapsed: Duration) {
        for animation in &self.animations {
            let Some(sprite) = self.monochrome_sprites.get_mut(animation.sprite_index) else {
                continue;
            };
            let pose = animation.transformation.at(elapsed);
            sprite.transformation = animation
                .base_transformation
                .compose(pose.into_matrix(animation.center, animation.scale_factor));
            sprite.color = animation.base_color.opacity(pose.alpha_factor());
        }
    }

    pub fn len(&self) -> usize {
        self.paint_operations.len()
    }

    pub fn push_layer(&mut self) {
        self.layer_stack.push(self.layers.len());
        self.layers.push_back(Layer {
            start: self.paint_operations.len(),
            primitives: SmallVec::new(),
            bounds: Bounds::default(),
            max_kind: PrimitiveKind::Shadow,
            max_shared_kind: PrimitiveKind::LAST,
            has_native_view: false,
        });
        self.paint_operations.push(PaintOperation::StartLayer(None));
    }

    pub fn pop_layer(&mut self) {
        let layer = self.layer_stack.pop().map(|index| &self.layers[index]);
        // A layer whose primitives fill everything after its start has no
        // nested layers, so replaying it can insert them all with these bounds.
        if let Some(layer) = layer
            && !layer.has_native_view
            && layer.primitives.as_slice() == [layer.start + 1..self.paint_operations.len()]
        {
            self.paint_operations[layer.start] = PaintOperation::StartLayer(Some(LayerBounds {
                bounds: layer.bounds,
                max_kind: layer.max_kind,
                max_shared_kind: layer.max_shared_kind,
            }));
        }
        if self.layer_stack.is_empty() {
            let paint_operations = std::mem::take(&mut self.paint_operations);
            while let Some(layer) = self.layers.pop_front() {
                self.insert_layer(layer, &paint_operations);
            }
            self.paint_operations = paint_operations;
        }
        self.paint_operations.push(PaintOperation::EndLayer);
    }

    /// Starts an effect layer: what is inserted until [`Self::pop_effect_layer`] is drawn
    /// into an offscreen texture, which is then filtered and composited as one primitive.
    ///
    /// The layer is its own scene, with its own drawing order. Its paint operations stay in
    /// this scene's, between markers, so that replaying them builds the layer again.
    pub fn push_effect_layer(&mut self) {
        self.paint_operations.push(PaintOperation::StartEffectLayer);
        let mut parent = std::mem::take(self);
        self.paint_operations = std::mem::take(&mut parent.paint_operations);
        self.effect_parents = std::mem::take(&mut parent.effect_parents);
        self.effect_parents.push(parent);
    }

    /// Ends the effect layer started last and inserts it with `effect`.
    ///
    /// The layer takes its place in the drawing order when it ends, rather than when an
    /// enclosing [`Self::push_layer`] layer ends, so it shouldn't be painted in one.
    pub fn pop_effect_layer(&mut self, effect: LayerEffect) {
        let Some(mut parent) = self.effect_parents.pop() else {
            debug_assert!(false, "unbalanced effect layers");
            return;
        };
        parent.paint_operations = std::mem::take(&mut self.paint_operations);
        parent.effect_parents = std::mem::take(&mut self.effect_parents);
        let mut scene = std::mem::replace(self, parent);
        self.paint_operations
            .push(PaintOperation::EndEffectLayer(effect));
        if effect.opacity <= 0. {
            return;
        }
        let still = effect.offset == Point::default();
        if still && effect.is_only_opacity() && scene.fades_apart() {
            self.insert_faded(scene, &effect);
            return;
        }
        scene.finish();

        let Some(painted) = scene.primitive_bounds.union() else {
            return;
        };
        let bounds = painted.dilate(effect.reach());
        let clipped_bounds = bounds.intersect(&effect.content_mask.bounds);
        if clipped_bounds.is_empty() {
            return;
        }
        let kind = PrimitiveKind::EffectLayer;
        let order = self
            .primitive_bounds
            .insert(clipped_bounds, kind, kind.max_shared_kind());
        self.effect_layers.push(EffectLayer {
            order,
            bounds,
            effect,
            scene,
        });
    }

    /// Ends the effect layer that began when this scene's length was `start`, without drawing it
    /// as one: what was painted in it is inserted as usual, but for what shows past the rounded
    /// corners of `clip`. That gets its own corners rounded, if it shares the clip's, or else is
    /// clipped in a layer, as small as it is. So nothing hides what's behind the clip from
    /// backdrop blurs and blend modes, as in CSS.
    pub fn pop_rounded_clip(
        &mut self,
        start: usize,
        clip: RoundedClip,
        content_mask: ContentMask<ScaledPixels>,
    ) {
        let Some(mut parent) = self.effect_parents.pop() else {
            debug_assert!(false, "unbalanced effect layers");
            return;
        };
        let mut painted = std::mem::take(self);
        parent.effect_parents = std::mem::take(&mut painted.effect_parents);
        let content = painted.paint_operations.split_off(start + 1);
        parent.paint_operations = std::mem::replace(&mut painted.paint_operations, content);
        parent.paint_operations.pop();
        *self = parent;

        let effect = LayerEffect {
            blur_radius: ScaledPixels(0.),
            color_filter: ColorFilter::default(),
            blend_mode: BlendMode::Normal,
            opacity: 1.,
            offset: Point::default(),
            content_mask,
            clip: Some(clip),
        };
        // Where the layer being painted shows, if one is.
        let mut layer: Option<Bounds<ScaledPixels>> = None;
        for (range, shown) in painted.items() {
            let (primitive, own_effect) = match &painted.paint_operations[range.end - 1] {
                PaintOperation::Primitive(primitive) => (Some(primitive), None),
                PaintOperation::EndEffectLayer(own) => (None, Some(*own)),
                PaintOperation::StartLayer(_)
                | PaintOperation::EndLayer
                | PaintOperation::StartEffectLayer => (None, None),
            };
            let radii = primitive.map_or(Corners::default(), |it| it.rounding(shown, &clip));
            let cut = clip.cuts(shown, radii);
            let rounded = primitive.filter(|_| cut).and_then(|it| clip.round(it));
            // A blend mode would see only a layer around it, so it's that layer's instead.
            let own_effect = own_effect
                .filter(|own| cut && (own.clip.is_none() || own.blend_mode != BlendMode::Normal));
            let in_layer = cut && rounded.is_none() && own_effect.is_none();
            let joins = in_layer && layer.is_some_and(|layer| layer.intersects(&shown));
            if layer.is_some() && !joins {
                self.pop_effect_layer(effect);
                layer = None;
            }
            if in_layer {
                if !joins {
                    self.push_effect_layer();
                }
                layer = Some(layer.map_or(shown, |layer| layer.join(&shown)));
            }
            if let Some(primitive) = rounded {
                self.insert_primitive(primitive);
            } else if let Some(own) = own_effect {
                self.push_effect_layer();
                let content = range.start + 1..range.end - 1;
                if own.clip.is_none() {
                    self.replay(content, &painted);
                    self.pop_effect_layer(LayerEffect {
                        clip: Some(clip),
                        ..own
                    });
                } else {
                    self.push_effect_layer();
                    self.replay(content, &painted);
                    self.pop_effect_layer(LayerEffect {
                        blend_mode: BlendMode::Normal,
                        ..own
                    });
                    self.pop_effect_layer(LayerEffect {
                        blend_mode: own.blend_mode,
                        ..effect
                    });
                }
            } else {
                self.replay(range, &painted);
            }
        }
        if layer.is_some() {
            self.pop_effect_layer(effect);
        }
    }

    /// What was painted, in order: the operations of each primitive, and of each whole layer, and
    /// where it shows.
    fn items(&self) -> Vec<(Range<usize>, Bounds<ScaledPixels>)> {
        let mut items = Vec::new();
        let mut open: Vec<(usize, Option<Bounds<ScaledPixels>>)> = Vec::new();
        for (index, operation) in self.paint_operations.iter().enumerate() {
            let (start, shown) = match operation {
                PaintOperation::StartLayer(_) | PaintOperation::StartEffectLayer => {
                    open.push((index, None));
                    continue;
                }
                PaintOperation::Primitive(primitive) => {
                    let bounds = primitive
                        .transformation()
                        .transform_bounds(*primitive.bounds());
                    (
                        index,
                        Some(bounds.intersect(&primitive.content_mask().bounds)),
                    )
                }
                PaintOperation::EndLayer => open.pop().unwrap_or((index, None)),
                PaintOperation::EndEffectLayer(effect) => {
                    let (start, painted) = open.pop().unwrap_or((index, None));
                    let shown = painted.map(|painted| {
                        (painted.dilate(effect.reach())).intersect(&effect.content_mask.bounds)
                    });
                    (start, shown)
                }
            };
            match (open.last_mut(), shown) {
                (Some((_, around)), Some(shown)) if !shown.is_empty() => {
                    *around = Some(around.map_or(shown, |around| around.join(&shown)));
                }
                (Some(_), _) => {}
                (None, shown) => items.push((start..index + 1, shown.unwrap_or_default())),
            }
        }
        items
    }

    /// Whether fading each primitive on its own looks the same as fading them all as one,
    /// because none overlap. Glyphs in one color count as not overlapping, so that plain text
    /// fades without a layer: where very tight tracking or leading crosses them, it shows.
    fn fades_apart(&self) -> bool {
        // Only text layers hold primitives that may overlap without the tree knowing: glyphs, and
        // emoji among the images.
        let text_colors = self.monochrome_sprites.chunk_by(|a, b| a.color == b.color);
        let images: Vec<_> = (self.polychrome_sprites.iter())
            .map(|image| {
                let bounds = image.transformation.transform_bounds(image.bounds);
                bounds.intersect(&image.content_mask.bounds)
            })
            .collect();
        let images_apart = || {
            (images.iter().enumerate())
                .all(|(i, a)| !images[i + 1..].iter().any(|b| a.intersects(b)))
        };
        !self.primitive_bounds.has_overlaps()
            && text_colors.count() + usize::from(!images.is_empty()) <= 1
            && images_apart()
            && self.underlines.is_empty()
            && self.subpixel_sprites.is_empty()
            && self.surfaces.is_empty()
            && self.native_views.is_empty()
            && self.animations.is_empty()
            && !self.has_effects()
    }

    /// Inserts what an effect layer that [`Self::fades_apart`] holds, without the layer.
    fn insert_faded(&mut self, layer: Scene, effect: &LayerEffect) {
        let mut primitives: Vec<Primitive> = Vec::new();
        primitives.extend(layer.shadows.into_iter().map(Primitive::Shadow));
        primitives.extend(layer.quads.into_iter().map(Primitive::Quad));
        primitives.extend(layer.paths.into_iter().map(Primitive::Path));
        let glyphs = layer.monochrome_sprites.into_iter();
        primitives.extend(glyphs.map(Primitive::MonochromeSprite));
        let images = layer.polychrome_sprites.into_iter();
        primitives.extend(images.map(Primitive::PolychromeSprite));
        for primitive in &mut primitives {
            primitive.fade(effect.opacity, &effect.content_mask);
        }
        primitives.retain(|primitive| !primitive.clipped_bounds().is_empty());
        self.insert_layer_part(&primitives.iter().collect::<Vec<_>>());
    }

    fn insert_layer(&mut self, layer: Layer, paint_operations: &[PaintOperation]) {
        if layer.primitives.is_empty() {
            return;
        }
        if layer.has_native_view {
            self.insert_layer_around_native_views(layer, paint_operations);
            return;
        }
        let order =
            self.primitive_bounds
                .insert(layer.bounds, layer.max_kind, layer.max_shared_kind);
        for range in layer.primitives {
            for operation in &paint_operations[range] {
                if let PaintOperation::Primitive(primitive) = operation {
                    self.push_primitive(primitive, order);
                }
            }
        }
    }

    /// Inserts a layer that a native view was painted in.
    ///
    /// A layer's primitives share one place in the drawing order, where they
    /// are drawn by kind and not in the order they were painted. A native
    /// view erases what is drawn before it, so the layer is inserted in parts:
    /// what was painted before each view, the view, and what was painted after.
    fn insert_layer_around_native_views(
        &mut self,
        layer: Layer,
        paint_operations: &[PaintOperation],
    ) {
        let mut part = Vec::new();
        for index in layer.primitives.into_iter().flatten() {
            let PaintOperation::Primitive(primitive) = &paint_operations[index] else {
                continue;
            };
            if primitive.kind() == PrimitiveKind::NativeView {
                self.insert_layer_part(&part);
                part.clear();
                self.insert_layer_part(&[primitive]);
            } else {
                part.push(primitive);
            }
        }
        self.insert_layer_part(&part);
    }

    fn insert_layer_part(&mut self, primitives: &[&Primitive]) {
        let Some(first) = primitives.first() else {
            return;
        };
        let mut bounds = first.clipped_bounds();
        let mut max_kind = PrimitiveKind::Shadow;
        let mut max_shared_kind = PrimitiveKind::LAST;
        for primitive in primitives {
            let kind = primitive.kind();
            bounds = bounds.join(&primitive.clipped_bounds());
            max_kind = max_kind.max(kind);
            max_shared_kind = max_shared_kind.min(kind.max_shared_kind());
        }
        let order = self
            .primitive_bounds
            .insert(bounds, max_kind, max_shared_kind);
        for primitive in primitives {
            self.push_primitive(primitive, order);
        }
    }

    pub fn insert_primitive(&mut self, primitive: impl Into<Primitive>) {
        self.try_insert_primitive(primitive.into());
    }

    /// Returns whether the primitive was kept, rather than clipped away.
    fn try_insert_primitive(&mut self, primitive: Primitive) -> bool {
        let clipped_bounds = primitive.clipped_bounds();
        if clipped_bounds.is_empty() {
            return false;
        }

        let kind = primitive.kind();
        if let Some(&layer) = self.layer_stack.last() {
            let layer = &mut self.layers[layer];
            layer.bounds = layer.bounds.join(&clipped_bounds);
            layer.max_kind = layer.max_kind.max(kind);
            layer.max_shared_kind = layer.max_shared_kind.min(kind.max_shared_kind());
            layer.has_native_view |= kind == PrimitiveKind::NativeView;
            let index = self.paint_operations.len();
            match layer.primitives.last_mut() {
                Some(range) if range.end == index => range.end += 1,
                _ => layer.primitives.push(index..index + 1),
            }
        } else {
            let order = self
                .primitive_bounds
                .insert(clipped_bounds, kind, kind.max_shared_kind());
            self.push_primitive(&primitive, order);
        }
        self.paint_operations
            .push(PaintOperation::Primitive(primitive));
        true
    }

    #[inline]
    fn push_primitive(&mut self, primitive: &Primitive, order: DrawOrder) {
        match primitive {
            Primitive::Shadow(shadow) => self.shadows.push(Shadow { order, ..*shadow }),
            Primitive::Quad(quad) => self.quads.push(Quad { order, ..*quad }),
            Primitive::Path(path) => {
                let mut path = path.clone();
                path.order = order;
                self.paths.push(path);
            }
            Primitive::Underline(underline) => self.underlines.push(Underline {
                order,
                ..*underline
            }),
            Primitive::MonochromeSprite(sprite) => self
                .monochrome_sprites
                .push(MonochromeSprite { order, ..*sprite }),
            Primitive::SubpixelSprite(sprite) => self
                .subpixel_sprites
                .push(SubpixelSprite { order, ..*sprite }),
            Primitive::PolychromeSprite(sprite) => self
                .polychrome_sprites
                .push(PolychromeSprite { order, ..*sprite }),
            Primitive::Surface(surface) => {
                let mut surface = surface.clone();
                surface.order = order;
                self.surfaces.push(surface);
            }
            Primitive::NativeView(native_view) => self.native_views.push(PaintNativeView {
                order,
                ..*native_view
            }),
            Primitive::BackdropBlur(blur) => {
                self.backdrop_blurs.push(BackdropBlur { order, ..*blur })
            }
        }
    }

    pub fn replay(&mut self, range: Range<usize>, prev_scene: &Scene) {
        let mut operations = &prev_scene.paint_operations[range];
        self.paint_operations.reserve(operations.len());
        while let [operation, rest @ ..] = operations {
            match operation {
                PaintOperation::Primitive(primitive) => {
                    // Animation ids index the scene they were inserted into.
                    if let Primitive::MonochromeSprite(sprite) = primitive
                        && let Some(animation) =
                            prev_scene.animations.get(sprite.animation.0 as usize)
                    {
                        self.insert_animated_sprite(*sprite, *animation);
                    } else {
                        self.insert_primitive(primitive.clone());
                    }
                    operations = rest;
                }
                PaintOperation::StartLayer(_) => {
                    match self.try_replay_flat_layer(operations, &prev_scene.animations) {
                        Some(consumed) => operations = &operations[consumed..],
                        None => {
                            self.push_layer();
                            operations = rest;
                        }
                    }
                }
                PaintOperation::EndLayer => {
                    self.pop_layer();
                    operations = rest;
                }
                PaintOperation::StartEffectLayer => {
                    self.push_effect_layer();
                    operations = rest;
                }
                PaintOperation::EndEffectLayer(effect) => {
                    self.pop_effect_layer(*effect);
                    operations = rest;
                }
            }
        }
    }

    /// Replays a layer without nested layers in one insertion when it is at
    /// the top level, returning how many operations it consumed.
    ///
    /// `operations` starts at the layer's `StartLayer`.
    fn try_replay_flat_layer(
        &mut self,
        operations: &[PaintOperation],
        prev_animations: &[SpriteAnimation],
    ) -> Option<usize> {
        if !self.layer_stack.is_empty() {
            return None;
        }
        let [PaintOperation::StartLayer(Some(layer_bounds)), body @ ..] = operations else {
            return None;
        };
        // Animated sprites have to be registered with this scene.
        let is_animated = |primitive: &Primitive| {
            matches!(primitive, Primitive::MonochromeSprite(sprite)
                if prev_animations.get(sprite.animation.0 as usize).is_some())
        };
        let end = body.iter().position(|operation| {
            !matches!(operation, PaintOperation::Primitive(primitive) if !is_animated(primitive))
        })?;
        let (primitives, [PaintOperation::EndLayer, ..]) = body.split_at(end) else {
            return None;
        };
        if !primitives.is_empty() {
            let order = self.primitive_bounds.insert(
                layer_bounds.bounds,
                layer_bounds.max_kind,
                layer_bounds.max_shared_kind,
            );
            for operation in primitives {
                if let PaintOperation::Primitive(primitive) = operation {
                    self.push_primitive(primitive, order);
                }
            }
        }
        let consumed = end + 2;
        self.paint_operations
            .extend(operations[..consumed].iter().cloned());
        Some(consumed)
    }

    pub fn finish(&mut self) {
        debug_assert!(self.layer_stack.is_empty(), "unbalanced scene layers");
        let keys = &mut Vec::new();
        sort_in_place(&mut self.shadows, keys, |shadow| (shadow.order, 0));
        sort_in_place(&mut self.quads, keys, |quad| (quad.order, 0));
        self.paths.sort_by_key(|path| path.order);
        sort_in_place(&mut self.underlines, keys, |underline| (underline.order, 0));
        sort_in_place(&mut self.monochrome_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        sort_in_place(&mut self.subpixel_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        sort_in_place(&mut self.polychrome_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        self.surfaces.sort_by_key(|surface| surface.order);
        self.native_views
            .sort_by_key(|native_view| native_view.order);
        self.keep_first_painted_native_views();
        self.backdrop_blurs.sort_by_key(|blur| blur.order);
        self.effect_layers.sort_by_key(|layer| layer.order);

        let mut ramps = FxHashMap::default();
        for quad in &mut self.quads {
            let small = quad.bounds.size.width.0.max(quad.bounds.size.height.0) <= 128.;
            quad.background.share_ramp(small, &mut ramps);
        }
        self.ramps = ramps.len() as u32;

        // Sorting moved the sprites, so animations learn where theirs ended up.
        if !self.animations.is_empty() {
            for (index, sprite) in self.monochrome_sprites.iter().enumerate() {
                if let Some(animation) = self.animations.get_mut(sprite.animation.0 as usize) {
                    animation.sprite_index = index;
                }
            }
        }
    }

    /// Drops every occurrence of a native view but the one painted first,
    /// because a platform view can only be in one place.
    ///
    /// That is the occurrence whose hitbox takes the view's mouse input. It
    /// isn't always the first in the drawing order, which depends on what each
    /// occurrence overlaps.
    fn keep_first_painted_native_views(&mut self) {
        let native_views = &self.native_views;
        let is_repeated = native_views.iter().enumerate().any(|(index, native_view)| {
            native_views[..index]
                .iter()
                .any(|earlier| earlier.id == native_view.id)
        });
        if !is_repeated {
            return;
        }
        let mut first_painted: Vec<(NativeViewId, HitboxId)> = Vec::new();
        for operation in &self.paint_operations {
            if let PaintOperation::Primitive(Primitive::NativeView(native_view)) = operation
                && !first_painted.iter().any(|(id, _)| *id == native_view.id)
            {
                first_painted.push((native_view.id, native_view.hitbox_id));
            }
        }
        self.native_views
            .retain(|native_view| first_painted.contains(&(native_view.id, native_view.hitbox_id)));
    }

    #[cfg_attr(
        all(
            any(target_os = "linux", target_os = "freebsd"),
            not(any(feature = "x11", feature = "wayland"))
        ),
        allow(dead_code)
    )]
    pub fn batches(&self) -> impl Iterator<Item = PrimitiveBatch> + '_ {
        BatchIterator {
            shadows_start: 0,
            shadows_iter: self.shadows.iter().peekable(),
            quads_start: 0,
            quads_iter: self.quads.iter().peekable(),
            paths_start: 0,
            paths_iter: self.paths.iter().peekable(),
            underlines_start: 0,
            underlines_iter: self.underlines.iter().peekable(),
            monochrome_sprites_start: 0,
            monochrome_sprites_iter: self.monochrome_sprites.iter().peekable(),
            subpixel_sprites_start: 0,
            subpixel_sprites_iter: self.subpixel_sprites.iter().peekable(),
            polychrome_sprites_start: 0,
            polychrome_sprites_iter: self.polychrome_sprites.iter().peekable(),
            surfaces_start: 0,
            surfaces_iter: self.surfaces.iter().peekable(),
            native_views_start: 0,
            native_views_iter: self.native_views.iter().peekable(),
            effect_layers_start: 0,
            effect_layers_iter: self.effect_layers.iter().peekable(),
            backdrop_blurs_start: 0,
            backdrop_blurs_iter: self.backdrop_blurs.iter().peekable(),
        }
    }

    /// Whether drawing the scene takes offscreen passes, for backdrop blurs or effect layers.
    pub fn has_effects(&self) -> bool {
        !self.backdrop_blurs.is_empty() || !self.effect_layers.is_empty()
    }
}

/// Sorts small `(key, index)` pairs instead of the primitives themselves, then moves each
/// primitive into place once. Primitives are large, so a comparison sort that shuffles them
/// directly spends most of its time copying. Ties keep insertion order, as `sort_by_key`
/// does, because the index is part of what is sorted.
fn sort_in_place<T: Copy>(
    primitives: &mut [T],
    keys: &mut Vec<(u64, u32)>,
    key: impl Fn(&T) -> (u32, u32),
) {
    if primitives.is_sorted_by_key(&key) {
        return;
    }
    keys.clear();
    keys.extend(primitives.iter().enumerate().map(|(index, primitive)| {
        let (major, minor) = key(primitive);
        ((major as u64) << 32 | minor as u64, index as u32)
    }));
    keys.sort_unstable();

    // `keys[target].1` is the source index for `target`. Follow each cycle of that
    // permutation, marking visited slots by pointing them at themselves.
    for start in 0..primitives.len() {
        if keys[start].1 as usize == start {
            continue;
        }
        let displaced = primitives[start];
        let mut target = start;
        loop {
            let source = keys[target].1 as usize;
            keys[target].1 = target as u32;
            if source == start {
                primitives[target] = displaced;
                break;
            }
            primitives[target] = primitives[source];
            target = source;
        }
    }
}

/// The depth step between consecutive quads in a frame with `quad_count` quads.
pub fn quad_depth_scale(quad_count: usize) -> f32 {
    let denominator = (quad_count.min((1 << 24) - 1) + 1).next_power_of_two();
    1.0 / denominator as f32
}

/// Maps a quad's index in [`Scene::quads`] to depth, with greater values closer.
pub fn quad_depth(quad_id: u32, scale: f32) -> f32 {
    ((quad_id + 1) as f32 * scale).min(1.0)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Default)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
enum PrimitiveKind {
    Shadow,
    #[default]
    Quad,
    Path,
    Underline,
    MonochromeSprite,
    SubpixelSprite,
    PolychromeSprite,
    Surface,
    NativeView,
    EffectLayer,
    BackdropBlur,
}

impl PrimitiveKind {
    /// The kind drawn last among primitives that share a draw order.
    const LAST: Self = Self::BackdropBlur;

    /// We guarantee that overlapping primitives are drawn in paint order.
    /// But, to improve GPU draw batching, the renderer sorts primitives that
    /// share a draw order by kind, then by atlas texture, and only then in
    /// paint order. So, a primitive can only share the draw order of the
    /// topmost primitive it overlaps if that primitive's kind is at most the
    /// one returned here. Otherwise, it needs a new draw order.
    fn max_shared_kind(self) -> Self {
        match self {
            Self::MonochromeSprite => Self::Underline,
            Self::SubpixelSprite => Self::MonochromeSprite,
            Self::PolychromeSprite => Self::SubpixelSprite,
            // A backdrop blur reads what is drawn before it, so it's drawn after every kind in
            // its draw order, and what it overlaps that's painted after it gets a later one.
            kind @ (Self::Shadow
            | Self::Quad
            | Self::Path
            | Self::Underline
            | Self::Surface
            | Self::NativeView
            | Self::EffectLayer
            | Self::BackdropBlur) => kind,
        }
    }
}

#[derive(Clone)]
pub(crate) enum PaintOperation {
    Primitive(Primitive),
    /// Carries the layer's bounds once it's known to have no nested layers.
    StartLayer(Option<LayerBounds>),
    EndLayer,
    StartEffectLayer,
    EndEffectLayer(LayerEffect),
}

#[derive(Clone)]
pub(crate) struct LayerBounds {
    bounds: Bounds<ScaledPixels>,
    max_kind: PrimitiveKind,
    max_shared_kind: PrimitiveKind,
}

#[derive(Clone)]
#[expect(missing_docs)]
pub enum Primitive {
    Shadow(Shadow),
    Quad(Quad),
    Path(PaintedPath),
    Underline(Underline),
    MonochromeSprite(MonochromeSprite),
    SubpixelSprite(SubpixelSprite),
    PolychromeSprite(PolychromeSprite),
    Surface(PaintSurface),
    NativeView(PaintNativeView),
    BackdropBlur(BackdropBlur),
}

#[expect(missing_docs)]
impl Primitive {
    fn kind(&self) -> PrimitiveKind {
        match self {
            Primitive::Shadow(_) => PrimitiveKind::Shadow,
            Primitive::Quad(_) => PrimitiveKind::Quad,
            Primitive::Path(_) => PrimitiveKind::Path,
            Primitive::Underline(_) => PrimitiveKind::Underline,
            Primitive::MonochromeSprite(_) => PrimitiveKind::MonochromeSprite,
            Primitive::SubpixelSprite(_) => PrimitiveKind::SubpixelSprite,
            Primitive::PolychromeSprite(_) => PrimitiveKind::PolychromeSprite,
            Primitive::Surface(_) => PrimitiveKind::Surface,
            Primitive::NativeView(_) => PrimitiveKind::NativeView,
            Primitive::BackdropBlur(_) => PrimitiveKind::BackdropBlur,
        }
    }

    pub fn bounds(&self) -> &Bounds<ScaledPixels> {
        match self {
            Primitive::Shadow(shadow) => &shadow.bounds,
            Primitive::Quad(quad) => &quad.bounds,
            Primitive::Path(path) => &path.bounds,
            Primitive::Underline(underline) => &underline.bounds,
            Primitive::MonochromeSprite(sprite) => &sprite.bounds,
            Primitive::SubpixelSprite(sprite) => &sprite.bounds,
            Primitive::PolychromeSprite(sprite) => &sprite.bounds,
            Primitive::Surface(surface) => &surface.bounds,
            Primitive::NativeView(native_view) => &native_view.bounds,
            Primitive::BackdropBlur(blur) => &blur.bounds,
        }
    }

    fn transformation(&self) -> TransformationMatrix {
        match self {
            Primitive::Shadow(shadow) => shadow.transformation,
            Primitive::Quad(quad) => quad.transformation,
            Primitive::Underline(underline) => underline.transformation,
            Primitive::MonochromeSprite(sprite) => sprite.transformation,
            Primitive::SubpixelSprite(sprite) => sprite.transformation,
            Primitive::PolychromeSprite(sprite) => sprite.transformation,
            Primitive::BackdropBlur(blur) => blur.transformation,
            // Paths are transformed before they're binned into tiles.
            Primitive::Path(_) | Primitive::Surface(_) | Primitive::NativeView(_) => {
                TransformationMatrix::unit()
            }
        }
    }

    fn clipped_bounds(&self) -> Bounds<ScaledPixels> {
        let bounds = self.transformation().transform_bounds(*self.bounds());
        let clipped_bounds = bounds.intersect(&self.content_mask().bounds);
        // A backdrop blur reads everything under its box, not only what it draws.
        if matches!(self, Primitive::BackdropBlur(_)) && !clipped_bounds.is_empty() {
            return bounds;
        }
        clipped_bounds
    }

    /// Its corner radii in the space of `clip`, where `shown`, what its mask leaves of it, has them.
    fn rounding(&self, shown: Bounds<ScaledPixels>, clip: &RoundedClip) -> Corners<ScaledPixels> {
        let whole = self.transformation().transform_bounds(*self.bounds()) == shown;
        if !whole || self.transformation() != clip.transformation {
            return Corners::default();
        }
        match self {
            Primitive::Quad(quad) => quad.corner_radii,
            Primitive::PolychromeSprite(image) => image.corner_radii,
            Primitive::BackdropBlur(blur) => blur.corner_radii,
            Primitive::Shadow(_)
            | Primitive::Path(_)
            | Primitive::Underline(_)
            | Primitive::MonochromeSprite(_)
            | Primitive::SubpixelSprite(_)
            | Primitive::Surface(_)
            | Primitive::NativeView(_) => Corners::default(),
        }
    }

    /// Multiplies its opacity, if it has one, and clips it to `mask`.
    fn fade(&mut self, opacity: f32, mask: &ContentMask<ScaledPixels>) {
        let content_mask = match self {
            Primitive::Shadow(shadow) => {
                shadow.color = shadow.color.opacity(opacity);
                &mut shadow.content_mask
            }
            Primitive::Quad(quad) => {
                quad.background = quad.background.opacity(opacity);
                quad.border_color = quad.border_color.opacity(opacity);
                &mut quad.content_mask
            }
            Primitive::Path(path) => {
                path.paint.color = path.paint.color.opacity(opacity);
                &mut path.paint.content_mask
            }
            Primitive::Underline(underline) => {
                underline.color = underline.color.opacity(opacity);
                &mut underline.content_mask
            }
            Primitive::MonochromeSprite(sprite) => {
                sprite.color = sprite.color.opacity(opacity);
                &mut sprite.content_mask
            }
            Primitive::SubpixelSprite(sprite) => {
                sprite.color = sprite.color.opacity(opacity);
                &mut sprite.content_mask
            }
            Primitive::PolychromeSprite(sprite) => {
                sprite.opacity *= opacity;
                &mut sprite.content_mask
            }
            Primitive::BackdropBlur(blur) => {
                blur.opacity *= opacity;
                &mut blur.content_mask
            }
            Primitive::Surface(surface) => &mut surface.content_mask,
            Primitive::NativeView(native_view) => &mut native_view.content_mask,
        };
        content_mask.bounds = content_mask.bounds.intersect(&mask.bounds);
    }

    pub fn content_mask(&self) -> &ContentMask<ScaledPixels> {
        match self {
            Primitive::Shadow(shadow) => &shadow.content_mask,
            Primitive::Quad(quad) => &quad.content_mask,
            Primitive::Path(path) => &path.paint.content_mask,
            Primitive::Underline(underline) => &underline.content_mask,
            Primitive::MonochromeSprite(sprite) => &sprite.content_mask,
            Primitive::SubpixelSprite(sprite) => &sprite.content_mask,
            Primitive::PolychromeSprite(sprite) => &sprite.content_mask,
            Primitive::Surface(surface) => &surface.content_mask,
            Primitive::NativeView(native_view) => &native_view.content_mask,
            Primitive::BackdropBlur(blur) => &blur.content_mask,
        }
    }
}

#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
struct BatchIterator<'a> {
    shadows_start: usize,
    shadows_iter: Peekable<slice::Iter<'a, Shadow>>,
    quads_start: usize,
    quads_iter: Peekable<slice::Iter<'a, Quad>>,
    paths_start: usize,
    paths_iter: Peekable<slice::Iter<'a, PaintedPath>>,
    underlines_start: usize,
    underlines_iter: Peekable<slice::Iter<'a, Underline>>,
    monochrome_sprites_start: usize,
    monochrome_sprites_iter: Peekable<slice::Iter<'a, MonochromeSprite>>,
    subpixel_sprites_start: usize,
    subpixel_sprites_iter: Peekable<slice::Iter<'a, SubpixelSprite>>,
    polychrome_sprites_start: usize,
    polychrome_sprites_iter: Peekable<slice::Iter<'a, PolychromeSprite>>,
    surfaces_start: usize,
    surfaces_iter: Peekable<slice::Iter<'a, PaintSurface>>,
    native_views_start: usize,
    native_views_iter: Peekable<slice::Iter<'a, PaintNativeView>>,
    effect_layers_start: usize,
    effect_layers_iter: Peekable<slice::Iter<'a, EffectLayer>>,
    backdrop_blurs_start: usize,
    backdrop_blurs_iter: Peekable<slice::Iter<'a, BackdropBlur>>,
}

impl<'a> Iterator for BatchIterator<'a> {
    type Item = PrimitiveBatch;

    fn next(&mut self) -> Option<Self::Item> {
        let mut orders_and_kinds = [
            (
                self.shadows_iter.peek().map(|s| s.order),
                PrimitiveKind::Shadow,
            ),
            (self.quads_iter.peek().map(|q| q.order), PrimitiveKind::Quad),
            (
                self.paths_iter.peek().map(|path| path.order),
                PrimitiveKind::Path,
            ),
            (
                self.underlines_iter.peek().map(|u| u.order),
                PrimitiveKind::Underline,
            ),
            (
                self.monochrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::MonochromeSprite,
            ),
            (
                self.subpixel_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::SubpixelSprite,
            ),
            (
                self.polychrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::PolychromeSprite,
            ),
            (
                self.surfaces_iter.peek().map(|s| s.order),
                PrimitiveKind::Surface,
            ),
            (
                self.native_views_iter
                    .peek()
                    .map(|native_view| native_view.order),
                PrimitiveKind::NativeView,
            ),
            (
                self.effect_layers_iter.peek().map(|layer| layer.order),
                PrimitiveKind::EffectLayer,
            ),
            (
                self.backdrop_blurs_iter.peek().map(|blur| blur.order),
                PrimitiveKind::BackdropBlur,
            ),
        ];
        orders_and_kinds.sort_by_key(|(order, kind)| (order.unwrap_or(u32::MAX), *kind));

        let first = orders_and_kinds[0];
        let second = orders_and_kinds[1];
        let (batch_kind, max_order_and_kind) = if first.0.is_some() {
            (first.1, (second.0.unwrap_or(u32::MAX), second.1))
        } else {
            return None;
        };

        match batch_kind {
            PrimitiveKind::Shadow => {
                let shadows_start = self.shadows_start;
                let mut shadows_end = shadows_start + 1;
                self.shadows_iter.next();
                while self
                    .shadows_iter
                    .next_if(|shadow| (shadow.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    shadows_end += 1;
                }
                self.shadows_start = shadows_end;
                Some(PrimitiveBatch::Shadows(shadows_start..shadows_end))
            }
            PrimitiveKind::Quad => {
                let quads_start = self.quads_start;
                let mut quads_end = quads_start + 1;
                self.quads_iter.next();
                while self
                    .quads_iter
                    .next_if(|quad| (quad.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    quads_end += 1;
                }
                self.quads_start = quads_end;
                Some(PrimitiveBatch::Quads(quads_start..quads_end))
            }
            PrimitiveKind::Path => {
                let paths_start = self.paths_start;
                let mut paths_end = paths_start + 1;
                self.paths_iter.next();
                while self
                    .paths_iter
                    .next_if(|path| (path.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    paths_end += 1;
                }
                self.paths_start = paths_end;
                Some(PrimitiveBatch::Paths(paths_start..paths_end))
            }
            PrimitiveKind::Underline => {
                let underlines_start = self.underlines_start;
                let mut underlines_end = underlines_start + 1;
                self.underlines_iter.next();
                while self
                    .underlines_iter
                    .next_if(|underline| (underline.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    underlines_end += 1;
                }
                self.underlines_start = underlines_end;
                Some(PrimitiveBatch::Underlines(underlines_start..underlines_end))
            }
            PrimitiveKind::MonochromeSprite => {
                let texture_id = self.monochrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.monochrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.monochrome_sprites_iter.next();
                while self
                    .monochrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.monochrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::MonochromeSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::SubpixelSprite => {
                let texture_id = self.subpixel_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.subpixel_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.subpixel_sprites_iter.next();
                while self
                    .subpixel_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.subpixel_sprites_start = sprites_end;
                Some(PrimitiveBatch::SubpixelSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::PolychromeSprite => {
                let texture_id = self.polychrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.polychrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.polychrome_sprites_iter.next();
                while self
                    .polychrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.polychrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::PolychromeSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::Surface => {
                let surfaces_start = self.surfaces_start;
                let mut surfaces_end = surfaces_start + 1;
                self.surfaces_iter.next();
                while self
                    .surfaces_iter
                    .next_if(|surface| (surface.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    surfaces_end += 1;
                }
                self.surfaces_start = surfaces_end;
                Some(PrimitiveBatch::Surfaces(surfaces_start..surfaces_end))
            }
            PrimitiveKind::NativeView => {
                let native_views_start = self.native_views_start;
                let mut native_views_end = native_views_start + 1;
                self.native_views_iter.next();
                while self
                    .native_views_iter
                    .next_if(|native_view| (native_view.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    native_views_end += 1;
                }
                self.native_views_start = native_views_end;
                Some(PrimitiveBatch::NativeViews(
                    native_views_start..native_views_end,
                ))
            }
            PrimitiveKind::EffectLayer => {
                let start = self.effect_layers_start;
                let mut end = start + 1;
                self.effect_layers_iter.next();
                while self
                    .effect_layers_iter
                    .next_if(|layer| (layer.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    end += 1;
                }
                self.effect_layers_start = end;
                Some(PrimitiveBatch::EffectLayers(start..end))
            }
            PrimitiveKind::BackdropBlur => {
                let start = self.backdrop_blurs_start;
                let mut end = start + 1;
                self.backdrop_blurs_iter.next();
                while self
                    .backdrop_blurs_iter
                    .next_if(|blur| (blur.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    end += 1;
                }
                self.backdrop_blurs_start = end;
                Some(PrimitiveBatch::BackdropBlurs(start..end))
            }
        }
    }
}

#[derive(Debug)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
#[allow(missing_docs)]
pub enum PrimitiveBatch {
    Shadows(Range<usize>),
    Quads(Range<usize>),
    Paths(Range<usize>),
    Underlines(Range<usize>),
    MonochromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    SubpixelSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    PolychromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    Surfaces(Range<usize>),
    NativeViews(Range<usize>),
    /// Drawn one at a time: each is filtered offscreen, then composited.
    EffectLayers(Range<usize>),
    /// Drawn one at a time: each reads what is drawn before it.
    BackdropBlurs(Range<usize>),
}

impl PrimitiveBatch {
    #[expect(missing_docs)]
    pub fn label(&self) -> String {
        match self {
            Self::Shadows(range) => format!("shadows ({})", range.len()),
            Self::Quads(range) => format!("quads ({})", range.len()),
            Self::Paths(range) => format!("paths ({})", range.len()),
            Self::Underlines(range) => format!("underlines ({})", range.len()),
            Self::MonochromeSprites { texture_id, range } => {
                format!(
                    "monochrome sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::SubpixelSprites { texture_id, range } => {
                format!(
                    "subpixel sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::PolychromeSprites { texture_id, range } => {
                format!(
                    "polychrome sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::Surfaces(range) => format!("surfaces ({})", range.len()),
            Self::NativeViews(range) => format!("native views ({})", range.len()),
            Self::EffectLayers(range) => format!("effect layers ({})", range.len()),
            Self::BackdropBlurs(range) => format!("backdrop blurs ({})", range.len()),
        }
    }
}

#[derive(Default, Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Quad {
    pub order: DrawOrder,
    pub border_style: BorderStyle,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub background: Background,
    pub border_color: Hsla,
    pub corner_radii: Corners<ScaledPixels>,
    pub border_widths: Edges<ScaledPixels>,
    /// Maps `bounds` and everything measured in them to device pixels. The
    /// content mask is already in device pixels.
    pub transformation: TransformationMatrix,
}

impl From<Quad> for Primitive {
    fn from(quad: Quad) -> Self {
        Primitive::Quad(quad)
    }
}

#[derive(Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Underline {
    pub order: DrawOrder,
    /// The requested thickness in device pixels, before `thickness` is rounded to whole device
    /// pixels. A wavy underline's period and amplitude scale with it, so the wave keeps its
    /// logical size at every scale factor.
    pub wave_thickness: ScaledPixels,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub thickness: ScaledPixels,
    pub wavy: PaddedBool32,
    pub transformation: TransformationMatrix,
}

impl From<Underline> for Primitive {
    fn from(underline: Underline) -> Self {
        Primitive::Underline(underline)
    }
}

#[derive(Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Shadow {
    pub order: DrawOrder,
    pub blur_radius: ScaledPixels,
    pub bounds: Bounds<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub shape_bounds: Bounds<ScaledPixels>,
    pub shape_corner_radii: Corners<ScaledPixels>,
    pub inset: PaddedBool32,
    pub pad: u32, // align to 8 bytes
    pub transformation: TransformationMatrix,
}

impl From<Shadow> for Primitive {
    fn from(shadow: Shadow) -> Self {
        Primitive::Shadow(shadow)
    }
}

/// Blurs what is drawn under a rounded box, like CSS `backdrop-filter: blur()`.
///
/// When the renderer reaches it in the drawing order, it reads what is already drawn within
/// the box's transformed bounds, blurs it with mirrored edges, as browsers do, and draws it
/// back within the box.
#[derive(Debug, Copy, Clone)]
pub struct BackdropBlur {
    #[expect(missing_docs)]
    pub order: DrawOrder,
    /// The Gaussian's standard deviation, in device pixels.
    pub blur_radius: ScaledPixels,
    /// The box, in the space `transformation` maps to device pixels.
    pub bounds: Bounds<ScaledPixels>,
    #[expect(missing_docs)]
    pub corner_radii: Corners<ScaledPixels>,
    /// Clips what the blur draws, not what it reads.
    pub content_mask: ContentMask<ScaledPixels>,
    #[expect(missing_docs)]
    pub transformation: TransformationMatrix,
    /// How much of the blur is drawn over what it blurs.
    pub opacity: f32,
}

impl From<BackdropBlur> for Primitive {
    fn from(blur: BackdropBlur) -> Self {
        Primitive::BackdropBlur(blur)
    }
}

/// What is done to an effect layer's content when it's composited.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct LayerEffect {
    /// The standard deviation of a Gaussian blur, in device pixels, like CSS
    /// `filter: blur()`. Zero for none.
    pub blur_radius: ScaledPixels,
    /// Recolors the layer, after its blur.
    pub color_filter: ColorFilter,
    /// How the layer, after its effect and opacity, blends with what's behind it.
    pub blend_mode: BlendMode,
    /// The opacity of the layer as a whole.
    pub opacity: f32,
    /// How far the layer is moved, in device pixels: by a fraction of one, for content drawn on
    /// whole pixels to show between them.
    pub offset: Point<ScaledPixels>,
    /// Clips the layer after its effect, in device pixels.
    pub content_mask: ContentMask<ScaledPixels>,
    /// Clips the layer after its effect to a rounded box too.
    pub clip: Option<RoundedClip>,
}

/// A rounded box that clips an effect layer, with antialiased edges.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct RoundedClip {
    /// The box, in the space `transformation` maps to device pixels.
    pub bounds: Bounds<ScaledPixels>,
    #[expect(missing_docs)]
    pub corner_radii: Corners<ScaledPixels>,
    /// Moves and scales the box. It doesn't turn or mirror it.
    pub transformation: TransformationMatrix,
}

impl RoundedClip {
    /// Whether any of a box in device pixels, itself rounded by `radii` (in the clip's space), is
    /// past the clip's rounded corners. It's taken to be within the clip's straight edges.
    fn cuts(&self, device: Bounds<ScaledPixels>, radii: Corners<ScaledPixels>) -> bool {
        if device.is_empty() {
            return false;
        }
        let [[scale_x, _], [_, scale_y]] = self.transformation.rotation_scale;
        let [x, y] = self.transformation.translation;
        let left = (device.left().0 - x) / scale_x - self.bounds.left().0;
        let right = self.bounds.right().0 - (device.right().0 - x) / scale_x;
        let top = (device.top().0 - y) / scale_y - self.bounds.top().0;
        let bottom = self.bounds.bottom().0 - (device.bottom().0 - y) / scale_y;
        let (clip, own) = (&self.corner_radii, &radii);
        [
            (left, top, clip.top_left, own.top_left),
            (right, top, clip.top_right, own.top_right),
            (right, bottom, clip.bottom_right, own.bottom_right),
            (left, bottom, clip.bottom_left, own.bottom_left),
        ]
        .into_iter()
        .any(|(x, y, ScaledPixels(radius), ScaledPixels(own))| {
            // From the center of the clip's arc to the furthest point of the box's.
            let own = own.min(radius);
            let (x, y) = ((radius - own - x).max(0.), (radius - own - y).max(0.));
            radius > 0. && x.hypot(y) + own > radius + 0.1
        })
    }

    /// The same primitive, clipped by rounding its own corners, if all of those the clip cuts are
    /// the clip's own. A backdrop blur can't be clipped another way, so it's always rounded.
    fn round(&self, primitive: &Primitive) -> Option<Primitive> {
        let unit = TransformationMatrix::unit();
        if let Primitive::Quad(quad) = primitive
            && quad.background.tag == BackgroundTag::Solid
            && quad.border_widths == Edges::default()
            && quad.corner_radii == Corners::default()
            && [quad.transformation, self.transformation] == [unit; 2]
        {
            // It's on whole pixels, so its edges can be a mask's: what shows is the part of the
            // clip's box in it.
            let bounds = quad.bounds.intersect(&quad.content_mask.bounds);
            return Some(Primitive::Quad(Quad {
                bounds: self.bounds,
                corner_radii: self.corner_radii,
                content_mask: ContentMask { bounds },
                ..*quad
            }));
        }
        let mut rounded = primitive.clone();
        let is_blur = matches!(rounded, Primitive::BackdropBlur(_));
        let (bounds, radii) = match &mut rounded {
            Primitive::Quad(quad) if quad.border_widths == Edges::default() => {
                (&mut quad.bounds, &mut quad.corner_radii)
            }
            Primitive::PolychromeSprite(image) => (&mut image.bounds, &mut image.corner_radii),
            Primitive::BackdropBlur(blur) => (&mut blur.bounds, &mut blur.corner_radii),
            // Those with a border, and what has no corners to round.
            Primitive::Quad(_)
            | Primitive::Shadow(_)
            | Primitive::Path(_)
            | Primitive::Underline(_)
            | Primitive::MonochromeSprite(_)
            | Primitive::SubpixelSprite(_)
            | Primitive::Surface(_)
            | Primitive::NativeView(_) => return None,
        };
        let within = bounds.intersect(&self.bounds);
        if primitive.transformation() != self.transformation || (within != *bounds && !is_blur) {
            return is_blur.then_some(rounded);
        }
        *bounds = within;
        let [left, right] = [
            within.left() == self.bounds.left(),
            within.right() == self.bounds.right(),
        ];
        let [top, bottom] = [
            within.top() == self.bounds.top(),
            within.bottom() == self.bounds.bottom(),
        ];
        // A corner ends at the middle of the box, so a larger one has to be all but straight there:
        // within half a pixel.
        let most = within.size.width.min(within.size.height).0 / 2.;
        let fits = |radius: f32| radius <= most || (radius - most).powi(2) <= radius;
        let clip = self.corner_radii;
        for (shared, own, ScaledPixels(radius)) in [
            (left && top, &mut radii.top_left, clip.top_left),
            (right && top, &mut radii.top_right, clip.top_right),
            (right && bottom, &mut radii.bottom_right, clip.bottom_right),
            (left && bottom, &mut radii.bottom_left, clip.bottom_left),
        ] {
            if shared && (fits(radius) || is_blur) {
                own.0 = own.0.max(radius);
            }
        }
        let shown = self.transformation.transform_bounds(within);
        (is_blur || !self.cuts(shown, *radii)).then_some(rounded)
    }
}

impl LayerEffect {
    /// How far it spreads what is painted in the layer.
    fn reach(&self) -> ScaledPixels {
        // A Gaussian is negligible past three standard deviations.
        let blur = (self.blur_radius.0 * 3.).ceil();
        let moved = self.offset != Point::default();
        ScaledPixels(blur + f32::from(u8::from(moved)))
    }

    /// Whether the layer is only faded, moved and clipped to `content_mask`.
    fn is_only_opacity(&self) -> bool {
        self.blur_radius.0 <= 0.
            && self.color_filter == ColorFilter::default()
            && self.blend_mode == BlendMode::Normal
            && self.clip.is_none()
    }
}

/// Primitives drawn into an offscreen texture, then filtered and composited as one. See
/// [`Scene::push_effect_layer`].
pub struct EffectLayer {
    #[expect(missing_docs)]
    pub order: DrawOrder,
    /// Where the effect reads and writes, in device pixels: what is painted in the layer and
    /// how far its blur spreads it, before `effect.content_mask` clips it.
    pub bounds: Bounds<ScaledPixels>,
    #[expect(missing_docs)]
    pub effect: LayerEffect,
    /// What is painted in the layer, positioned like the rest of the window.
    pub scene: Scene,
}

/// The style of a border.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[repr(C)]
pub enum BorderStyle {
    /// A solid border.
    #[default]
    Solid = 0,
    /// A dashed border.
    Dashed = 1,
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct MonochromeSprite {
    pub order: DrawOrder,
    pub animation: SpriteAnimationId,
    pub tile: AtlasTile,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub transformation: TransformationMatrix,
}

/// Refers to an animation of the scene a sprite is inserted into.
///
/// A single `u32` so it fits the sprite's existing padding and leaves the
/// instance layout unchanged on every backend; renderers ignore it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct SpriteAnimationId(u32);

impl SpriteAnimationId {
    /// No animation.
    pub const NONE: Self = Self(u32::MAX);
}

impl Default for SpriteAnimationId {
    fn default() -> Self {
        Self::NONE
    }
}

/// A [`TimedTransformation`] the window applies to a sprite right before
/// every present, so the scene can be presented again without being redrawn.
#[derive(Copy, Clone, Debug)]
pub(crate) struct SpriteAnimation {
    transformation: TimedTransformation,
    center: Point<Pixels>,
    scale_factor: f32,
    /// The transformation of the element the sprite is painted in.
    base_transformation: TransformationMatrix,
    base_color: Hsla,
    sprite_index: usize,
}

impl SpriteAnimation {
    pub(crate) fn new(
        transformation: TimedTransformation,
        center: Point<Pixels>,
        scale_factor: f32,
    ) -> Self {
        Self {
            transformation,
            center,
            scale_factor,
            base_transformation: TransformationMatrix::unit(),
            base_color: Hsla::default(),
            sprite_index: usize::MAX,
        }
    }

    /// Applies the animation's poses after `transformation`.
    pub(crate) fn after(mut self, transformation: TransformationMatrix) -> Self {
        self.base_transformation = transformation;
        self
    }
}

impl From<MonochromeSprite> for Primitive {
    fn from(sprite: MonochromeSprite) -> Self {
        Primitive::MonochromeSprite(sprite)
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct SubpixelSprite {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub tile: AtlasTile,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub transformation: TransformationMatrix,
}

impl From<SubpixelSprite> for Primitive {
    fn from(sprite: SubpixelSprite) -> Self {
        Primitive::SubpixelSprite(sprite)
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PolychromeSprite {
    pub order: DrawOrder,
    pub pad: u32,
    pub tile: AtlasTile,
    pub grayscale: PaddedBool32,
    pub opacity: f32,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub transformation: TransformationMatrix,
}

impl From<PolychromeSprite> for Primitive {
    fn from(sprite: PolychromeSprite) -> Self {
        Primitive::PolychromeSprite(sprite)
    }
}

#[derive(Clone, Debug)]
#[allow(missing_docs)]
pub struct PaintSurface {
    pub order: DrawOrder,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub image_buffer: objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>,
}

impl From<PaintSurface> for Primitive {
    fn from(surface: PaintSurface) -> Self {
        Primitive::Surface(surface)
    }
}

/// Identifies a [`crate::Hitbox`] within its window.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct HitboxId(u64);

impl HitboxId {
    pub(crate) const FIRST: Self = Self(0);

    pub(crate) fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }

    /// A placeholder for tests where the identity of the hitbox does not matter.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn placeholder() -> Self {
        Self::FIRST
    }
}

/// Identifies a [`crate::NativeView`] within its window.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct NativeViewId(u64);

impl NativeViewId {
    pub(crate) const FIRST: Self = Self(0);

    pub(crate) fn next(self) -> Self {
        Self(self.0 + 1)
    }

    /// Makes an ID for a test that needs one without a window to attach a view to.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(id: u64) -> Self {
        Self(id)
    }
}

/// Where a platform view shows through the scene.
///
/// The view sits beneath the window's rendered content, so the renderer
/// erases everything painted earlier within these bounds, and everything
/// painted later covers the view. The view is therefore treated as opaque.
#[derive(Clone, Copy, Debug)]
pub struct PaintNativeView {
    /// The view's position among the scene's other primitives.
    pub order: DrawOrder,
    /// The view these bounds belong to.
    pub id: NativeViewId,
    /// The hitbox that decides whether a mouse position reaches the view.
    pub hitbox_id: HitboxId,
    /// Where the view is laid out, before clipping.
    pub bounds: Bounds<ScaledPixels>,
    /// The clip applied to the view.
    pub content_mask: ContentMask<ScaledPixels>,
    /// The color to show where the view has not caught up with these bounds,
    /// or a transparent color for none.
    pub background: Hsla,
}

impl From<PaintNativeView> for Primitive {
    fn from(native_view: PaintNativeView) -> Self {
        Primitive::NativeView(native_view)
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PathPaint {
    /// The path's bounds, in device pixels.
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Background,
    pub even_odd: PaddedBool32,
    /// Whether the clip path fills by the even-odd rule.
    pub clip_even_odd: PaddedBool32,
    /// The clip path's curves, all of them, unbinned; none means no clip.
    pub clip_curve_start: u32,
    pub clip_curve_count: u32,
}

#[derive(Clone, Debug)]
#[expect(missing_docs)]
pub struct PaintedPath {
    order: DrawOrder,
    bounds: Bounds<ScaledPixels>,
    tiles: Rc<PathTiles>,
    paint: PathPaint,
    /// An SVG clip path's curves, in device pixels.
    clip: Option<Rc<[PathCurve]>>,
}

#[expect(missing_docs)]
impl PaintedPath {
    /// Bins `path` into tiles, to be filled with `color` within `content_mask`.
    pub fn new(
        path: Path,
        scale_factor: f32,
        content_mask: ContentMask<Pixels>,
        color: Background,
    ) -> Self {
        let content_mask = content_mask.scale(scale_factor);
        let mut tiles = path.bin(scale_factor);
        tiles.retain_visible(content_mask.bounds);
        let paint = PathPaint {
            bounds: tiles.bounds(),
            content_mask,
            color,
            even_odd: path.even_odd().into(),
            clip_even_odd: false.into(),
            clip_curve_start: 0,
            clip_curve_count: 0,
        };
        Self {
            order: 0,
            bounds: tiles.painted_bounds(),
            tiles: Rc::new(tiles),
            paint,
            clip: None,
        }
    }

    /// Lays the gradient out over `gradient_box` instead of the path's bounds, and paints only
    /// where `clip` covers (wgpu renderer only).
    pub(crate) fn with_svg_paint(
        mut self,
        gradient_box: Bounds<ScaledPixels>,
        clip: Option<&Path>,
        scale_factor: f32,
    ) -> Self {
        self.paint.bounds = gradient_box;
        if let Some(clip) = clip {
            self.paint.clip_even_odd = clip.even_odd().into();
            self.clip = Some(clip.scaled_curves(scale_factor).into());
        }
        self
    }

    pub fn tile_count(&self) -> usize {
        self.tiles.tiles().len()
    }

    pub fn append_to(
        &self,
        paints: &mut Vec<PathPaint>,
        curves: &mut Vec<PathCurve>,
        tiles: &mut Vec<PathTile>,
    ) {
        let paint_index = paints.len() as u32;
        let curve_start = curves.len() as u32;
        let mut paint = self.paint;
        curves.extend_from_slice(self.tiles.curves());
        if let Some(clip) = &self.clip {
            paint.clip_curve_start = curves.len() as u32;
            paint.clip_curve_count = clip.len() as u32;
            curves.extend_from_slice(clip);
        }
        paints.push(paint);
        tiles.extend(self.tiles.tiles().iter().map(|tile| PathTile {
            paint: paint_index,
            curve_start: curve_start + tile.curve_start,
            ..*tile
        }));
    }
}

impl From<PaintedPath> for Primitive {
    fn from(path: PaintedPath) -> Self {
        Primitive::Path(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{point, size};

    fn square(x: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(0.)),
            size: size(ScaledPixels(10.), ScaledPixels(10.)),
        }
    }

    fn quad(x: f32) -> Quad {
        Quad {
            bounds: square(x),
            content_mask: ContentMask { bounds: square(x) },
            ..Default::default()
        }
    }

    fn underline(x: f32) -> Underline {
        Underline {
            order: 0,
            wave_thickness: ScaledPixels(1.),
            bounds: square(x),
            content_mask: ContentMask { bounds: square(x) },
            color: Hsla::default(),
            thickness: ScaledPixels(1.),
            wavy: false.into(),
            transformation: TransformationMatrix::unit(),
        }
    }

    #[test]
    fn primitives_are_culled_by_their_transformed_bounds() {
        let moved = |x: f32| {
            TransformationMatrix::unit().translate(point(ScaledPixels(x), ScaledPixels(0.)))
        };
        let mut scene = Scene::default();
        // Moved into its content mask from outside it.
        scene.insert_primitive(Quad {
            content_mask: ContentMask { bounds: square(0.) },
            transformation: moved(-20.),
            ..quad(20.)
        });
        // Moved out of its content mask.
        scene.insert_primitive(Quad {
            transformation: moved(20.),
            ..quad(0.)
        });
        scene.finish();

        let kept = scene
            .quads
            .iter()
            .map(|quad| quad.bounds)
            .collect::<Vec<_>>();
        assert_eq!(kept, [square(20.)]);
    }

    #[test]
    fn a_backdrop_blur_is_drawn_over_what_its_box_covers_and_under_what_follows() {
        let mut scene = Scene::default();
        scene.insert_primitive(underline(0.));
        // Drawn after the underline it covers.
        scene.insert_primitive(quad(0.));
        // Clipped to a sliver beside the quad, it still reads what's under its whole box.
        let sliver = Bounds {
            origin: point(ScaledPixels(12.), ScaledPixels(0.)),
            size: size(ScaledPixels(3.), ScaledPixels(10.)),
        };
        scene.insert_primitive(BackdropBlur {
            order: 0,
            blur_radius: ScaledPixels(4.),
            bounds: square(5.),
            corner_radii: Corners::default(),
            content_mask: ContentMask { bounds: sliver },
            transformation: TransformationMatrix::unit(),
            opacity: 1.,
        });
        scene.insert_primitive(Quad {
            content_mask: ContentMask { bounds: sliver },
            ..quad(5.)
        });
        assert_eq!(
            batch_labels(&mut scene),
            [
                "underlines (1)",
                "quads (1)",
                "backdrop blurs (1)",
                "quads (1)"
            ]
        );
    }

    #[test]
    fn an_effect_layer_holds_what_is_painted_in_it_and_replays() {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(0.));
        scene.push_effect_layer();
        scene.insert_primitive(quad(0.));
        scene.insert_primitive(underline(20.));
        let everywhere = Bounds {
            origin: point(ScaledPixels(-100.), ScaledPixels(-100.)),
            size: size(ScaledPixels(300.), ScaledPixels(300.)),
        };
        scene.pop_effect_layer(LayerEffect {
            blur_radius: ScaledPixels(2.),
            color_filter: ColorFilter::default(),
            blend_mode: BlendMode::Normal,
            opacity: 0.5,
            offset: Point::default(),
            content_mask: ContentMask { bounds: everywhere },
            clip: None,
        });
        scene.insert_primitive(quad(5.));
        let labels = ["quads (1)", "effect layers (1)", "quads (1)"];
        assert_eq!(batch_labels(&mut scene), labels);
        let layer = &scene.effect_layers[0];
        assert_eq!(
            (layer.scene.quads.len(), layer.scene.underlines.len()),
            (1, 1)
        );
        // It reaches as far as its blur spreads what's painted in it.
        let reach = Bounds::from_corners(
            point(ScaledPixels(-6.), ScaledPixels(-6.)),
            point(ScaledPixels(36.), ScaledPixels(16.)),
        );
        assert_eq!(layer.bounds, reach);

        let mut replayed = Scene::default();
        replayed.replay(0..scene.len(), &scene);
        assert_eq!(batch_labels(&mut replayed), labels);
        assert_eq!(replayed.effect_layers[0].bounds, reach);
        assert_eq!(replayed.effect_layers[0].scene.underlines.len(), 1);
    }

    #[test]
    fn a_rounded_clip_takes_a_layer_only_for_what_it_cannot_round() {
        let bounds = |x, y, width, height| Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(y)),
            size: size(ScaledPixels(width), ScaledPixels(height)),
        };
        let clip = RoundedClip {
            bounds: bounds(0., 0., 100., 100.),
            corner_radii: Corners::all(ScaledPixels(20.)),
            transformation: TransformationMatrix::unit(),
        };
        let content_mask = ContentMask {
            bounds: clip.bounds,
        };
        let red = |bounds| Quad {
            bounds,
            content_mask: content_mask.clone(),
            background: crate::red().into(),
            ..quad(0.)
        };
        let line = |bounds| Underline {
            bounds,
            content_mask: content_mask.clone(),
            ..underline(0.)
        };
        let square = Corners::default();
        let cases: [(Primitive, &str, Corners<ScaledPixels>); 4] = [
            (red(bounds(10., 10., 80., 80.)).into(), "quads (1)", square),
            (
                red(bounds(0., 0., 50., 100.)).into(),
                "quads (1)",
                clip.corner_radii,
            ),
            (
                line(bounds(10., 10., 80., 2.)).into(),
                "underlines (1)",
                square,
            ),
            (
                line(bounds(0., 0., 80., 2.)).into(),
                "effect layers (1)",
                square,
            ),
        ];
        for (primitive, label, radii) in cases {
            let mut scene = Scene::default();
            scene.push_effect_layer();
            scene.insert_primitive(primitive);
            scene.pop_rounded_clip(0, clip, content_mask.clone());
            assert_eq!(batch_labels(&mut scene), [label]);
            assert!(scene.quads.iter().all(|quad| quad.corner_radii == radii));
        }
    }

    #[test]
    fn an_opacity_layer_is_kept_only_if_its_content_overlaps() {
        let red = |x| Quad {
            background: crate::red().into(),
            ..quad(x)
        };
        for (second, label) in [(20., "quads (2)"), (5., "effect layers (1)")] {
            let mut scene = Scene::default();
            scene.push_effect_layer();
            scene.insert_primitive(red(0.));
            scene.insert_primitive(red(second));
            scene.pop_effect_layer(LayerEffect {
                blur_radius: ScaledPixels(0.),
                color_filter: ColorFilter::default(),
                blend_mode: BlendMode::Normal,
                opacity: 0.5,
                offset: Point::default(),
                content_mask: ContentMask {
                    bounds: Bounds::from_corners(
                        point(ScaledPixels(0.), ScaledPixels(0.)),
                        point(ScaledPixels(100.), ScaledPixels(100.)),
                    ),
                },
                clip: None,
            });
            assert_eq!(batch_labels(&mut scene), [label]);
            let faded = crate::red().opacity(0.5).into();
            assert!(scene.quads.iter().all(|quad| quad.background == faded));

            let mut replayed = Scene::default();
            replayed.replay(0..scene.len(), &scene);
            assert_eq!(batch_labels(&mut replayed), [label]);
        }
    }

    fn batch_labels(scene: &mut Scene) -> Vec<String> {
        scene.finish();
        scene.batches().map(|batch| batch.label()).collect()
    }

    /// Whether each layer, in paint order, recorded its bounds for replay.
    fn recorded_layer_bounds(scene: &Scene) -> Vec<bool> {
        scene
            .paint_operations
            .iter()
            .filter_map(|operation| match operation {
                PaintOperation::StartLayer(bounds) => Some(bounds.is_some()),
                PaintOperation::Primitive(_)
                | PaintOperation::EndLayer
                | PaintOperation::StartEffectLayer
                | PaintOperation::EndEffectLayer(_) => None,
            })
            .collect()
    }

    fn draw_orders(scene: &Scene) -> [Vec<DrawOrder>; 3] {
        [
            scene.quads.iter().map(|quad| quad.order).collect(),
            scene
                .underlines
                .iter()
                .map(|underline| underline.order)
                .collect(),
            scene.native_views.iter().map(|view| view.order).collect(),
        ]
    }

    #[test]
    fn a_native_view_in_a_layer_is_covered_by_what_the_layer_paints_after_it() {
        let mut scene = Scene::default();
        scene.push_layer();
        scene.insert_primitive(quad(0.));
        scene.insert_primitive(PaintNativeView {
            order: 0,
            id: NativeViewId::for_test(1),
            hitbox_id: HitboxId::placeholder(),
            bounds: square(0.),
            content_mask: ContentMask { bounds: square(0.) },
            background: Hsla::default(),
        });
        scene.insert_primitive(quad(0.));
        // A quad beside the view shares nothing with it, so it isn't held back.
        scene.insert_primitive(quad(20.));
        scene.pop_layer();
        assert_eq!(
            batch_labels(&mut scene),
            ["quads (1)", "native views (1)", "quads (2)"]
        );
    }

    #[test]
    fn a_native_view_painted_twice_is_kept_where_it_was_painted_first() {
        let native_view = |hitbox_id: HitboxId, x: f32| PaintNativeView {
            order: 0,
            id: NativeViewId::for_test(1),
            hitbox_id,
            bounds: square(x),
            content_mask: ContentMask { bounds: square(x) },
            background: Hsla::default(),
        };
        let first_hitbox = HitboxId::placeholder();
        let second_hitbox = first_hitbox.next();
        let mut scene = Scene::default();
        // The quad can't be drawn with the underline it covers, so the first
        // occurrence, painted over both, is drawn after the second, which
        // overlaps nothing.
        scene.insert_primitive(underline(0.));
        scene.insert_primitive(quad(0.));
        scene.insert_primitive(native_view(first_hitbox, 0.));
        scene.insert_primitive(native_view(second_hitbox, 20.));
        scene.finish();

        let shown = scene
            .native_views
            .iter()
            .map(|native_view| native_view.bounds)
            .collect::<Vec<_>>();
        assert_eq!(shown, [square(0.)]);
    }

    #[test]
    fn layers_are_drawn_in_paint_order() {
        // A quad painted after a layer goes above it.
        let mut scene = Scene::default();
        scene.insert_primitive(quad(0.));
        scene.push_layer();
        scene.insert_primitive(underline(0.));
        scene.insert_primitive(underline(5.));
        scene.pop_layer();
        scene.insert_primitive(quad(5.));
        assert_eq!(
            batch_labels(&mut scene),
            ["quads (1)", "underlines (2)", "quads (1)"]
        );

        // A layer goes above the layer painted before it.
        let mut scene = Scene::default();
        scene.push_layer();
        scene.insert_primitive(underline(0.));
        scene.pop_layer();
        scene.push_layer();
        scene.insert_primitive(quad(5.));
        scene.pop_layer();
        assert_eq!(batch_labels(&mut scene), ["underlines (1)", "quads (1)"]);
    }

    #[test]
    fn nested_layers_are_drawn_above_their_parents() {
        // A layer has one draw order, so what it paints after a nested layer
        // still goes below that layer.
        let mut scene = Scene::default();
        scene.push_layer();
        scene.insert_primitive(underline(0.));
        scene.push_layer();
        scene.insert_primitive(quad(5.));
        scene.pop_layer();
        scene.insert_primitive(underline(5.));
        scene.pop_layer();
        assert_eq!(batch_labels(&mut scene), ["underlines (2)", "quads (1)"]);

        // The same holds when the nested layer shares its parent's order.
        let mut scene = Scene::default();
        scene.push_layer();
        scene.insert_primitive(quad(0.));
        scene.push_layer();
        scene.insert_primitive(quad(5.));
        scene.pop_layer();
        scene.insert_primitive(quad(8.));
        scene.pop_layer();
        assert_eq!(batch_labels(&mut scene), ["quads (3)"]);
        assert_eq!(
            scene
                .quads
                .iter()
                .map(|quad| quad.bounds)
                .collect::<Vec<_>>(),
            [square(0.), square(8.), square(5.)]
        );

        // A layer goes above the layers nested in the layer before it.
        let mut scene = Scene::default();
        scene.push_layer();
        scene.push_layer();
        scene.insert_primitive(underline(0.));
        scene.pop_layer();
        scene.pop_layer();
        scene.push_layer();
        scene.insert_primitive(quad(5.));
        scene.pop_layer();
        assert_eq!(batch_labels(&mut scene), ["underlines (1)", "quads (1)"]);
    }

    #[test]
    fn replayed_layers_preserve_batching_across_frames() {
        let mut first = Scene::default();
        first.insert_primitive(quad(0.));
        // Flat layer (fast path on replay).
        first.push_layer();
        first.insert_primitive(underline(0.));
        first.insert_primitive(underline(5.));
        first.pop_layer();
        // Empty layer.
        first.push_layer();
        first.pop_layer();
        // Nested layer (fallback path on replay).
        first.push_layer();
        first.insert_primitive(underline(0.));
        first.push_layer();
        first.insert_primitive(quad(5.));
        first.pop_layer();
        first.insert_primitive(underline(5.));
        first.pop_layer();
        // Layer with a native view (fallback path on replay).
        first.push_layer();
        first.insert_primitive(quad(0.));
        first.insert_primitive(PaintNativeView {
            order: 0,
            id: NativeViewId::for_test(1),
            hitbox_id: HitboxId::placeholder(),
            bounds: square(0.),
            content_mask: ContentMask { bounds: square(0.) },
            background: Hsla::default(),
        });
        first.insert_primitive(quad(0.));
        first.pop_layer();

        // Only layers without nested layers or native views record their
        // bounds, which is what lets replay take the fast path.
        let flat_layers = [true, false, false, true, false];
        assert_eq!(recorded_layer_bounds(&first), flat_layers);

        let expected = batch_labels(&mut first);

        // Replay twice in a row to verify repeated replays preserve batching.
        let mut second = Scene::default();
        second.replay(0..first.len(), &first);
        assert_eq!(recorded_layer_bounds(&second), flat_layers);
        assert_eq!(batch_labels(&mut second), expected);
        assert_eq!(draw_orders(&second), draw_orders(&first));

        let mut third = Scene::default();
        third.replay(0..second.len(), &second);
        assert_eq!(recorded_layer_bounds(&third), flat_layers);
        assert_eq!(batch_labels(&mut third), expected);
        assert_eq!(draw_orders(&third), draw_orders(&first));

        // Replaying a flat layer inside an already-open layer falls back cleanly.
        let mut nested = Scene::default();
        nested.push_layer();
        nested.replay(0..first.len(), &first);
        nested.pop_layer();
        nested.finish();
        assert_eq!(nested.quads.len(), first.quads.len());
        assert_eq!(nested.underlines.len(), first.underlines.len());
        assert_eq!(nested.native_views.len(), first.native_views.len());
    }
}
