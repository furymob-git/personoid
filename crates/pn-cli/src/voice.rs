//! Real-time microphone/speaker voice client for the terminal.
//!
//! The microphone feeds fixed 20 ms frames into the VAD continuously. Each
//! endpointed utterance goes through STT, a normal `Human` turn and
//! sentence-chunked TTS; audio chunks are enqueued on the speaker as they are
//! synthesized. While the human is speaking, microphone frames are fed to the
//! barge-in detector: user speech clears the playback queue, cancels the turn
//! synthesis and starts listening again without losing the utterance onset.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use personoid::{LlmRouter, Workspace};
use personoid_serve::state::real_now;
use personoid_voice::{
    AudioChunk, FRAME_MS, FRAME_SAMPLES, Microphone, Pcm, Speaker, UtteranceRecorder,
    VoicePipeline, encode_wav, list_devices, sine_tone, split_sentences,
};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use tokio::time::interval;

const HISTORY_FRAMES: usize = 25;

enum LiveEvent {
    Transcript(String),
    Reply(String),
    Audio(AudioChunk),
    Done {
        first_audio_ms: f64,
        total_ms: f64,
        stt_ms: f64,
        think_ms: f64,
        tts_ms: f64,
        chunks: usize,
    },
    Error(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Listening,
    Thinking,
    Speaking,
}

fn elapsed_ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

pub struct VoiceArgs<'a> {
    pub human: Option<&'a str>,
    pub peer: &'a str,
    pub list_devices: bool,
    pub probe: bool,
    pub input_device: Option<&'a str>,
    pub output_device: Option<&'a str>,
    pub max_turns: Option<usize>,
}

