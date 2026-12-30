//! The frames drawn so far at the preview's size, packed in memory. The render thread draws them
//! ahead; the window shows them without waiting for it.
//!
//! A picture is kept under a digest of the node tree it draws. After a save, a frame whose tree
//! is still the same is ready again without drawing it, and a changed one can't find its old
//! picture: what's shown is always the scene as it was last loaded.

use std::{
    collections::{HashMap, HashSet},
    fmt::{self, Write as _},
    hash::{DefaultHasher, Hasher as _},
    ops::{Range, RangeInclusive},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::Result;
use gpui::{BgraImage, ImageFrame, RenderImage};

use super::worker::Track;
use crate::tree::{Element, Kind, Node};

/// The most memory the packed pictures take: over 20 s of video at the default window's size
/// (0.1 to 0.4 MB a frame), and 7 s or more at full 1080p.
pub const ROOM: usize = 256 << 20;

pub struct Ready {
    /// By frame of the scene as last loaded; None until the frame is drawn or recognized.
    frames: Vec<Option<Slot>>,
    pictures: HashMap<u64, Kept>,
    /// The bytes its pictures may take.
    room: usize,
}

/// What a frame of the scene turned out to be.
#[derive(Clone)]
enum Slot {
    /// Ready while `pictures` has the digest.
    Drawn { digest: u64, tracks: Vec<Track> },
    /// Why it can't be drawn.
    Failed(String),
}

struct Kept {
    picture: Arc<Picture>,
    /// The last frame that showed it, to know which pictures are far from the playhead.
    frame: u32,
}

/// A ready frame: its picture and the sequences it's in.
pub type Shown = (Arc<Picture>, Vec<Track>);

pub fn lock(ready: &Mutex<Ready>) -> MutexGuard<'_, Ready> {
    ready.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Ready {
    pub fn new(room: usize) -> Self {
        Self {
            frames: Vec::new(),
            pictures: HashMap::new(),
            room,
        }
    }

    /// The scene (re)loaded with `frames` frames: none is ready until its tree is compared. The
    /// pictures stay for that, unless they were drawn at another size or with other assets.
    pub fn restart(&mut self, frames: u32, keep_pictures: bool) {
        self.frames = vec![None; frames as usize];
        if !keep_pictures {
            self.pictures.clear();
        }
    }

    pub fn has_picture(&self, digest: u64) -> bool {
        self.pictures.contains_key(&digest)
    }

    pub fn is_ready(&self, frame: u32) -> bool {
        match self.frames.get(frame as usize) {
            Some(Some(Slot::Drawn { digest, .. })) => self.has_picture(*digest),
            Some(Some(Slot::Failed(_))) => true,
            _ => false,
        }
    }

    /// The nearest frame that isn't ready at or after `from`, going round to the start.
    pub fn next_missing(&self, from: u32) -> Option<u32> {
        let total = self.frames.len() as u32;
        (from..total)
            .chain(0..from.min(total))
            .find(|&i| !self.is_ready(i))
    }

    /// The last ready frame in `range`, or why it can't be drawn.
    pub fn latest(&self, range: RangeInclusive<u32>) -> Option<(u32, Result<Shown, String>)> {
        range.rev().find_map(|i| {
            let slot = self.frames.get(i as usize)?.as_ref()?;
            Some((
                i,
                match slot {
                    Slot::Drawn { digest, tracks } => {
                        Ok((self.pictures.get(digest)?.picture.clone(), tracks.clone()))
                    }
                    Slot::Failed(error) => Err(error.clone()),
                },
            ))
        })
    }

    /// Frame `frame` shows the picture `digest`: `drawn`, or one that's kept already. When there's
    /// no more room, the pictures a save replaced go, then those furthest ahead of `playhead`
    /// (just behind it is the furthest). False if that's this one, so there's no use in drawing
    /// further ones.
    pub fn add(
        &mut self,
        frame: u32,
        digest: u64,
        tracks: Vec<Track>,
        drawn: Option<Picture>,
        playhead: u32,
    ) -> bool {
        if let Some(picture) = drawn {
            let picture = Arc::new(picture);
            self.pictures.insert(digest, Kept { picture, frame });
        } else if let Some(kept) = self.pictures.get_mut(&digest) {
            kept.frame = frame;
        }
        self.frames[frame as usize] = Some(Slot::Drawn { digest, tracks });
        let total = self.frames.len() as u32;
        while self.bytes() > self.room {
            let least = self.pictures.iter().max_by_key(|(digest, kept)| {
                let replaced = match self.frames.get(kept.frame as usize) {
                    Some(Some(Slot::Drawn { digest: now, .. })) => now != *digest,
                    Some(None) => false,
                    // It throws now, or the video ends before it.
                    Some(Some(Slot::Failed(_))) | None => true,
                };
                let ahead = (kept.frame + total - playhead % total) % total;
                (replaced, ahead)
            });
            let Some(least) = least.map(|(digest, _)| *digest) else {
                break;
            };
            self.pictures.remove(&least);
        }
        self.has_picture(digest)
    }

    /// Every frame is ready: the pictures none of them shows, from before a save, can go.
    pub fn forget_old(&mut self) {
        let shown: HashSet<u64> = self
            .frames
            .iter()
            .filter_map(|slot| match slot {
                Some(Slot::Drawn { digest, .. }) => Some(*digest),
                _ => None,
            })
            .collect();
        self.pictures.retain(|digest, _| shown.contains(digest));
    }

    /// Frame `frame` can't be drawn: the window says why while the playhead is there.
    pub fn fail(&mut self, frame: u32, error: String) {
        self.frames[frame as usize] = Some(Slot::Failed(error));
    }

    fn bytes(&self) -> usize {
        self.pictures.values().map(|k| k.picture.bytes()).sum()
    }

    /// The stretches of ready frames, for the timeline.
    pub fn spans(&self) -> Vec<Range<u32>> {
        let mut spans: Vec<Range<u32>> = Vec::new();
        for i in (0..self.frames.len() as u32).filter(|&i| self.is_ready(i)) {
            match spans.last_mut() {
                Some(span) if span.end == i => span.end += 1,
                _ => spans.push(i..i + 1),
            }
        }
        spans
    }
}

/// A frame's pixels, LZ4-packed: about a tenth of the memory, unpacked in a millisecond or two.
pub struct Picture {
    width: u32,
    height: u32,
    packed: Vec<u8>,
}

impl Picture {
    pub fn pack(image: &RenderImage) -> Self {
        let size = image.size(0);
        Self {
            width: size.width.0 as u32,
            height: size.height.0 as u32,
            packed: lz4_flex::block::compress(image.as_bytes(0).unwrap_or_default()),
        }
    }

    pub fn bytes(&self) -> usize {
        self.packed.len()
    }

    pub fn unpack(&self) -> Result<RenderImage> {
        let size = self.width as usize * self.height as usize * 4;
        let pixels = lz4_flex::block::decompress(&self.packed, size)?;
        BgraImage::from_bgra(self.width, self.height, pixels).map(image)
    }
}

/// A drawn frame as the window shows it.
pub fn image(image: BgraImage) -> RenderImage {
    RenderImage::from_frames([ImageFrame {
        image,
        delay: Duration::ZERO,
    }])
}

/// A digest of everything in `tree` that a still frame shows or names: not when its sequences
/// start and end, nor its audio, which move on while the picture stays the same.
pub fn digest(tree: &Node) -> u64 {
    struct Hash(DefaultHasher);
    impl fmt::Write for Hash {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0.write(s.as_bytes());
            Ok(())
        }
    }
    fn write(node: &Node, hash: &mut Hash) -> fmt::Result {
        let Node::Element(Element {
            kind,
            class,
            style,
            id,
            children,
            source: _,
        }) = node
        else {
            return write!(hash, "{node:?}");
        };
        match kind {
            Kind::Audio { .. } => return write!(hash, "audio"),
            Kind::Sequence { .. } => write!(hash, "sequence")?,
            kind => write!(hash, "{kind:?}")?,
        }
        write!(hash, "{class:?}{style:?}{id:?}[")?;
        for child in children {
            write(child, hash)?;
        }
        write!(hash, "]")
    }
    let mut hash = Hash(DefaultHasher::new());
    // Writing to a hasher can't fail.
    let _ = write(tree, &mut hash);
    hash.0.finish()
}
