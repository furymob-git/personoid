# ADR 0003 — Inference is an external, swappable plane

- Status: accepted
- Date: 2026-12-24

## Context

Text generation, STT and TTS can run locally (llama.cpp, Ollama, LM Studio,
whisper.cpp, piper) or online (Cerebras, OpenAI, OpenRouter, any hosted
endpoint). Users may have AMD, NVIDIA or no GPU. The runtime must not contain
ML backends, and the same human must work with any of them.

## Decision

All inference is reached through traits (`Llm`, and later `Transcriber`,
`Synthesizer`) whose default adapter speaks the OpenAI-compatible HTTP API.
Configuration has two tiers — `chat` (conversation) and `utility` (nightly
memory promotion) — each pointing to a provider. Local, hosted and mock
providers are configuration, not code paths. The runtime itself never performs
inference.

For local deployments we document and benchmark `llama-server` on AMD (ROCm or
Vulkan) and NVIDIA (CUDA). A deterministic mock provider exists so the whole
stack runs and tests offline.

## Consequences

- Adding a provider is usually a TOML edit (base URL, model, key env var).
- Memory and identity stay local even with a remote provider; only prompt text
  leaves the machine.
- Prompt stability matters for KV-cache hits: the identity block comes first,
  memory and history after.
- Voice will need streaming adapters for STT/TTS and a local VAD for barge-in;
  it reuses the same pattern.
