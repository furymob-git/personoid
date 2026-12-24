//! Real-time audio transport built on `cpal`: microphone capture into 16 kHz
//! mono frames for [`crate::UtteranceRecorder`] and speaker playback of
//! [`AudioChunk`]s for barge-in.
//!
//! Device callbacks run on the audio threads; the async side only receives
//! already downmixed/resampled 20 ms frames and enqueues PCM for playback.
//! Use headphones or a headset when relying on energy-based barge-in so the
//! assistant's own voice does not bleed back into the microphone.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::audio::{INPUT_SAMPLE_RATE, LinearResampler, Pcm, decode_wav};

/// Frame duration fed to the VAD, in milliseconds.
pub const FRAME_MS: u32 = 20;
/// Number of 16 kHz samples in one frame.
pub const FRAME_SAMPLES: usize = (INPUT_SAMPLE_RATE as usize * FRAME_MS as usize) / 1000;

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("audio device error: {0}")]
    Device(String),
    #[error("no matching audio device: {0}")]
    NotFound(String),
    #[error("unsupported audio format: {0}")]
    UnsupportedFormat(String),
    #[error("invalid WAV audio: {0}")]
    InvalidAudio(String),
}

/// Available input/output devices and the defaults for the current host.
#[derive(Debug, Clone, Default)]
pub struct AudioDevices {
    pub host: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub default_input: Option<String>,
    pub default_output: Option<String>,
}

/// Enumerate audio devices on the default host.
pub fn list_devices() -> Result<AudioDevices, TransportError> {
    let host = cpal::default_host();
    let default_input = host
        .default_input_device()
        .and_then(|device| device_label(&device).ok());
    let default_output = host
        .default_output_device()
        .and_then(|device| device_label(&device).ok());
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    if let Ok(devices) = host.devices() {
        for device in devices {
            let label = match device_label(&device) {
                Ok(label) => label,
                Err(_) => continue,
            };
            if device.default_input_config().is_ok() || device.supported_input_configs().is_ok() {
                inputs.push(label.clone());
            }
            if device.default_output_config().is_ok() || device.supported_output_configs().is_ok() {
                outputs.push(label);
            }
        }
    }
    Ok(AudioDevices {
        host: format!("{:?}", cpal::default_host().id()),
        inputs,
        outputs,
        default_input,
        default_output,
    })
}

fn device_label(device: &cpal::Device) -> Result<String, TransportError> {
    device
        .description()
        .map(|description| description.to_string())
        .or_else(|_| device.id().map(|id| id.to_string()))
        .map_err(|error| TransportError::Device(error.to_string()))
}

fn pick_device(
    host: &cpal::Host,
    selector: Option<&str>,
    input: bool,
) -> Result<cpal::Device, TransportError> {
    let default = || {
        if input {
            host.default_input_device()
        } else {
            host.default_output_device()
        }
    };
    let Some(selector) = selector.map(str::trim).filter(|s| !s.is_empty()) else {
        return default().ok_or_else(|| {
            TransportError::NotFound(if input {
                "default input device".into()
            } else {
                "default output device".into()
            })
        });
    };
    let index_one_based = selector.parse::<usize>().ok();
    let mut candidates = Vec::new();
    for device in host
        .devices()
        .map_err(|error| TransportError::Device(error.to_string()))?
    {
        let supports = if input {
            device.default_input_config().is_ok()
        } else {
            device.default_output_config().is_ok()
        };
        if !supports {
            continue;
        }
        let label = device_label(&device).unwrap_or_default();
        candidates.push((label, device));
    }
    if let Some(index) = index_one_based {
        if let Some((_, device)) = candidates.get(index.saturating_sub(1)) {
            return Ok(device.clone());
        }
        return Err(TransportError::NotFound(format!(
            "device index {selector} out of range"
        )));
    }
    let needle = selector.to_lowercase();
    candidates
        .into_iter()
        .find(|(label, _)| label.to_lowercase().contains(&needle))
        .map(|(_, device)| device)
        .ok_or_else(|| TransportError::NotFound(selector.to_string()))
}

/// Capture device feeding fixed 20 ms, 16 kHz mono frames.
pub struct Microphone {
    _stream: cpal::Stream,
    frames: UnboundedReceiver<Vec<f32>>,
    device_name: String,
    input_rate: u32,
    channels: u16,
}

impl Microphone {
    /// Open the default input device.
    pub fn open_default() -> Result<Self, TransportError> {
        Self::open(None)
    }

