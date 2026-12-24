//! `personoid` command line interface.

use std::io::{BufRead, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use personoid::{Human, LlmRouter, Workspace};
use personoid_core::time::{HOUR_MS, local_day};
use personoid_core::{Identity, local_time_label};
use personoid_life::{LifeState, state_at};
use personoid_memory::{EpisodeKind, Memory, NewEpisode, RecallQuery};
use personoid_serve::state::real_now;
use personoid_voice::{
    INPUT_SAMPLE_RATE, MockSynthesizer, MockTranscriber, SttSettings, Synthesizer, Transcriber,
    TtsSettings, VoiceError, VoicePipeline, build_synthesizer, build_transcriber, decode_wav,
    default_vad_config, resample, sine_tone,
};

mod voice;

#[derive(Parser)]
#[command(
    name = "personoid",
    version,
    about = "Artificial humans with persistent memory and a life of their own"
)]
struct Cli {
    /// Data directory (config, peers and human folders)
    #[arg(
        long,
        global = true,
        env = "PERSONOID_HOME",
        default_value = "personoid-data"
    )]
    root: PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create the data directory, default config, demo peers and demo humans
    Init,
    /// Write or restore the demo humans (Lea, Theo, Ines)
    Seed {
        /// Replace existing demo humans and their memories
        #[arg(long)]
        overwrite: bool,
    },
    /// List humans with presence, activity and mood
    List,
    /// Talk to a human in the terminal
    Chat {
        human: String,
        /// Peer identity you are speaking as
        #[arg(long = "as", default_value = "alex")]
        peer: String,
        /// Do not wait for realistic typing delays
        #[arg(long)]
        fast: bool,
    },
    /// Inspect a human's memory
    Mem {
        human: String,
        /// Include archived episodes
        #[arg(long)]
        include_archived: bool,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// Run decay, archival and fact promotion now
    Consolidate { human: String },
    /// Simulate time forward (life, mood and consolidation)
    Advance { human: String, days: f64 },
    /// Run the local web console and API server
    Serve {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 4242)]
        port: u16,
    },
    /// Talk to a human with the microphone and speakers in real time
    Voice {
        /// Human id (optional with --list-devices)
        human: Option<String>,
        /// Peer identity you are speaking as
        #[arg(long = "as", default_value = "alex")]
        peer: String,
        /// List audio input/output devices and exit
        #[arg(long)]
        list_devices: bool,
        /// Open the audio devices, capture one second from the microphone and exit
        #[arg(long)]
        probe: bool,
        /// Input device (1-based index or name substring)
        #[arg(long)]
        input_device: Option<String>,
        /// Output device (1-based index or name substring)
        #[arg(long)]
        output_device: Option<String>,
        /// Stop after N completed turns
        #[arg(long)]
        max_turns: Option<usize>,
    },
    /// Benchmarks
    Bench {
        #[command(subcommand)]
        what: BenchCommand,
    },
}

