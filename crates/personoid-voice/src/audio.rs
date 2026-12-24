//! Audio primitives: 16 kHz mono PCM in `f32`, PCM16 conversion and a tiny
//! WAV encoder so STT providers receive a plain WAV file without extra deps.

/// Default input sample rate for the voice pipeline.
pub const INPUT_SAMPLE_RATE: u32 = 16_000;

/// Mono PCM audio in `f32` samples in `[-1, 1]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Pcm {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

impl Pcm {
    pub fn new(sample_rate: u32, samples: Vec<f32>) -> Self {
        Self {
            sample_rate,
            samples,
        }
    }

    pub fn duration_ms(&self) -> u32 {
        if self.sample_rate == 0 {
            0
        } else {
            (self.samples.len() as u64 * 1000 / u64::from(self.sample_rate)) as u32
        }
    }
}

/// Encode mono `f32` samples as 16-bit little-endian PCM bytes.
pub fn f32_to_pcm16(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        let value = (clamped * i16::MAX as f32).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Decode 16-bit little-endian PCM bytes to `f32` samples.
pub fn pcm16_to_f32(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(2)
        .map(|chunk| f32::from(i16::from_le_bytes([chunk[0], chunk[1]])) / i16::MAX as f32)
        .collect()
}

/// Encode mono `f32` audio as a complete RIFF/WAVE file (PCM16).
pub fn encode_wav(pcm: &Pcm) -> Vec<u8> {
    let data = f32_to_pcm16(&pcm.samples);
    encode_wav_bytes(&data, pcm.sample_rate)
}

/// Wrap raw PCM16 mono little-endian bytes in a WAV container.
pub fn encode_wav_bytes(pcm16: &[u8], sample_rate: u32) -> Vec<u8> {
    let data_len = pcm16.len() as u32;
    let mut out = Vec::with_capacity(44 + pcm16.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm16);
    out
}

/// Parse a WAV file produced by [`encode_wav_bytes`] into a [`Pcm`].
/// Supports 16-bit PCM mono; returns `None` for other layouts.
pub fn decode_wav(wav: &[u8]) -> Option<Pcm> {
    if wav.len() < 44 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12usize;
    let mut sample_rate = 0u32;
    let mut data: Option<&[u8]> = None;
    while offset + 8 <= wav.len() {
        let id = &wav[offset..offset + 4];
        let size = u32::from_le_bytes([
            wav[offset + 4],
            wav[offset + 5],
            wav[offset + 6],
            wav[offset + 7],
        ]) as usize;
        let body_start = offset + 8;
        let body_end = (body_start + size).min(wav.len());
        match id {
            b"fmt " if body_end >= body_start + 16 => {
                let format = u16::from_le_bytes([wav[body_start], wav[body_start + 1]]);
                let channels = u16::from_le_bytes([wav[body_start + 2], wav[body_start + 3]]);
                let rate = u32::from_le_bytes([
                    wav[body_start + 4],
                    wav[body_start + 5],
                    wav[body_start + 6],
                    wav[body_start + 7],
                ]);
                let bits = u16::from_le_bytes([wav[body_start + 14], wav[body_start + 15]]);
                if format != 1 || channels != 1 || bits != 16 {
                    return None;
                }
                sample_rate = rate;
            }
            b"data" => {
                data = Some(&wav[body_start..body_end]);
            }
            _ => {}
        }
        offset = body_start + size + (size & 1);
    }
    let data = data?;
    if sample_rate == 0 {
        return None;
    }
    Some(Pcm::new(sample_rate, pcm16_to_f32(data)))
}

/// Generate a sine tone in `f32` (useful for VAD and voice tests).
pub fn sine_tone(freq_hz: f32, sample_rate: u32, duration_ms: u32, amplitude: f32) -> Vec<f32> {
    let count = (u64::from(sample_rate) * u64::from(duration_ms) / 1000) as usize;
    (0..count)
        .map(|i| {
            let t = i as f32 / sample_rate as f32;
            (std::f32::consts::TAU * freq_hz * t).sin() * amplitude
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_roundtrip_preserves_duration_and_samples() {
        let pcm = Pcm::new(16_000, sine_tone(440.0, 16_000, 250, 0.5));
        let wav = encode_wav(&pcm);
        let decoded = decode_wav(&wav).expect("valid wav");
        assert_eq!(decoded.sample_rate, 16_000);
        assert!((decoded.duration_ms() as i64 - 250).abs() <= 1);
        assert_eq!(decoded.samples.len(), pcm.samples.len());
        let error: f32 = decoded
            .samples
            .iter()
            .zip(pcm.samples.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(error < 1e-3, "max sample error {error}");
    }

    #[test]
    fn rejects_non_wav_bytes() {
        assert!(decode_wav(b"not a wav file at all").is_none());
    }

    #[test]
    fn pcm16_roundtrip() {
        let samples = vec![0.0, 0.5, -0.5, 1.0, -1.0];
        let bytes = f32_to_pcm16(&samples);
        let back = pcm16_to_f32(&bytes);
        assert_eq!(back.len(), samples.len());
        assert!((back[1] - 0.5).abs() < 1e-3);
    }
}
