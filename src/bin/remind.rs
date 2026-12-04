use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration as StdDuration;

use anyhow::{anyhow, bail, Context, Result};
use chrono::Local;
use clap::{ArgAction, CommandFactory, Parser, Subcommand};
use remind_core::config::Config;
use remind_core::daemon::run_daemon;
use remind_core::model::{normalize_tags, validate_message, Db, Reminder};
use remind_core::notify::{make_notifier, SoundNotifier};
use remind_core::store::{default_data_path, try_lock, Store};
use remind_core::timeparse::{fmt_secs, parse_due, parse_duration};
use remind_core::{service, util};
use serde::Serialize;

#[derive(Parser)]
#[command(name = "remind", version, about = "Cross-platform task reminder")]
struct Cli {
    /// Increase log verbosity (-v info, -vv debug, -vvv trace). RUST_LOG overrides.
    #[arg(short, long, action = ArgAction::Count, global = true)]
    verbose: u8,
    /// Path to the data file
    #[arg(long, env = "REMIND_DATA", global = true)]
    data_file: Option<PathBuf>,
    /// Path to the config file
    #[arg(long, env = "REMIND_CONFIG", global = true)]
    config: Option<PathBuf>,
    /// Machine-readable output where supported
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Add a reminder
    Add {
        message: String,
        /// When: 30m, 14:30, "tomorrow 08:15", friday, "2026-10-05 14:30"
        #[arg(short, long)]
        at: String,
        /// Repeat interval, e.g. 1d, 2h, 1w
        #[arg(short, long)]
        repeat: Option<String>,
        #[arg(short = 't', long = "tag")]
        tags: Vec<String>,
    },
    /// List reminders
    List {
        #[arg(short, long)]
        all: bool,
        #[arg(short = 't', long = "tag")]
        tag: Option<String>,
    },
    /// Show one reminder
    Show { id: u64 },
    /// Edit a reminder
    Edit {
        id: u64,
        #[arg(short, long)]
        message: Option<String>,
        #[arg(short, long)]
        at: Option<String>,
        /// Interval, or "none" to stop repeating
        #[arg(short, long)]
        repeat: Option<String>,
        /// Replaces all tags when given
        #[arg(short = 't', long = "tag")]
        tags: Vec<String>,
    },
    /// Remove a reminder
    Remove { id: u64 },
    /// Remove fired reminders
    Clear {
        #[arg(long)]
        fired: bool,
        #[arg(short, long)]
        yes: bool,
    },
    /// Push a reminder back (default from config, 10m)
    Snooze { id: u64, by: Option<String> },
    /// Mark done (repeating reminders advance to the next slot)
    Done { id: u64 },
    /// Run the background checker
    Daemon {
        #[arg(long, env = "REMIND_POLL_SECS")]
        poll_secs: Option<u64>,
        /// Check once and exit
        #[arg(long)]
        once: bool,
    },
    /// Send a test notification
    Test,
    /// Launch the desktop GUI
    Gui,
    InstallService,
    UninstallService,
    ServiceStatus,
    /// Export all data to a JSON file
    Export { file: PathBuf },
    /// Import a JSON file (replaces data unless --merge)
    Import {
        file: PathBuf,
        #[arg(long)]
        merge: bool,
    },
    /// Print shell completions
    Completions { shell: clap_complete::Shell },
}

fn print_json<T: Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn confirm(prompt: &str) -> Result<bool> {
    eprint!("{prompt} [y/N] ");
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    Ok(matches!(line.trim().to_lowercase().as_str(), "y" | "yes"))
}

fn print_one(r: &Reminder) {
    println!("id:       {}", r.id);
    println!("message:  {}", r.message);
    println!("due:      {}", r.due.format("%Y-%m-%d %H:%M:%S"));
    println!("status:   {}", if r.fired { "fired" } else { "pending" });
    if let Some(s) = r.repeat_secs {
        println!("repeat:   every {}", fmt_secs(s));
    }
    if !r.tags.is_empty() {
        println!("tags:     {}", r.tags.join(", "));
    }
    println!("snoozed:  {} time(s)", r.snoozed_count);
    if let Some(c) = r.created {
        println!("created:  {}", c.format("%Y-%m-%d %H:%M:%S"));
    }
    if let Some(l) = r.last_fired {
        println!("last:     {}", l.format("%Y-%m-%d %H:%M:%S"));
    }
}