pub async fn cmd_voice(workspace: &Workspace, args: VoiceArgs<'_>) -> Result<()> {
    let VoiceArgs {
        human: human_id,
        peer: peer_id,
        list_devices: list,
        probe,
        input_device,
        output_device,
        max_turns,
    } = args;
    if list {
        print_devices()?;
        return Ok(());
    }
    if probe {
        return probe_audio(input_device, output_device).await;
    }
    let Some(human_id) = human_id else {
        print_devices()?;
        println!(
            "\nUsage: personoid voice <human> --as <peer> [--input-device <index|name>] [--output-device <index|name>] [--max-turns N]"
        );
        return Ok(());
    };

    let config = workspace.config()?;
    let router = LlmRouter::from_config(&config)?;
    let peer = workspace.peers()?.resolve(peer_id);
    let human = workspace.open_human(human_id, real_now())?;
    let identity = human.identity.clone();
    let pipeline =
        VoicePipeline::from_config(&config, &identity.voice).context("configure voice pipeline")?;
    let mut mic = Microphone::open(input_device).context("open microphone")?;
    let speaker = Speaker::open(output_device).context("open speaker")?;
    let human = Arc::new(Mutex::new(human));

    println!(
        "{} — {} · presence {} · mood {}",
        identity.name,
        local_summary(&identity.bio),
        human
            .try_lock()
            .map(|h| h.life().presence.as_str().to_string())
            .unwrap_or_default(),
        human
            .try_lock()
            .map(|h| h.mood().label().to_string())
            .unwrap_or_default(),
    );
    println!(
        "providers: chat {} · stt {} · tts {}",
        router.chat.name(),
        pipeline.transcriber_name(),
        pipeline.synthesizer_name()
    );
    println!(
        "input: {} ({} Hz, {} ch → 16 kHz mono) · output: {} ({} Hz, {} ch)",
        mic.device_name(),
        mic.input_rate(),
        mic.channels(),
        speaker.device_name(),
        speaker.output_rate(),
        speaker.channels()
    );
    println!(
        "listening… speak naturally, pause to finish. Talk over {} to interrupt. Ctrl+C quits.\n",
        identity.name
    );

    let mut stage = Stage::Listening;
    let mut recorder = pipeline.recorder();
    let mut barge = pipeline.barge_in();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<LiveEvent>();
    let mut task: Option<JoinHandle<()>> = None;
    let mut task_done = false;
    let mut history: VecDeque<Vec<f32>> = VecDeque::with_capacity(HISTORY_FRAMES + 1);
    let mut turns = 0usize;
    let mut ticker = interval(Duration::from_millis(25));
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        if max_turns.is_some_and(|limit| turns >= limit) {
            println!("[{turns} turn(s) completed]");
            break;
        }
        tokio::select! {
            _ = &mut ctrl_c => {
                println!("\nstopping");
                speaker.stop();
                if let Some(handle) = task.take() {
                    handle.abort();
                }
                break;
            }
            maybe_frame = mic.recv_frame() => {
                let Some(frame) = maybe_frame else {
                    anyhow::bail!("microphone stream closed");
                };
                history.push_back(frame.clone());
                if history.len() > HISTORY_FRAMES {
                    history.pop_front();
                }
                match stage {
                    Stage::Listening => {
                        if let Some(utterance) = recorder.push_frame(&frame) {
                            recorder.reset();
                            stage = Stage::Thinking;
                            task_done = false;
                            let pipeline = pipeline.clone();
                            let human = human.clone();
                            let chat = router.chat.clone();
                            let embedding = router.embedding.clone();
                            let settings = config.runtime.clone();
                            let peer = peer.clone();
                            let tx = event_tx.clone();
                            task = Some(tokio::spawn(async move {
                                let started = Instant::now();
                                let stt_started = Instant::now();
                                let transcript = match pipeline.transcribe(&utterance.pcm).await {
                                    Ok(transcript) => transcript,
                                    Err(error) => {
                                        let _ = tx.send(LiveEvent::Error(format!("stt: {error}")));
                                        return;
                                    }
                                };
                                let stt_ms = elapsed_ms(stt_started);
                                let _ = tx.send(LiveEvent::Transcript(transcript.text.clone()));

                                let think_started = Instant::now();
                                let turn = {
                                    let mut guard = human.lock().await;
                                    guard
                                        .turn_with_embedder(
                                            chat.as_ref(),
                                            embedding.as_deref(),
                                            &peer,
                                            &transcript.text,
                                            real_now(),
                                            &settings,
                                        )
                                        .await
                                };
                                let think_ms = elapsed_ms(think_started);
                                let turn = match turn {
                                    Ok(turn) => turn,
                                    Err(error) => {
                                        let _ = tx.send(LiveEvent::Error(format!("turn: {error}")));
                                        return;
                                    }
                                };
                                let _ = tx.send(LiveEvent::Reply(turn.reply.clone()));

                                let sentences = split_sentences(&turn.reply);
                                let tts_started = Instant::now();
                                let mut first_audio = None;
                                let mut chunks = 0usize;
                                for sentence in sentences {
                                    match pipeline.synthesize_sentence(&sentence).await {
                                        Ok(chunk) => {
                                            if first_audio.is_none() {
                                                first_audio = Some(elapsed_ms(started));
                                            }
                                            chunks += 1;
                                            let _ = tx.send(LiveEvent::Audio(chunk));
                                        }
                                        Err(error) => {
                                            let _ = tx.send(LiveEvent::Error(format!("tts: {error}")));
                                            return;
                                        }
                                    }
                                }
                                let _ = tx.send(LiveEvent::Done {
                                    first_audio_ms: first_audio.unwrap_or_else(|| elapsed_ms(started)),
                                    total_ms: elapsed_ms(started),
                                    stt_ms,
                                    think_ms,
                                    tts_ms: elapsed_ms(tts_started),
                                    chunks,
                                });
                            }));
                        }
                    }
                    Stage::Thinking => {
                        // Busy with STT/LLM; microphone frames are dropped.
                    }
                    Stage::Speaking => {
                        if barge.feed(&frame) {
                            speaker.stop();
                            if let Some(handle) = task.take() {
                                handle.abort();
                            }
                            println!("[interrupted]");
                            stage = Stage::Listening;
                            barge.stop_playback();
                            task_done = false;
                            recorder = pipeline.recorder();
                            for previous in &history {
                                let _ = recorder.push_frame(previous);
                            }
                        }
                    }
                }
            }
            maybe_event = event_rx.recv() => {
                let Some(event) = maybe_event else { break; };
                match event {
                    LiveEvent::Transcript(text) => println!("{}: {text}", peer.name),
                    LiveEvent::Reply(text) => {
                        for line in text.lines() {
                            if !line.trim().is_empty() {
                                println!("{}: {line}", identity.name);
                            }
                        }
                    }
                    LiveEvent::Audio(chunk) => {
                        if stage == Stage::Thinking {
                            stage = Stage::Speaking;
                            barge.start_playback();
                        }
                        if stage == Stage::Speaking {
                            if let Err(error) = speaker.enqueue_wav(&chunk.data) {
                                eprintln!("audio playback error: {error}");
                            }
                        }
                    }
                    LiveEvent::Done {
                        first_audio_ms,
                        total_ms,
                        stt_ms,
                        think_ms,
                        tts_ms,
                        chunks,
                    } => {
                        println!(
                            "  [stt {stt_ms:.0} ms · reply {think_ms:.0} ms · tts {tts_ms:.0} ms · first audio {first_audio_ms:.0} ms · total {total_ms:.0} ms · {chunks} chunk(s)]"
                        );
                        task_done = true;
                        turns += 1;
                        if stage != Stage::Speaking || !speaker.is_playing() {
                            finish_speaking(
                                &mut stage,
                                &mut recorder,
                                &mut task,
                                &mut task_done,
                                &mut barge,
                                &pipeline,
                            );
                        }
                    }
                    LiveEvent::Error(message) => {
                        eprintln!("error: {message}");
                        task_done = true;
                        if stage != Stage::Speaking || !speaker.is_playing() {
                            finish_speaking(
                                &mut stage,
                                &mut recorder,
                                &mut task,
                                &mut task_done,
                                &mut barge,
                                &pipeline,
                            );
                        }
                    }
                }
            }
            _ = ticker.tick() => {
                if stage == Stage::Speaking && task_done && !speaker.is_playing() {
                    finish_speaking(
                        &mut stage,
                        &mut recorder,
                        &mut task,
                        &mut task_done,
                        &mut barge,
                        &pipeline,
                    );
                }
            }
        }
    }
    Ok(())
}