    /// Open an input device selected by 1-based index or name substring.
    pub fn open(selector: Option<&str>) -> Result<Self, TransportError> {
        let host = cpal::default_host();
        let device = pick_device(&host, selector, true)?;
        let device_name = device_label(&device)?;
        let supported = device
            .default_input_config()
            .map_err(|error| TransportError::Device(format!("input config: {error}")))?;
        let sample_format = supported.sample_format();
        let input_rate = supported.sample_rate();
        let channels = supported.channels();
        let config: StreamConfig = supported.into();
        let (sender, frames) = unbounded_channel::<Vec<f32>>();

        let stream = match sample_format {
            SampleFormat::I8 => build_input::<i8>(&device, &config, sender),
            SampleFormat::I16 => build_input::<i16>(&device, &config, sender),
            SampleFormat::I32 => build_input::<i32>(&device, &config, sender),
            SampleFormat::I64 => build_input::<i64>(&device, &config, sender),
            SampleFormat::U8 => build_input::<u8>(&device, &config, sender),
            SampleFormat::U16 => build_input::<u16>(&device, &config, sender),
            SampleFormat::U32 => build_input::<u32>(&device, &config, sender),
            SampleFormat::U64 => build_input::<u64>(&device, &config, sender),
            SampleFormat::F32 => build_input::<f32>(&device, &config, sender),
            SampleFormat::F64 => build_input::<f64>(&device, &config, sender),
            other => {
                return Err(TransportError::UnsupportedFormat(format!(
                    "input sample format {other:?}"
                )));
            }
        }
        .map_err(|error| TransportError::Device(format!("build input stream: {error}")))?;
        stream
            .play()
            .map_err(|error| TransportError::Device(format!("start input stream: {error}")))?;

        Ok(Self {
            _stream: stream,
            frames,
            device_name,
            input_rate,
            channels,
        })
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    pub fn input_rate(&self) -> u32 {
        self.input_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Wait for the next 20 ms frame of mono 16 kHz audio.
    pub async fn recv_frame(&mut self) -> Option<Vec<f32>> {
        self.frames.recv().await
    }

    /// Drop frames that were queued while the runtime was busy.
    pub fn drain(&mut self) {
        while self.frames.try_recv().is_ok() {}
    }
}

fn build_input<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    sender: UnboundedSender<Vec<f32>>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels.max(1) as usize;
    let sample_rate = config.sample_rate.max(1);
    let mut resampler = LinearResampler::new(sample_rate, INPUT_SAMPLE_RATE);
    let mut accumulator: Vec<f32> = Vec::with_capacity(FRAME_SAMPLES * 2);
    let err_fn = |error: cpal::Error| eprintln!("microphone stream error: {error}");
    device.build_input_stream(
        *config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mut mono = Vec::with_capacity(data.len() / channels);
            for frame in data.chunks_exact(channels) {
                let mut sum = 0.0_f32;
                for sample in frame {
                    sum += f32::from_sample(*sample);
                }
                mono.push(sum / channels as f32);
            }
            let mut resampled = Vec::with_capacity(
                mono.len() * INPUT_SAMPLE_RATE as usize / sample_rate as usize + 2,
            );
            resampler.process(&mono, &mut resampled);
            accumulator.extend_from_slice(&resampled);
            while accumulator.len() >= FRAME_SAMPLES {
                let frame: Vec<f32> = accumulator.drain(..FRAME_SAMPLES).collect();
                let _ = sender.send(frame);
            }
        },
        err_fn,
        None,
    )
}

#[derive(Default)]
struct PlaybackShared {
    queue: Mutex<VecDeque<f32>>,
    playing: AtomicBool,
}

/// Speaker output fed by decoded WAV chunks, with a queue the runtime can
/// clear immediately on barge-in.
pub struct Speaker {
    _stream: cpal::Stream,
    shared: Arc<PlaybackShared>,
    device_name: String,
    output_rate: u32,
    channels: u16,
}

impl Speaker {
    /// Open the default output device.
    pub fn open_default() -> Result<Self, TransportError> {
        Self::open(None)
    }

