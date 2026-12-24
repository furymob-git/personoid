//! `personoid` command line interface.

use std::io::{BufRead, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use personoid::{Human, LlmRouter, Workspace};
use personoid_core::{local_time_label, time::local_day};
use personoid_memory::{EpisodeKind, Memory, NewEpisode, RecallQuery};
use personoid_serve::state::real_now;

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
        Command::Bench { what } => match what {
            BenchCommand::Memory { episodes, queries } => cmd_bench_memory(episodes, queries),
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