fn finish_speaking(
    stage: &mut Stage,
    recorder: &mut UtteranceRecorder,
    task: &mut Option<JoinHandle<()>>,
    task_done: &mut bool,
    barge: &mut personoid_voice::BargeIn,
    pipeline: &VoicePipeline,
) {
    *stage = Stage::Listening;
    *recorder = pipeline.recorder();
    barge.stop_playback();
    *task = None;
    *task_done = false;
}

async fn probe_audio(input_device: Option<&str>, output_device: Option<&str>) -> Result<()> {
    let mut mic = Microphone::open(input_device).context("open microphone")?;
    let speaker = Speaker::open(output_device).context("open speaker")?;
    println!(
        "microphone: {} ({} Hz, {} ch)",
        mic.device_name(),
        mic.input_rate(),
        mic.channels()
    );
    println!(
        "speaker: {} ({} Hz, {} ch)",
        speaker.device_name(),
        speaker.output_rate(),
        speaker.channels()
    );
    let mut frames = 0usize;
    let mut peak = 0.0_f32;
    let mut energy = 0.0_f32;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1000);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, mic.recv_frame()).await {
            Ok(Some(frame)) => {
                frames += 1;
                for sample in frame {
                    peak = peak.max(sample.abs());
                    energy += sample * sample;
                }
            }
            Ok(None) => anyhow::bail!("microphone stream closed"),
            Err(_) => break,
        }
    }
    let samples = (frames * FRAME_SAMPLES).max(1) as f32;
    let rms = (energy / samples).sqrt();
    println!(
        "captured {frames} frames ({:.0} ms at 16 kHz), peak {peak:.4}, rms {rms:.4}",
        frames as f32 * FRAME_MS as f32
    );
    if frames == 0 {
        anyhow::bail!("microphone delivered no frames");
    }
    let tone = Pcm::new(24_000, sine_tone(440.0, 24_000, 120, 0.02));
    let wav = encode_wav(&tone);
    speaker.enqueue_wav(&wav).context("enqueue test tone")?;
    let playing_after_enqueue = speaker.is_playing();
    let started = Instant::now();
    while speaker.is_playing() && started.elapsed() < Duration::from_secs(2) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let finished = !speaker.is_playing();
    println!(
        "speaker test tone: queued={playing_after_enqueue} finished={finished} in {:.0} ms",
        elapsed_ms(started)
    );
    if !playing_after_enqueue || !finished {
        anyhow::bail!("speaker did not play the test tone");
    }
    Ok(())
}

fn print_devices() -> Result<()> {
    let devices = list_devices().context("enumerate audio devices")?;
    println!("audio host: {}", devices.host);
    println!("input devices:");
    if devices.inputs.is_empty() {
        println!("  (none)");
    }
    for (index, name) in devices.inputs.iter().enumerate() {
        let default = devices.default_input.as_deref() == Some(name.as_str());
        println!(
            "  {}{} {}",
            index + 1,
            if default { " (default)" } else { "" },
            name
        );
    }
    println!("output devices:");
    if devices.outputs.is_empty() {
        println!("  (none)");
    }
    for (index, name) in devices.outputs.iter().enumerate() {
        let default = devices.default_output.as_deref() == Some(name.as_str());
        println!(
            "  {}{} {}",
            index + 1,
            if default { " (default)" } else { "" },
            name
        );
    }
    Ok(())
}

fn local_summary(bio: &str) -> String {
    bio.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_string()
}
