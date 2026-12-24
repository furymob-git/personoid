# Voice

Real-time speech is optional and lives in `personoid-voice`. The runtime owns
the timing-critical, deterministic parts — voice activity detection (VAD),
endpointing, barge-in detection, sentence chunking and latency measurement —
and talks to speech models through OpenAI-compatible HTTP endpoints (or
deterministic mocks). No ML runtime is embedded in this repository.

```
16 kHz mono PCM frames
        │
        ▼
UtteranceRecorder (adaptive RMS VAD, 300 ms pre-roll)
        │  endpointed utterance
        ▼
Transcriber ── POST /audio/transcriptions (WAV multipart)
        │  transcript
        ▼
Human turn (memory + mood + LLM, as in text)
        │  reply
        ▼
split_sentences ──► Synthesizer per sentence ──► AudioChunk stream
                     POST /audio/speech (WAV)        │
                                                     ▼
                                        caller plays chunks

while playing: microphone frames ──► BargeIn detector ──► SpeechStart
                                                     ──► stop playback, listen
```

## Pipeline pieces

- **`audio`** — `Pcm` (mono `f32`), PCM16 conversion and a small WAV
  encoder/decoder. Input is 16 kHz mono.
- **`vad`** — `EnergyVad`: adaptive noise-floor RMS detector with configurable
  speech threshold, start delay, minimum speech duration and trailing silence.
  Behind the `Vad` trait, so an ONNX Silero VAD can replace it without touching
  the pipeline.
- **`pipeline::UtteranceRecorder`** — streaming input: feed arbitrary-sized
  chunks with `push_samples` (or fixed frames with `push_frame`); it returns
  endpointed utterances including pre-roll so the first syllable is not cut.
- **`stt`** — `Transcriber` trait, `MockTranscriber` (scripted/fallback) and
  `OpenAiTranscriber` (`POST {base}/audio/transcriptions`, multipart WAV).
- **`tts`** — `Synthesizer` trait, `MockSynthesizer` and `OpenAiSynthesizer`
  (`POST {base}/audio/speech`, WAV response). `VoicePipeline::respond`
  synthesizes sentence by sentence and records the time to the first chunk;
  callers that want to start playback sooner can iterate `split_sentences` and
  call `synthesize_sentence` themselves.
- **`pipeline::BargeIn`** — feed microphone frames while the human is
  speaking; it fires once on `VadEvent::SpeechStart` so the caller can cancel
  playback and return to listening.
- **`pipeline::VoicePipeline`** — builds STT/TTS from `config.toml`, applies
  the human's `[voice]` (`voice_id`, `speed`) to every TTS request, and runs a
  complete turn returning transcript, reply, WAV chunks and timings.

Audio transport (microphone capture, speaker playback, WebRTC) is intentionally
outside the crate: the same pipeline runs on a desktop process, a WebSocket
bridge or a phone adapter.

## Configuration

Missing sections fall back to deterministic mocks, like the chat tier:

```toml
[voice.stt]
provider = "openai-compat"
base_url = "http://127.0.0.1:8081/v1"
model = "whisper-large-v3-turbo"
language = "en"
# api_key_env = "PERSONOID_STT_API_KEY"

[voice.tts]
provider = "openai-compat"
base_url = "http://127.0.0.1:8082/v1"
model = "kokoro"
# api_key_env = "PERSONOID_TTS_API_KEY"
```

Any endpoint implementing the OpenAI audio API works: whisper.cpp server,
faster-whisper server, OpenAI, and local TTS servers such as Kokoro, Piper
HTTP wrappers or OpenAI speech. Voice identity comes from each human's
`identity.toml`:

```toml
voice = { engine = "piper", voice_id = "en_US-amy-medium", speed = 1.05, pitch = 0.05 }
```

When `voice_id` is empty the provider's configured default voice is used.

## HTTP endpoint

`personoid serve` exposes an end-to-end voice turn:

```
POST /api/humans/{id}/conversation/{peer}/voice
Content-Type: audio/wav
Body: 16 kHz mono PCM16 WAV, up to 60 seconds (max request body 4 MB)
```

The audio is verified with the VAD (silence is rejected with `400` before any
model call), transcribed, passed through a normal `Human::turn_with_embedder`
call (memory, mood, relationship, pacing), then synthesized sentence by
sentence. Response:

```json
{
  "transcript": "do you remember my cat?",
  "reply": "yeah i remember, i have a black cat named Pixel",
  "metrics": {
    "stt_ms": 148.2,
    "think_ms": 612.4,
    "tts_first_chunk_ms": 102.1,
    "tts_total_ms": 381.0,
    "time_to_first_audio_ms": 862.7,
    "total_ms": 1141.4,
    "chunks": 2
  },
  "audio": [
    {
      "text": "yeah i remember, i have a black cat named Pixel",
      "mime": "audio/wav",
      "sample_rate": 24000,
      "duration_ms": 1720,
      "wav_base64": "UklGR..."
    }
  ]
}
```

The turn is stored in memory and logged exactly like a text turn; user and
assistant messages, mood, life and memory events are broadcast on `/api/events`.

## Latency budget

M7 targets **p50 end-of-speech to first playable audio below 1 s** on the
reference setups. The harness measures every stage:

```sh
# Mock providers + simulated local provider latencies
cargo run -p pn-cli -- bench voice --turns 20 --stt-ms 250 --tts-ms 120

# Real endpoints: configure [voice.stt] and [voice.tts], then
cargo run -p pn-cli -- bench voice --turns 20
```

Measured on the development machine (debug build, mock STT/TTS with simulated
250 ms STT and 120 ms first-chunk TTS, mock chat):

| Metric                     | Value    |
| -------------------------- | -------- |
| Time to first audio p50    | 401.0 ms |
| Time to first audio p95    | 405.5 ms |
| STT p50                    | 263.1 ms |
| Reply (memory + LLM) p50   | 4.4 ms   |
| First TTS chunk p50        | 132.3 ms |
| Budget (p50 < 1000 ms)     | pass     |

Without simulated provider latency the runtime overhead itself is ~2.2 ms p50
on the same machine.

The benchmark reports provider names and never hides their latency. Real
whisper/LLM/TTS numbers on AMD (ROCm/Vulkan) and NVIDIA (CUDA) hardware belong
to spike B; they depend on the model and GPU, not on this repository (which
has no inference runtime). Record them with the command above when running a
reference setup.

## Current limits

- The LLM trait is non-streaming: the reply is complete before the first TTS
  request. Time-to-first-audio therefore includes the full reply generation
  time. When token streaming is added to `Llm`, sentence synthesis can start as
  soon as the first sentence is complete — the pipeline is already chunked for
  that.
- Speech-to-text is utterance-level streaming: audio streams into the VAD and
  is uploaded once at the end of the utterance. Token-level streaming STT
  depends on provider-specific WebSocket protocols.
- `EnergyVad` is cheap and deterministic but less robust than a neural VAD in
  very noisy rooms; implement `Vad` with Silero ONNX to swap it.
- There is no microphone/speaker transport or browser voice UI yet. The
  `POST .../voice` endpoint and the library are the stable contract; a
  `demo/voice/` playground belongs to a later drop.