#[derive(Subcommand)]
enum BenchCommand {
    /// Memory insertion and retrieval on synthetic episodes
    Memory {
        #[arg(long, default_value_t = 20_000)]
        episodes: usize,
        #[arg(long, default_value_t = 100)]
        queries: usize,
    },
    /// Voice turn latency (VAD, STT, reply, streaming TTS)
    Voice {
        #[arg(long, default_value_t = 20)]
        turns: usize,
        /// Simulated STT latency for the mock provider, in milliseconds
        #[arg(long, default_value_t = 0)]
        stt_ms: u64,
        /// Simulated TTS latency for the mock provider, in milliseconds
        #[arg(long, default_value_t = 0)]
        tts_ms: u64,
        /// Spoken WAV input (16 kHz mono; resampled if needed) instead of a synthetic tone
        #[arg(long)]
        audio: Option<PathBuf>,
        #[arg(long, default_value = "lea")]
        human: String,
        #[arg(long, default_value = "alex")]
        peer: String,
    },
    /// Idle life-engine cost for many humans
    Life {
        #[arg(long, default_value_t = 1000)]
        humans: usize,
        /// Hourly state evaluations over 30 simulated days
        #[arg(long, default_value_t = 720)]
        ticks: usize,
    },
    /// Run the offline evaluation scenarios
    Eval {
        /// Output the full report as JSON
        #[arg(long)]
        json: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let workspace = Workspace::new(&cli.root);
    let now = real_now();
    match cli.command {
        Command::Init => cmd_init(&workspace, now),
        Command::Seed { overwrite } => cmd_seed(&workspace, now, overwrite),
        Command::List => cmd_list(&workspace, now),
        Command::Chat { human, peer, fast } => cmd_chat(&workspace, &human, &peer, fast).await,
        Command::Mem {
            human,
            include_archived,
            json,
        } => cmd_mem(&workspace, &human, include_archived, json, now),
        Command::Consolidate { human } => cmd_consolidate(&workspace, &human, now).await,
        Command::Advance { human, days } => cmd_advance(&workspace, &human, days).await,
        Command::Serve { host, port } => cmd_serve(&workspace, &host, port).await,
        Command::Voice {
            human,
            peer,
            list_devices,
            probe,
            input_device,
            output_device,
            max_turns,
        } => {
            voice::cmd_voice(
                &workspace,
                voice::VoiceArgs {
                    human: human.as_deref(),
                    peer: &peer,
                    list_devices,
                    probe,
                    input_device: input_device.as_deref(),
                    output_device: output_device.as_deref(),
                    max_turns,
                },
            )
            .await
        }
        Command::Bench { what } => match what {
            BenchCommand::Memory { episodes, queries } => cmd_bench_memory(episodes, queries),
            BenchCommand::Voice {
                turns,
                stt_ms,
                tts_ms,
                audio,
                human,
                peer,
            } => {
                cmd_bench_voice(
                    &workspace,
                    &human,
                    &peer,
                    turns,
                    stt_ms,
                    tts_ms,
                    audio.as_deref(),
                )
                .await
            }
            BenchCommand::Life { humans, ticks } => cmd_bench_life(humans, ticks),
            BenchCommand::Eval { json } => cmd_eval(json).await,
        },
    }
}

fn cmd_init(workspace: &Workspace, now: i64) -> Result<()> {
    let report = workspace.init(now)?;
    println!("Initialised {}", report.root.display());
    if report.config_created {
        println!("  config.toml created (mock chat model; edit it to plug a real endpoint)");
    }
    if report.peers_created {
        println!("  peers.toml created (Alex, Sam)");
    }
    if report.created_humans.is_empty() {
        println!("  no new humans (existing ones kept)");
    } else {
        println!("  humans created: {}", report.created_humans.join(", "));
    }
    println!(
        "\nNext:\n  personoid serve            # open the web console\n  personoid chat lea         # talk in the terminal"
    );
    Ok(())
}

fn cmd_seed(workspace: &Workspace, now: i64, overwrite: bool) -> Result<()> {
    let created = workspace.seed_demo(now, overwrite)?;
    if created.is_empty() {
        println!("Demo humans already exist (use --overwrite to replace them)");
    } else {
        println!("Seeded: {}", created.join(", "));
    }
    Ok(())
}

fn cmd_list(workspace: &Workspace, now: i64) -> Result<()> {
    let ids = workspace.list_ids()?;
    if ids.is_empty() {
        bail!(
            "no humans found in {}. Run `personoid init` first.",
            workspace.root().display()
        );
    }
    let peers = workspace.peers()?;
    let _ = peers;
    for id in ids {
        let human = workspace.open_human(&id, now)?;
        let local = local_time_label(now, human.identity.utc_offset_minutes);
        println!(
            "{:<8} {:<8} {:<8} {:<7} {:<12} {} — {}",
            human.identity.id,
            human.identity.name,
            human.life().presence.as_str(),
            human.mood().label(),
            local,
            human.life().activity.label,
            human.identity.bio.lines().next().unwrap_or("").trim()
        );
    }
    Ok(())
}

async fn cmd_chat(workspace: &Workspace, human_id: &str, peer_id: &str, fast: bool) -> Result<()> {
    let config = workspace.config()?;
    let router = LlmRouter::from_config(&config)?;
    let peers = workspace.peers()?;
    let peer = peers.resolve(peer_id);
    let settings = config.runtime.clone();
    let mut human = workspace.open_human(human_id, real_now())?;
    let identity = human.identity.clone();

    println!(
        "{} — {} (presence: {}, mood: {})",
        identity.name,
        identity.bio.lines().next().unwrap_or("").trim(),
        human.life().presence.as_str(),
        human.mood().label()
    );
    println!(
        "You are {} · model: {} · type /quit to leave, /mem to peek at memory\n",
        peer.name,
        router.chat.name()
    );

    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    loop {
        print!("{} > ", peer.name);
        std::io::stdout().flush().ok();
        let Some(line) = lines.next() else {
            break;
        };
        let line = line?;
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if matches!(text, "/quit" | "/exit" | "exit" | "quit") {
            break;
        }
        if text == "/mem" {
            print_memory_summary(&human, real_now())?;
            continue;
        }
        let now = real_now();
        match human
            .turn_with_embedder(
                router.chat.as_ref(),
                router.embedding.as_deref(),
                &peer,
                text,
                now,
                &settings,
            )
            .await
        {
            Ok(turn) => {
                if fast {
                    for burst in &turn.bursts {
                        println!("{}: {}", identity.name, burst.text);
                    }
                    if turn.bursts.is_empty() {
                        println!("{}: {}", identity.name, turn.reply);
                    }
                } else {
                    for burst in &turn.bursts {
                        tokio::time::sleep(Duration::from_millis(u64::from(burst.typing_ms))).await;
                        println!("{}: {}", identity.name, burst.text);
                    }
                }
                println!();
            }
            Err(error) => {
                eprintln!("error: {error}");
            }
        }
    }
    println!("bye");
    Ok(())
}

fn cmd_mem(
    workspace: &Workspace,
    human_id: &str,
    include_archived: bool,
    json: bool,
    now: i64,
) -> Result<()> {
    let human = workspace.open_human(human_id, now)?;
    if json {
        let episodes = human.episodes_with_strength(now, include_archived)?;
        let facts = human.memory().list_facts()?;
        let relations: Vec<_> = human
            .memory()
            .list_relationships()?
            .into_iter()
            .map(|rel| {
                let relation_facts = human
                    .memory()
                    .list_relationship_facts(&rel.peer_id)
                    .unwrap_or_default();
                serde_json::json!({ "relationship": rel, "facts": relation_facts })
            })
            .collect();
        let value = serde_json::json!({
            "identity": human.identity,
            "state": human.state(),
            "stats": human.stats()?,
            "episodes": episodes,
            "facts": facts,
            "relationships": relations,
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        println!(
            "{} ({}) — {} · mood {} · energy {:.0}%",
            human.identity.name,
            human.identity.id,
            human.life().activity.label,
            human.mood().label(),
            human.life().energy * 100.0
        );
        print_memory_summary_body(&human, now, include_archived)?;
    }
    Ok(())
}

fn print_memory_summary(human: &Human, now: i64) -> Result<()> {
    print_memory_summary_body(human, now, false)
}

fn print_memory_summary_body(human: &Human, now: i64, include_archived: bool) -> Result<()> {
    let stats = human.stats()?;
    println!(
        "  {} active · {} archived · {} facts · {} relations · {} messages",
        stats.episodes, stats.archived, stats.facts, stats.relationships, stats.messages
    );
    let episodes = human.episodes_with_strength(now, include_archived)?;
    if !episodes.is_empty() {
        println!("\n  EPISODES");
        for item in episodes.iter().rev().take(20) {
            let occurred_at = item.episode.occurred_at;
            let ts = local_time_label(occurred_at, human.identity.utc_offset_minutes);
            let day = local_day(occurred_at, human.identity.utc_offset_minutes);
            println!(
                "  [{day:>5} {ts}] {:<98} {:>3}%{}",
                item.episode.content.replace('\n', " "),
                (item.strength * 100.0).round() as i32,
                if item.episode.archived {
                    " (archived)"
                } else {
                    ""
                }
            );
        }
    }
    let facts = human.memory().list_facts()?;
    if !facts.is_empty() {
        println!("\n  FACTS");
        for fact in &facts {
            println!("  - {} [{}]", fact.content, fact.category);
        }
    }
    let relationships = human.memory().list_relationships()?;
    if !relationships.is_empty() {
        println!("\n  RELATIONSHIPS");
        for rel in &relationships {
            println!(
                "  - {} ({}): {} interactions, sentiment {:+.2}, familiarity {:.0}%",
                rel.display_name,
                rel.peer_id,
                rel.interactions,
                rel.sentiment,
                rel.familiarity * 100.0
            );
            for fact in human.memory().list_relationship_facts(&rel.peer_id)? {
                println!("      · {}", fact.content);
            }
        }
    }
    Ok(())
}

async fn cmd_consolidate(workspace: &Workspace, human_id: &str, now: i64) -> Result<()> {
    let config = workspace.config()?;
    let router = LlmRouter::from_config(&config)?;
    let mut human = workspace.open_human(human_id, now)?;
    let summary = human
        .consolidate_with_embedder(router.utility.as_deref(), router.embedding.as_deref(), now)
        .await?;
    println!(
        "{}: {} archived ({} duplicates), {} facts promoted, {} embeddings added, {} utility call(s)",
        human.identity.name,
        summary.archived + summary.duplicates_archived,
        summary.duplicates_archived,
        summary.promoted_facts,
        summary.embeddings_added,
        summary.utility_calls
    );
    if let Some(warning) = summary.warning {
        eprintln!("warning: {warning}");
    }
    Ok(())
}

async fn cmd_advance(workspace: &Workspace, human_id: &str, days: f64) -> Result<()> {
    if days <= 0.0 {
        bail!("days must be positive");
    }
    let config = workspace.config()?;
    let router = LlmRouter::from_config(&config)?;
    let now = real_now();
    let target = now + (days * 86_400_000.0) as i64;
    let mut human = workspace.open_human(human_id, now)?;
    let transition = human.advance_to(target)?;
    human.persist()?;
    let summary = human
        .consolidate_with_embedder(
            router.utility.as_deref(),
            router.embedding.as_deref(),
            target,
        )
        .await?;
    println!(
        "{} → {} (simulated {:.2} days)",
        human.identity.name,
        local_time_label(target, human.identity.utc_offset_minutes),
        days
    );
    println!(
        "  presence: {} · activity: {} · mood: {} · energy: {:.0}%",
        human.life().presence.as_str(),
        human.life().activity.label,
        human.mood().label(),
        human.life().energy * 100.0
    );
    if transition.activity_changed || transition.presence_changed {
        println!("  activity changed: {}", transition.activity_changed);
    }
    println!(
        "  consolidation: {} archived, {} facts promoted",
        summary.archived + summary.duplicates_archived,
        summary.promoted_facts
    );
    Ok(())
}

async fn cmd_serve(workspace: &Workspace, host: &str, port: u16) -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();
    if workspace.list_ids()?.is_empty() {
        bail!(
            "no humans in {}. Run `personoid init` first.",
            workspace.root().display()
        );
    }
    let addr: SocketAddr = format!("{host}:{port}")
        .parse()
        .context("invalid address")?;
    println!("personoid console: http://{addr}");
    personoid_serve::run(workspace.clone(), addr).await?;
    Ok(())
}

fn cmd_bench_memory(episodes: usize, queries: usize) -> Result<()> {
    let mut memory = Memory::open_in_memory()?;
    let words = [
        "cat", "film", "lisbon", "work", "birthday", "music", "beach", "fear", "project",
        "cooking", "travel", "brother", "sister", "cycling", "mountain", "book", "rain", "concert",
        "friends", "car", "dream", "secret", "promise", "memory", "anger", "joy", "sad", "hope",
        "coffee", "night", "sun", "game", "photo", "museum",
    ];
    let start = Instant::now();
    for i in 0..episodes {
        let a = words[i % words.len()];
        let b = words[(i * 7 + 3) % words.len()];
        let c = words[(i * 13 + 5) % words.len()];
        let content = format!("Alex talked about {a} and {b}, full of {c} today");
        let occurred = 90 * 86_400_000_i64 - (i as i64 * 90 * 86_400_000 / episodes.max(1) as i64);
        memory.remember(
            NewEpisode::new(EpisodeKind::Conversation, content, occurred)
                .participants(["alex", "lea"])
                .importance(0.35 + (i % 5) as f32 * 0.1)
                .source_peer("alex"),
        )?;
    }
    let insert_total = start.elapsed();

    let mut query_times = Vec::with_capacity(queries);
    let mut hits = 0usize;
    for q in 0..queries {
        let a = words[(q * 3) % words.len()];
        let b = words[(q * 11 + 1) % words.len()];
        let query = format!("{a} {b}");
        let t = Instant::now();
        let recalled = memory.recall(
            &RecallQuery::new(query, 90 * 86_400_000)
                .peer("alex")
                .limit(5),
        )?;
        query_times.push(t.elapsed());
        if !recalled.is_empty() {
            hits += 1;
        }
    }
    query_times.sort();
    let p50 = query_times[query_times.len() / 2];
    let p95 = query_times[(query_times.len() as f64 * 0.95) as usize % query_times.len()];
    println!("memory benchmark (in-memory SQLite, {} episodes)", episodes);
    println!(
        "  insert: {:.3} ms/episode ({:.1} ms total)",
        insert_total.as_secs_f64() * 1000.0 / episodes.max(1) as f64,
        insert_total.as_secs_f64() * 1000.0
    );
    println!(
        "  recall: p50 {:.2} ms, p95 {:.2} ms, {:.0}% queries with hits",
        p50.as_secs_f64() * 1000.0,
        p95.as_secs_f64() * 1000.0,
        100.0 * hits as f64 / queries.max(1) as f64
    );
    Ok(())
}

fn percentile(values: &mut [f64], fraction: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let index = (((values.len() - 1) as f64) * fraction).round() as usize;
    values[index.min(values.len() - 1)]
}

async fn cmd_bench_voice(
    workspace: &Workspace,
    human_id: &str,
    peer_id: &str,
    turns: usize,
    stt_ms: u64,
    tts_ms: u64,
    audio_path: Option<&std::path::Path>,
) -> Result<()> {
    if turns == 0 {
        bail!("turns must be positive");
    }
    let config = workspace.config()?;
    let router = LlmRouter::from_config(&config)?;
    let mut human = workspace.open_human(human_id, real_now())?;
    let peer = workspace.peers()?.resolve(peer_id);
    let voice = human.identity.voice.clone();

    let transcriber: Arc<dyn Transcriber> = match config.voice.stt.as_ref() {
        Some(cfg) if cfg.provider == "openai-compat" => {
            Arc::from(build_transcriber(Some(&SttSettings::from_config(cfg)))?)
        }
        _ => Arc::new(
            MockTranscriber::new()
                .with_latency(stt_ms)
                .with_fallback("hey, do you remember my cat?"),
        ),
    };
    let synthesizer: Arc<dyn Synthesizer> = match config.voice.tts.as_ref() {
        Some(cfg) if cfg.provider == "openai-compat" => {
            Arc::from(build_synthesizer(Some(&TtsSettings::from_config(cfg)))?)
        }
        _ => Arc::new(MockSynthesizer::new().with_latency(tts_ms)),
    };
    let pipeline = VoicePipeline::new(transcriber, synthesizer, default_vad_config(), voice);
    let stt_name = pipeline.transcriber_name().to_string();
    let tts_name = pipeline.synthesizer_name().to_string();

    // Real speech when provided, otherwise a synthetic tone long enough for
    // the mock providers. Trailing silence lets the VAD endpoint it.
    let audio_source = match audio_path {
        Some(path) => {
            let bytes =
                std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
            let pcm = decode_wav(&bytes)
                .with_context(|| format!("{} is not a mono 16-bit PCM WAV file", path.display()))?;
            let pcm = resample(&pcm, INPUT_SAMPLE_RATE);
            pcm.samples
        }
        None => sine_tone(220.0, INPUT_SAMPLE_RATE, 500, 0.25),
    };
    let mut audio = audio_source;
    audio.extend(std::iter::repeat_n(
        0.0,
        INPUT_SAMPLE_RATE as usize * 800 / 1000,
    ));

    let mut first_audio = Vec::with_capacity(turns);
    let mut totals = Vec::with_capacity(turns);
    let mut stt_times = Vec::with_capacity(turns);
    let mut think_times = Vec::with_capacity(turns);
    let mut tts_first = Vec::with_capacity(turns);
    let mut total_chunks = 0usize;

    for _ in 0..turns {
        let mut recorder = pipeline.recorder();
        let utterance = recorder
            .push_samples(&audio)
            .into_iter()
            .next()
            .context("VAD did not detect the synthetic utterance")?;
        let now = real_now();
        let peer_ref = &peer;
        let router_ref = &router;
        let settings = &config.runtime;
        let human_ref = &mut human;
        let turn = pipeline
            .respond(&utterance.pcm, |text| async move {
                human_ref
                    .turn_with_embedder(
                        router_ref.chat.as_ref(),
                        router_ref.embedding.as_deref(),
                        peer_ref,
                        &text,
                        now,
                        settings,
                    )
                    .await
                    .map(|turn| turn.reply)
                    .map_err(|error| VoiceError::Provider(error.to_string()))
            })
            .await?;
        first_audio.push(turn.metrics.time_to_first_audio_ms);
        totals.push(turn.metrics.total_ms);
        stt_times.push(turn.metrics.stt_ms);
        think_times.push(turn.metrics.think_ms);
        tts_first.push(turn.metrics.tts_first_chunk_ms);
        total_chunks += turn.metrics.chunks;
    }

    let p50 = percentile(&mut first_audio.clone(), 0.50);
    let p95 = percentile(&mut first_audio.clone(), 0.95);
    let max = first_audio.iter().copied().fold(0.0_f64, f64::max);
    let stt_p50 = percentile(&mut stt_times, 0.50);
    let think_p50 = percentile(&mut think_times, 0.50);
    let tts_p50 = percentile(&mut tts_first, 0.50);
    let total_p50 = percentile(&mut totals, 0.50);

    println!(
        "voice benchmark ({} turns, human {}, input {}, stt {}, tts {}, simulated stt {} ms / tts {} ms)",
        turns,
        human_id,
        audio_path
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "synthetic-tone".into()),
        stt_name,
        tts_name,
        stt_ms,
        tts_ms
    );
    println!(
        "  time to first audio: p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms",
        p50, p95, max
    );
    println!(
        "  stages p50: stt {:.1} ms · reply {:.1} ms · first tts chunk {:.1} ms · total {:.1} ms",
        stt_p50, think_p50, tts_p50, total_p50
    );
    println!(
        "  tts chunks: {:.1} per turn",
        total_chunks as f64 / turns as f64
    );
    if p50 < 1000.0 {
        println!("  budget (p50 < 1000 ms): pass");
    } else {
        println!("  budget (p50 < 1000 ms): FAIL");
    }
    Ok(())
}

fn cmd_bench_life(humans: usize, ticks: usize) -> Result<()> {
    if humans == 0 || ticks == 0 {
        bail!("humans and ticks must be positive");
    }
    let base = Identity::from_toml(include_str!("../../../examples/humans/lea.toml"))?;
    let identities: Vec<Identity> = (0..humans)
        .map(|index| {
            let mut identity = base.clone();
            identity.id = format!("h{index}");
            identity.name = format!("Human {index}");
            identity.seed = index as u64 + 1;
            identity
        })
        .collect();
    let start = 10 * personoid_core::DAY_MS + 12 * HOUR_MS;
    let mut states: Vec<LifeState> = identities
        .iter()
        .map(|identity| state_at(identity, start))
        .collect();

    let begin = Instant::now();
    let mut changes = 0usize;
    for tick in 1..=ticks {
        let now = start + tick as i64 * HOUR_MS;
        for (identity, previous) in identities.iter().zip(states.iter_mut()) {
            let next = state_at(identity, now);
            let activity_changed = previous.activity.kind != next.activity.kind
                || previous.activity.started_at != next.activity.started_at;
            let presence_changed = previous.presence != next.presence;
            if activity_changed || presence_changed {
                changes += 1;
            }
            *previous = next;
        }
        std::hint::black_box(&states);
    }
    let elapsed = begin.elapsed();
    let evaluations = humans * ticks;
    let per_eval_ns = elapsed.as_nanos() as f64 / evaluations as f64;
    let ms_per_tick = elapsed.as_secs_f64() * 1000.0 / ticks as f64;
    let ticker_cpu_pct = (ms_per_tick / 2000.0) * 100.0;
    let approx_kib = (humans * (std::mem::size_of::<LifeState>() + std::mem::size_of::<Identity>()))
        as f64
        / 1024.0;

    let last = start + ticks as i64 * HOUR_MS;
    let first = state_at(&identities[0], last);
    let second = state_at(&identities[0], last);
    let deterministic = first == second;

    println!(
        "life benchmark ({} humans × {} hourly ticks = {} evaluations)",
        humans, ticks, evaluations
    );
    println!(
        "  total: {:.2} ms ({:.1} µs per tick across all humans)",
        elapsed.as_secs_f64() * 1000.0,
        ms_per_tick * 1000.0
    );
    println!("  per human-tick: {:.0} ns", per_eval_ns);
    println!(
        "  server ticker at 2 s for all humans: {:.2} ms/tick ≈ {:.4}% of one core",
        ms_per_tick, ticker_cpu_pct
    );
    println!(
        "  in-memory state: ~{:.0} KiB (Rust structs, excluding shared strings)",
        approx_kib
    );
    println!("  transitions observed: {}", changes);
    println!(
        "  deterministic: {}",
        if deterministic { "yes" } else { "NO" }
    );
    Ok(())
}

async fn cmd_eval(json: bool) -> Result<()> {
    let report = personoid_eval::run_all().await;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        let passed = report.scenarios.iter().filter(|s| s.passed).count();
        println!(
            "eval suite: {}/{} scenarios passed",
            passed,
            report.scenarios.len()
        );
        for scenario in &report.scenarios {
            println!(
                "  {}: {}",
                scenario.name,
                if scenario.passed { "PASS" } else { "FAIL" }
            );
            for check in &scenario.checks {
                println!(
                    "    [{}] {} — {}",
                    if check.passed { "ok" } else { "FAIL" },
                    check.name,
                    check.detail
                );
            }
        }
    }
    if !report.passed {
        bail!("one or more evaluation scenarios failed");
    }
    Ok(())
}
