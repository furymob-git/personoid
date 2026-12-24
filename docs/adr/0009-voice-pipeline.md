# ADR 0009 — Voice pipeline: frame-level VAD in-process, STT/TTS over HTTP

- Status: accepted
- Date: 2026-12-24

## Context

M7 targets real-time voice with a p50 under 1 s from end of speech to first
playable audio, barge-in while the human speaks, per-human voice identity, and
local/online interchangeability. The repository contains no ML runtime and
speech models range from whisper.cpp and Piper to hosted APIs.

## Decision

1. **VAD runs in-process in pure Rust.** The default `EnergyVad` is an adaptive
   RMS detector consuming 20 ms frames (16 kHz mono PCM) with a 300 ms
   pre-roll, start delay, minimum speech duration and trailing-silence
   endpointing. It sits behind the `Vad` trait so an ONNX Silero detector can
   replace it later. Barge-in reuses the same VAD: while assistant audio is
   playing, a `SpeechStart` event fires the interruption once and stops
   playback.
2. **STT and TTS are HTTP providers behind traits.** `OpenAiTranscriber` calls
   `POST {base}/audio/transcriptions` with a WAV multipart upload;
   `OpenAiSynthesizer` calls `POST {base}/audio/speech` expecting WAV. Missing
   config falls back to deterministic mocks, consistent with the chat tier.
3. **TTS is streaming at sentence granularity.** Reply text is split into
   sentences/breath-sized chunks; each chunk is synthesized and returned as
   soon as it is ready, so playback can begin before the whole reply exists.
   `VoicePipeline::respond` reports `tts_first_chunk_ms` and
   `time_to_first_audio_ms`.
4. **Audio transport is a thin `cpal` layer inside `personoid-voice`.** The
   library exposes `Microphone` (downmix + linear resample to 16 kHz, 20 ms
   frames) and `Speaker` (resample and queue WAV chunks, clear on barge-in)
   while the pipeline itself stays hardware-agnostic and testable without
   audio devices. The terminal client (`personoid voice`) runs the live loop;
   the server also exposes a WAV-in/JSON-out endpoint for remote clients and
   tests. Other transports (WebRTC, browser, phone bridge) can reuse the same
   pipeline primitives.
5. **Per-human voice comes from `identity.toml`** (`voice.voice_id`,
   `voice.speed`); the pipeline applies them to each TTS request.
6. **Latency is measured, not assumed.** `personoid bench voice` runs complete
   turns through the pipeline and reports p50/p95 per stage and the 1 s budget.
   Mock providers can simulate provider latency; real endpoints are used
   whenever `[voice.stt]`/`[voice.tts]` are configured.

## Consequences

- No new native or ONNX dependency for the default path; VAD is deterministic
  and fast enough for barge-in on any machine.
- Energy VAD is less robust than a neural VAD in noisy rooms; swapping the
  `Vad` implementation is the designed escape hatch.
- STT is utterance-streaming (audio streams into the VAD, one transcription
  request per utterance), not token-streaming; provider-specific WebSocket STT
  protocols can be added behind `Transcriber` later.
- Because `Llm` is still non-streaming, the reply is fully generated before
  TTS starts. Token streaming can be added without changing the TTS contract;
  sentence synthesis already starts at the first chunk.
- Real AMD/NVIDIA hardware numbers remain spike B: this repository measures
  the runtime overhead and the full pipeline against configured endpoints, not
  the latency of a specific speech model.
