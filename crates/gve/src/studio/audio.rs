//! The soundtrack: mixed in the background exactly like an export's (every frame's audio nodes
//! through `media::mix_samples`), then played on the default output device in step with the
//! transport. Without an output device Studio is silent; nothing else changes.

use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

use anyhow::{Context as _, Result, bail};
use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};

use crate::{
    js::Meta,
    media::{self, AudioEvent},
    render,
    watched::stamp,
};

/// The mix's rate; it's interleaved stereo.
const MIX_RATE: f64 = 48_000.0;

/// How often the mix's source files are checked for changes.
const POLL: Duration = Duration::from_secs(1);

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
/// would otherwise hold up rendering. It also mixes again when a source file changes: the render
/// thread only knows those in the frames it drew.
fn mixer(scene: &Path, requests: &Receiver<()>, deck: &Mutex<Deck>) {
    let mut walked = Err(String::new());
    let mut mixed = None;
    loop {
        match requests.recv_timeout(POLL) {
            Ok(()) => {
                // Saves that arrived meanwhile need only one mix.
                while requests.try_recv().is_ok() {}
                let walk = render::audio_events(scene).map_err(|e| format!("{e:#}"));
                // The scene's own error, once however often it reloads; the previous mix stays.
                if let Err(error) = &walk
                    && walked.as_ref().err() != Some(error)
                {
                    eprintln!("studio: {error}");
                }
                walked = walk;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let Ok((meta, events)) = &walked else {
            continue;
        };
        let key = fingerprint(*meta, events);
        if mixed == Some(key) {
            continue;
        }
        mixed = Some(key);
        match media::mix_samples(events, meta.fps, meta.duration) {
            Ok((mix, _)) => lock(deck).mix = Arc::new(mix),
            Err(e) => eprintln!("studio: audio mix failed ({e:#}); keeping the previous mix"),
        }
    }
}

/// Identifies a mix: the events, the timeline, and the source files' stamps.
fn fingerprint(meta: Meta, events: &[AudioEvent]) -> u64 {
    let mut hasher = DefaultHasher::new();
    let mut sources = HashSet::new();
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
        if sources.insert(src) {
            stamp(src).hash(&mut hasher);
        }
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use std::{process::Command, time::Instant};

    use super::*;

    #[test]
    fn should_mix_again_when_only_a_sound_changes() {
        // Given a mixed scene with a sound
        let dir = std::env::temp_dir().join(format!("gve-studio-remix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let scene = dir.join("scene.tsx");
        let src = r#"export const meta = { width: 64, height: 64, fps: 10, duration: 1 }
export default () => <audio src="beep.wav" />"#;
        std::fs::write(&scene, src).unwrap();
        let beep = |level: &str| {
            let source = format!("aevalsrc={level}|{level}:d=1:s=48000");
            let made = Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i", &source])
                .arg(dir.join("beep.wav"))
                .status();
            assert!(made.unwrap().success());
        };
        let deck = Arc::new(Mutex::new(Deck::default()));
        let wait_for = |level: f32| {
            let start = Instant::now();
            loop {
                let sample = lock(&deck).mix.get(48_000).copied();
                if sample.is_some_and(|s| (s - level).abs() < 0.01) {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "{sample:?} isn't {level}");
                thread::sleep(Duration::from_millis(10));
            }
        };
        beep("0.1");
        let (remix, requests) = mpsc::channel();
        let (path, mixed) = (scene.clone(), deck.clone());
        let thread = thread::spawn(move || mixer(&path, &requests, &mixed));
        remix.send(()).unwrap();
        wait_for(0.1);

        // When the sound is replaced and the scene doesn't load again
        beep("0.3");

        // Then the mix has the new one
        wait_for(0.3);

        drop(remix);
        thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