fn find(db: &mut Db, id: u64) -> Result<&mut Reminder> {
    db.reminders
        .iter_mut()
        .find(|r| r.id == id)
        .ok_or_else(|| anyhow!("no reminder with id {id}"))
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let cfg_path = Config::resolve_path(cli.config.clone())?;
    let cfg = Config::load(&cfg_path)?;
    let is_daemon = matches!(cli.command, Some(Cmd::Daemon { .. }));
    util::init_logging(&cfg.log_level, cli.verbose, is_daemon);

    let store = Store::new(match cli.data_file.clone() {
        Some(p) => p,
        None => default_data_path()?,
    });
    let dt = cfg.default_time_of_day()?;

    let Some(command) = cli.command else {
        Cli::command().print_help()?;
        println!();
        return Ok(());
    };

    match command {
        Cmd::Add { message, at, repeat, tags } => {
            let message = validate_message(&message)?;
            let now = Local::now();
            let due = parse_due(&at, now, dt)?;
            if due <= now {
                bail!("due time {} is in the past", due.format("%Y-%m-%d %H:%M"));
            }
            let repeat_secs = repeat
                .as_deref()
                .map(parse_duration)
                .transpose()?
                .map(|d| d.num_seconds());
            let tags = normalize_tags(tags);
            let id = store.modify(|db| db.add(&message, due, repeat_secs, tags, now))?;
            if cli.json {
                print_json(&serde_json::json!({ "id": id, "due": due }))?;
            } else {
                println!("added #{id} for {}", due.format("%Y-%m-%d %H:%M"));
            }
        }
        Cmd::List { all, tag } => {
            let mut rows = store.read(|db| Ok(db.reminders.clone()))?;
            rows.sort_by_key(|r| r.due);
            let tag = tag.map(|t| t.trim().trim_start_matches('#').to_lowercase());
            let rows: Vec<Reminder> = rows
                .into_iter()
                .filter(|r| all || !r.fired)
                .filter(|r| tag.as_ref().map_or(true, |t| r.tags.contains(t)))
                .collect();
            if cli.json {
                print_json(&rows)?;
            } else if rows.is_empty() {
                println!("no reminders");
            } else {
                for r in &rows {
                    let rep = r.repeat_secs.map(|s| format!(" every {}", fmt_secs(s))).unwrap_or_default();
                    let done = if r.fired { " [done]" } else { "" };
                    let tags = if r.tags.is_empty() {
                        String::new()
                    } else {
                        format!("  #{}", r.tags.join(" #"))
                    };
                    println!("#{:<4} {}{}{}  {}{}", r.id, r.due.format("%Y-%m-%d %H:%M"), rep, done, r.message, tags);
                }
            }
        }
        Cmd::Show { id } => {
            let r = store.read(|db| {
                db.reminders
                    .iter()
                    .find(|r| r.id == id)
                    .cloned()
                    .ok_or_else(|| anyhow!("no reminder with id {id}"))
            })?;
            if cli.json {
                print_json(&r)?;
            } else {
                print_one(&r);
            }
        }
        Cmd::Edit { id, message, at, repeat, tags } => {
            if message.is_none() && at.is_none() && repeat.is_none() && tags.is_empty() {
                bail!("nothing to change; pass --message, --at, --repeat or --tag");
            }
            let now = Local::now();
            let msg = message.map(|m| validate_message(&m)).transpose()?;
            let due = at.map(|a| parse_due(&a, now, dt)).transpose()?;
            let rep: Option<Option<i64>> = match repeat {
                None => None,
                Some(r) if r.eq_ignore_ascii_case("none") => Some(None),
                Some(r) => Some(Some(parse_duration(&r)?.num_seconds())),
            };
            let tags = if tags.is_empty() { None } else { Some(normalize_tags(tags)) };
            store.modify(|db| {
                let r = find(db, id)?;
                if let Some(m) = msg {
                    r.message = m;
                }
                if let Some(d) = due {
                    r.due = d;
                    if d > now {
                        r.fired = false;
                    }
                }
                if let Some(rp) = rep {
                    r.repeat_secs = rp;
                }
                if let Some(t) = tags {
                    r.tags = t;
                }
                Ok(())
            })?;
            println!("updated #{id}");
        }
        Cmd::Remove { id } => {
            store.modify(|db| {
                let before = db.reminders.len();
                db.reminders.retain(|r| r.id != id);
                if db.reminders.len() == before {
                    bail!("no reminder with id {id}");
                }
                Ok(())
            })?;
            println!("removed #{id}");
        }
        Cmd::Clear { fired, yes } => {
            if !fired {
                bail!("nothing to clear; pass --fired");
            }
            let n = store.read(|db| Ok(db.reminders.iter().filter(|r| r.fired).count()))?;
            if n == 0 {
                println!("nothing to clear");
                return Ok(());
            }
            if !yes && !confirm(&format!("remove {n} fired reminder(s)?"))? {
                println!("cancelled");
                return Ok(());
            }
            store.modify(|db| {
                db.reminders.retain(|r| !r.fired);
                Ok(())
            })?;
            println!("removed {n} reminder(s)");
        }
        Cmd::Snooze { id, by } => {
            let by = by.unwrap_or_else(|| cfg.default_snooze.clone());
            let delta = parse_duration(&by)?;
            let now = Local::now();
            let due = store.modify(|db| {
                let r = find(db, id)?;
                r.due = now + delta;
                r.fired = false;
                r.snoozed_count = r.snoozed_count.saturating_add(1);
                Ok(r.due)
            })?;
            println!("snoozed #{id} until {}", due.format("%Y-%m-%d %H:%M"));
        }
        Cmd::Done { id } => {
            let (fired, due) = store.modify(|db| {
                let r = find(db, id)?;
                r.complete(Local::now());
                Ok((r.fired, r.due))
            })?;
            if fired {
                println!("done #{id}");
            } else {
                println!("done #{id}, next at {}", due.format("%Y-%m-%d %H:%M"));
            }
        }
        Cmd::Daemon { poll_secs, once } => {
            let poll = poll_secs.unwrap_or(cfg.poll_secs);
            if poll == 0 {
                bail!("poll interval must be at least 1 second");
            }
            let _lock = if once {
                None
            } else {
                match try_lock(&store.daemon_lock_path())? {
                    Some(f) => Some(f),
                    None => bail!("another remind daemon (or the GUI) is already running"),
                }
            };
            let stop = Arc::new(AtomicBool::new(false));
            let s2 = stop.clone();
            ctrlc::set_handler(move || s2.store(true, Ordering::SeqCst))
                .context("cannot install signal handler")?;
            let notifier = SoundNotifier::wrap(make_notifier(cfg.notification_timeout_secs));
            run_daemon(&store, notifier.as_ref(), StdDuration::from_secs(poll), &stop, once)?;
        }
        Cmd::Test => {
            make_notifier(cfg.notification_timeout_secs).notify("Reminder", "remind test notification")?;
            println!("notification sent");
        }
        Cmd::Gui => {
            let me = std::env::current_exe().context("cannot locate current executable")?;
            let gui = me.with_file_name(format!("remind-gui{}", std::env::consts::EXE_SUFFIX));
            let mut c = std::process::Command::new(&gui);
            if let Some(p) = &cli.data_file {
                c.arg("--data-file").arg(p);
            }
            c.spawn().with_context(|| {
                format!("cannot start {} (built without the gui feature?)", gui.display())
            })?;
        }
        Cmd::InstallService => println!("{}", service::install()?),
        Cmd::UninstallService => println!("{}", service::uninstall()?),
        Cmd::ServiceStatus => println!("{}", service::status()?),
        Cmd::Export { file } => {
            let db = store.read(|db| Ok(db.clone()))?;
            fs::write(&file, serde_json::to_string_pretty(&db)?)
                .with_context(|| format!("cannot write {}", file.display()))?;
            println!("exported {} reminder(s) to {}", db.reminders.len(), file.display());
        }
        Cmd::Import { file, merge } => {
            let text = fs::read_to_string(&file)
                .with_context(|| format!("cannot read {}", file.display()))?;
            let mut inc: Db = serde_json::from_str(&text)
                .with_context(|| format!("{} is not a valid remind export", file.display()))?;
            inc.migrate();
            let n = inc.reminders.len();
            store.modify(|db| {
                if merge {
                    for mut r in inc.reminders {
                        r.id = db.alloc_id()?;
                        db.reminders.push(r);
                    }
                } else {
                    *db = inc;
                    db.dedupe_ids()?;
                }
                Ok(())
            })?;
            println!("imported {n} reminder(s)");
        }
        Cmd::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "remind", &mut io::stdout());
        }
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}