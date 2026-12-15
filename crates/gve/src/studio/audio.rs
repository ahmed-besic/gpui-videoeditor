//! The soundtrack: mixed in the background exactly like an export's (every frame's audio nodes
//! through `media::mix_samples`), then played on the default output device in step with the
//! transport. Without an output device Studio is silent; nothing else changes.

use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

use anyhow::{Context as _, Result, bail};
use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};

use crate::{
    js::{Meta, Scene},
    media::{self, AudioEvent},
    render,
};

/// The mix's rate; it's interleaved stereo.
const MIX_RATE: f64 = 48_000.0;

/// What the device callback plays.
#[derive(Default)]
struct Deck {
    mix: Arc<Vec<f32>>,
    /// Read position in mix frames; fractional when the device runs at another rate.
    position: f64,
    playing: bool,
}

pub struct Audio {
    deck: Arc<Mutex<Deck>>,
    remix: Sender<()>,
    _stream: cpal::Stream,
}

impl Audio {
    /// Opens the default output device; `None` (after saying why) when there isn't one.
    pub fn open(scene: &Path) -> Option<Self> {
        let deck = Arc::new(Mutex::new(Deck::default()));
        let stream = match open_stream(deck.clone()) {
            Ok(stream) => stream,
            Err(e) => {
                eprintln!("studio: no audio output ({e:#}); playing silently");
                return None;
            }
        };
        let (remix, requests) = mpsc::channel();
        let (scene, mixer_deck) = (scene.to_path_buf(), deck.clone());
        thread::Builder::new()
            .name("gve-studio-audio".into())
            .spawn(move || mixer(&scene, &requests, &mixer_deck))
            .ok()?;
        Some(Self {
            deck,
            remix,
            _stream: stream,
        })
    }

    /// Mixes the scene again (after it loads); the mix is reused if its audio didn't change.
    pub fn remix(&self) {
        let _ = self.remix.send(());
    }

    pub fn play(&self, t: f64) {
        let mut deck = lock(&self.deck);
        deck.position = t * MIX_RATE;
        deck.playing = true;
    }

    pub fn pause(&self) {
        lock(&self.deck).playing = false;
    }
}

/// The callback never panics while holding the lock, but a poisoned deck is still a valid one.
fn lock(deck: &Mutex<Deck>) -> MutexGuard<'_, Deck> {
    deck.lock().unwrap_or_else(PoisonError::into_inner)
}

fn open_stream(deck: Arc<Mutex<Deck>>) -> Result<cpal::Stream> {
    let device = cpal::default_host()
        .default_output_device()
        .context("no output device")?;
    let supported = device.default_output_config()?;
    let config = supported.config();
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => output::<f32>(&device, config, deck),
        cpal::SampleFormat::I16 => output::<i16>(&device, config, deck),
        cpal::SampleFormat::I32 => output::<i32>(&device, config, deck),
        cpal::SampleFormat::U16 => output::<u16>(&device, config, deck),
        format => bail!("unsupported sample format {format}"),
    }?;
    stream.play()?;
    Ok(stream)
}

fn output<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    deck: Arc<Mutex<Deck>>,
) -> Result<cpal::Stream> {
    let channels = usize::from(config.channels);
    let step = MIX_RATE / f64::from(config.sample_rate);
    let callback = move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
        let mut deck = lock(&deck);
        let Deck {
            mix,
            position,
            playing,
        } = &mut *deck;
        for frame in out.chunks_mut(channels) {
            let [left, right] = if *playing {
                *position += step;
                sample_at(mix, *position - step)
            } else {
                [0.0; 2]
            };
            for (channel, sample) in frame.iter_mut().enumerate() {
                let value = match (channels, channel) {
                    (1, _) => (left + right) / 2.0,
                    (_, 0) => left,
                    (_, 1) => right,
                    _ => 0.0,
                };
                *sample = T::from_sample(value);
            }
        }
    };
    let on_error = |e| eprintln!("studio: audio output error: {e}");
    Ok(device.build_output_stream(config, callback, on_error, None)?)
}

/// The stereo sample at fractional mix frame `position`, linearly interpolated; silence outside.
fn sample_at(mix: &[f32], position: f64) -> [f32; 2] {
    let at = |i: usize| match mix.get(2 * i..2 * i + 2) {
        Some(&[left, right]) => [left, right],
        _ => [0.0; 2],
    };
    let (i, fraction) = (position as usize, position.fract() as f32);
    let ([l0, r0], [l1, r1]) = (at(i), at(i + 1));
    [l0 + (l1 - l0) * fraction, r0 + (r1 - r0) * fraction]
}

/// Runs on its own thread with its own copy of the scene: walking every frame's audio nodes
/// would otherwise hold up rendering.
fn mixer(scene: &Path, requests: &Receiver<()>, deck: &Mutex<Deck>) {
    let mut mixed = None;
    while requests.recv().is_ok() {
        // Saves that arrived meanwhile need only one mix.
        while requests.try_recv().is_ok() {}
        let result = soundtrack(scene).and_then(|(meta, events)| {
            let key = fingerprint(meta, &events);
            if mixed != Some(key) {
                let mix = media::mix_samples(&events, meta.fps, meta.duration)?;
                lock(deck).mix = Arc::new(mix);
                mixed = Some(key);
            }
            Ok(())
        });
        if let Err(e) = result {
            eprintln!("studio: audio mix failed ({e:#}); keeping the previous mix");
        }
    }
}

/// Every frame's audio nodes, like an export collects them.
fn soundtrack(path: &Path) -> Result<(Meta, Vec<AudioEvent>)> {
    let scene = Scene::load(path)?;
    let project = render::project_dir(&path.to_string_lossy()).to_path_buf();
    let mut events = Vec::new();
    for index in 0..scene.meta.total_frames() {
        let tree = scene.frame(f64::from(index) / scene.meta.fps)?;
        media::collect_audio(&tree, index, &project, &mut events)?;
    }
    Ok((scene.meta, events))
}

/// Identifies a mix: the events, the timeline, and the source files' modification times.
fn fingerprint(meta: Meta, events: &[AudioEvent]) -> u64 {
    let mut hasher = DefaultHasher::new();
    (meta.fps.to_bits(), meta.duration.to_bits()).hash(&mut hasher);
    for event in events {
        let AudioEvent {
            frame,
            key,
            src,
            time,
            rate,
            volume,
        } = event;
        (
            frame,
            key,
            src,
            time.to_bits(),
            rate.to_bits(),
            volume.to_bits(),
        )
            .hash(&mut hasher);
        fs::metadata(src)
            .and_then(|m| m.modified())
            .ok()
            .hash(&mut hasher);
    }
    hasher.finish()
}