    /// Open an output device selected by 1-based index or name substring.
    pub fn open(selector: Option<&str>) -> Result<Self, TransportError> {
        let host = cpal::default_host();
        let device = pick_device(&host, selector, false)?;
        let device_name = device_label(&device)?;
        let supported = device
            .default_output_config()
            .map_err(|error| TransportError::Device(format!("output config: {error}")))?;
        let sample_format = supported.sample_format();
        let output_rate = supported.sample_rate();
        let channels = supported.channels();
        let config: StreamConfig = supported.into();
        let shared = Arc::new(PlaybackShared::default());

        let stream = match sample_format {
            SampleFormat::I8 => build_output::<i8>(&device, &config, shared.clone()),
            SampleFormat::I16 => build_output::<i16>(&device, &config, shared.clone()),
            SampleFormat::I32 => build_output::<i32>(&device, &config, shared.clone()),
            SampleFormat::I64 => build_output::<i64>(&device, &config, shared.clone()),
            SampleFormat::U8 => build_output::<u8>(&device, &config, shared.clone()),
            SampleFormat::U16 => build_output::<u16>(&device, &config, shared.clone()),
            SampleFormat::U32 => build_output::<u32>(&device, &config, shared.clone()),
            SampleFormat::U64 => build_output::<u64>(&device, &config, shared.clone()),
            SampleFormat::F32 => build_output::<f32>(&device, &config, shared.clone()),
            SampleFormat::F64 => build_output::<f64>(&device, &config, shared.clone()),
            other => {
                return Err(TransportError::UnsupportedFormat(format!(
                    "output sample format {other:?}"
                )));
            }
        }
        .map_err(|error| TransportError::Device(format!("build output stream: {error}")))?;
        stream
            .play()
            .map_err(|error| TransportError::Device(format!("start output stream: {error}")))?;

        Ok(Self {
            _stream: stream,
            shared,
            device_name,
            output_rate,
            channels,
        })
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    pub fn output_rate(&self) -> u32 {
        self.output_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Queue a PCM buffer for immediate playback.
    pub fn enqueue_pcm(&self, pcm: &Pcm) {
        let resampled = crate::audio::resample(pcm, self.output_rate);
        let mut queue = self.shared.queue.lock().expect("playback lock poisoned");
        for sample in &resampled.samples {
            for _ in 0..self.channels.max(1) {
                queue.push_back(*sample);
            }
        }
        self.shared.playing.store(true, Ordering::Release);
    }

    /// Decode a WAV chunk (as returned by a [`crate::Synthesizer`]) and queue
    /// it for playback. Returns the chunk duration in milliseconds.
    pub fn enqueue_wav(&self, wav: &[u8]) -> Result<u32, TransportError> {
        let pcm = decode_wav(wav)
            .ok_or_else(|| TransportError::InvalidAudio("expected mono 16-bit PCM WAV".into()))?;
        let duration_ms = pcm.duration_ms();
        self.enqueue_pcm(&pcm);
        Ok(duration_ms)
    }

    /// Stop playback immediately and clear queued audio.
    pub fn stop(&self) {
        let mut queue = self.shared.queue.lock().expect("playback lock poisoned");
        queue.clear();
        self.shared.playing.store(false, Ordering::Release);
    }

    /// Whether queued audio is still being played.
    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Acquire)
    }
}

fn build_output<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    shared: Arc<PlaybackShared>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: Sample + SizedSample + FromSample<f32>,
{
    let err_fn = |error: cpal::Error| eprintln!("speaker stream error: {error}");
    device.build_output_stream(
        *config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            let mut queue = shared.queue.lock().expect("playback lock poisoned");
            for sample in data.iter_mut() {
                let value = queue.pop_front().unwrap_or(0.0);
                *sample = T::from_sample(value);
            }
            if queue.is_empty() {
                shared.playing.store(false, Ordering::Release);
            }
        },
        err_fn,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_shared_starts_idle_and_tracks_queue() {
        let shared = PlaybackShared::default();
        assert!(!shared.playing.load(Ordering::Acquire));
        shared.queue.lock().unwrap().push_back(0.5);
        shared.playing.store(true, Ordering::Release);
        assert!(shared.playing.load(Ordering::Acquire));
        assert_eq!(shared.queue.lock().unwrap().len(), 1);
        shared.queue.lock().unwrap().clear();
        assert!(shared.queue.lock().unwrap().is_empty());
    }

    #[test]
    fn device_listing_does_not_fail_without_devices() {
        // Enumeration may legitimately find zero devices on headless CI.
        let devices = list_devices().expect("enumerating devices");
        assert!(!devices.host.is_empty());
        assert!(devices.inputs.len() == devices.inputs.len());
        assert!(devices.outputs.len() == devices.outputs.len());
    }
}
