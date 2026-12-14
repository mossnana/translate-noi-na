mod block;
mod chat;
mod check;
mod chunk;
mod engine;
mod input;
mod markdown;
mod model;
mod output;
mod pdf;
mod pipeline;
mod prompt;
mod readings;
mod status;
mod terms;
mod ui;

use anyhow::{Context, Result, bail};
use block::{Block, Kind};
use chat::Chat;
use clap::Parser;
use output::{Journal, Writer};
use pipeline::{Passage, Pipeline, Translation};
use status::View;
use std::collections::HashMap;
use std::io::{IsTerminal, stderr, stdin, stdout};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{fs, panic, thread};
use terms::Terms;
use ui::{Display, Look};

const SHOWN_PROBLEMS: usize = 20;

#[derive(Parser)]
#[command(
    version,
    about = "Translates English text books into Thai, and typed Thai into English, fully offline"
)]
struct Cli {
    #[arg(
        help = "PDF, Markdown or text file, or - for piped text. Leave it out to type Thai and get English"
    )]
    file: Option<PathBuf>,
    #[arg(
        short,
        long,
        value_name = "FILE",
        help = "Thai output file, .txt or .md, or - for stdout"
    )]
    output: Option<PathBuf>,
    #[arg(long, value_parser = parse_pages, value_name = "FROM-TO", help = "Only these PDF pages")]
    pages: Option<RangeInclusive<usize>>,
    #[arg(
        long,
        value_name = "FILE",
        help = "Terms to keep, one per line, or term=Thai translation"
    )]
    terms: Option<PathBuf>,
    #[arg(
        long,
        value_name = "FILE",
        help = "Write the detected terms to a file and stop"
    )]
    list_terms: Option<PathBuf>,
    #[arg(
        long,
        value_name = "FILE",
        help = "Write Thai readings of the kept terms for read-noi-na --dict"
    )]
    readings: Option<PathBuf>,
    #[arg(long, value_name = "FILE", help = "Use another GGUF model")]
    model: Option<PathBuf>,
    #[arg(long, exclusive = true, help = "Download the translation model once")]
    fetch_model: bool,
    #[arg(long, help = "Passages translated at the same time")]
    jobs: Option<usize>,
    #[arg(
        long,
        default_value_t = 64,
        help = "Passages prepared ahead of the output"
    )]
    window: usize,
    #[arg(long, help = "Replace existing output files")]
    force: bool,
    #[arg(long, help = "Print simple progress lines instead of the full screen")]
    plain: bool,
    #[arg(long, help = "Hide the custard apple")]
    no_mascot: bool,
    #[arg(long, help = "Print timing details at the end")]
    stats: bool,
}

fn parse_pages(text: &str) -> Result<RangeInclusive<usize>, String> {
    let (from, to) = text.split_once('-').unwrap_or((text, text));
    match (from.trim().parse(), to.trim().parse()) {
        (Ok(from), Ok(to)) if from >= 1 && from <= to => Ok(from..=to),
        _ => Err("use a page or a range such as 10-40".to_string()),
    }
}

fn default_output(input: Option<&Path>) -> Result<PathBuf> {
    match input.filter(|path| *path != Path::new("-")) {
        Some(path) => Ok(path.with_extension("th.txt")),
        None => bail!("choose where to write piped text: -o book.th.txt, or -o - for stdout"),
    }
}

fn source_name(input: Option<&Path>) -> String {
    input
        .filter(|path| *path != Path::new("-"))
        .and_then(Path::file_name)
        .map_or("piped text".to_string(), |name| {
            name.to_string_lossy().into_owned()
        })
}

struct Plan {
    passages: Vec<Passage>,
    parts: Vec<Vec<usize>>,
}

fn plan(blocks: &[Block], terms: &Terms, shows: impl Fn(&Kind) -> bool) -> Plan {
    let mut passages: Vec<Passage> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let parts = blocks
        .iter()
        .map(|block| {
            if !block.translatable() || !shows(&block.kind) {
                return Vec::new();
            }
            chunk::split(&block.text)
                .into_iter()
                .map(|text| {
                    *seen.entry(text.clone()).or_insert_with(|| {
                        passages.push(Passage {
                            wanted: terms.wanted(&text, &block.codes),
                            table: block.kind == Kind::Row,
                            text,
                        });
                        passages.len() - 1
                    })
                })
                .collect()
        })
        .collect();
    Plan { passages, parts }
}

fn write_readings(path: &Path, text: &str, cli: &Cli, model: &Path) -> Result<()> {
    let found = readings::collect(text);
    let guessed = if found.unknown.is_empty() {
        Vec::new()
    } else {
        engine::with_lanes(model, cli.jobs, |lanes| {
            readings::guess(lanes, &found.unknown)
        })?
    };
    fs::write(path, readings::render(&found.known, &guessed))
        .with_context(|| format!("cannot write {}", path.display()))?;
    eprintln!(
        "Saved {} with {} checked readings",
        path.display(),
        found.known.len()
    );
    if !guessed.is_empty() {
        eprintln!(
            "Please check the {} guessed readings from line {} on",
            guessed.len(),
            found.known.len() + 1
        );
    }
    Ok(())
}

fn refuse_existing(path: Option<&Path>, force: bool) -> Result<()> {
    match path {
        Some(path) if path.exists() && !force => {
            bail!(
                "{} already exists, use --force to replace it",
                path.display()
            )
        }
        _ => Ok(()),
    }
}

fn wants_chat(cli: &Cli) -> bool {
    let for_files = cli.file.is_some()
        || cli.output.is_some()
        || cli.pages.is_some()
        || cli.terms.is_some()
        || cli.list_terms.is_some()
        || cli.readings.is_some();
    !for_files && stdin().is_terminal() && stdout().is_terminal()
}

fn run_chat(cli: &Cli) -> Result<()> {
    let model = model::locate(cli.model.as_deref())?;
    let device = engine::find_gpu()?.unwrap_or_else(|| "CPU".to_string());
    let chat = Chat::start(move |work| engine::with_lanes(&model, Some(1), work));
    ui::chat::run(chat, Look::new(false), &device)
}

fn run(cli: &Cli) -> Result<bool> {
    if cli.fetch_model {
        model::fetch()?;
        return Ok(true);
    }
    if wants_chat(cli) {
        run_chat(cli)?;
        return Ok(true);
    }
    refuse_existing(cli.list_terms.as_deref(), cli.force)?;
    refuse_existing(cli.readings.as_deref(), cli.force)?;
    let document = input::read(cli.file.as_deref(), cli.pages.clone())?;
    let list = match &cli.terms {
        Some(path) => terms::parse(
            &fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?,
        )?,
        None => terms::detect(&document.blocks)?,
    };
    let terms = Terms::new(list)?;
    if let Some(path) = &cli.list_terms {
        let words: String = terms
            .list()
            .iter()
            .map(|t| format!("{}\n", t.word))
            .collect();
        fs::write(path, words).with_context(|| format!("cannot write {}", path.display()))?;
        eprintln!("Saved {} terms to {}", terms.list().len(), path.display());
        return Ok(true);
    }

    let model = model::locate(cli.model.as_deref())?;
    let output = match &cli.output {
        Some(path) => path.clone(),
        None => default_output(cli.file.as_deref())?,
    };
    if cli.file.as_deref() == Some(output.as_path()) {
        bail!("the output would replace the input");
    }
    let mut writer = Writer::create(&output, cli.force)?;
    let Plan { passages, parts } = plan(&document.blocks, &terms, |kind| writer.shows(kind));
    let hidden = document
        .blocks
        .iter()
        .filter(|block| !writer.shows(&block.kind))
        .count();

    let mut journal = Journal::open(&output)?;
    let identity = model::identity(&model);
    let keys: Vec<String> = passages
        .iter()
        .map(|passage| output::key(&identity, &passage.prompt()))
        .collect();
    let known: Vec<Option<Translation>> = keys
        .iter()
        .zip(&passages)
        .map(|(key, passage)| {
            let text = if check::only_kept_terms(&passage.text, &passage.wanted) {
                passage.text.clone()
            } else {
                journal.as_ref()?.known.get(key)?.clone()
            };
            Some(Translation {
                text,
                issues: Vec::new(),
            })
        })
        .collect();
    let chars = |passage: &Passage| passage.text.chars().count();
    let reused = known.iter().flatten().count();
    let fresh_chars = passages
        .iter()
        .zip(&known)
        .filter(|(_, known)| known.is_none())
        .map(|(passage, _)| chars(passage))
        .sum();
    if journal
        .as_ref()
        .is_some_and(|journal| !journal.known.is_empty())
    {
        eprintln!("Continuing, {} passages are already done", reused);
    }
    let sources: Vec<String> = passages.iter().map(|p| p.text.clone()).collect();

    let working = reused < passages.len();
    let gpu = if working { engine::find_gpu()? } else { None };
    if working {
        eprintln!("{}", engine::describe_device(gpu.as_deref()));
    }
    let mut view = View::new(
        source_name(cli.file.as_deref()),
        gpu.unwrap_or_else(|| "CPU".to_string()),
        &sources,
        reused,
        fresh_chars,
    );
    let interrupted = Arc::new(AtomicBool::new(false));
    let flag = interrupted.clone();
    ctrlc::set_handler(move || flag.store(true, Ordering::Relaxed))?;
    let (path, jobs) = (model.clone(), cli.jobs.map(|jobs| jobs.clamp(1, 32)));
    let pipeline = Pipeline::start(passages, known, cli.window, move |work| {
        engine::with_lanes(&path, jobs, work)
    });

    let full = working && !cli.plain && output != Path::new("-") && stderr().is_terminal();
    let mut display = if full {
        Display::full(Look::new(!cli.no_mascot))
    } else {
        Display::plain()
    };
    let mut trouble = None;
    let mut results: Vec<Translation> = Vec::new();
    let mut next = 0;
    let outcome = loop {
        let harvest = pipeline.harvest(display.patience());
        view.note(&harvest);
        if let Some(journal) = &mut journal {
            for (at, translation) in &harvest.fresh {
                if !translation.failed()
                    && let Err(error) = journal.add(&keys[*at], &translation.text)
                {
                    trouble = Some(error);
                }
            }
        }
        results.extend(
            harvest
                .ordered
                .into_iter()
                .map(|(_, translation)| translation),
        );
        let written = (|| -> Result<()> {
            while next < parts.len() && parts[next].iter().all(|at| *at < results.len()) {
                let block = &document.blocks[next];
                let text = if parts[next].is_empty() {
                    block.text.clone()
                } else {
                    let pieces = parts[next].iter().map(|at| {
                        if results[*at].failed() {
                            sources[*at].as_str()
                        } else {
                            results[*at].text.as_str()
                        }
                    });
                    pieces.collect::<Vec<_>>().join(" ")
                };
                writer.write(block, &text)?;
                next += 1;
            }
            Ok(())
        })();
        if written.is_err() || harvest.finished || interrupted.load(Ordering::Relaxed) {
            break written;
        }
        if display.show(&view.status(&pipeline.progress(), results.len())) {
            break Ok(());
        }
    };
    let progress = pipeline.progress();
    if outcome.is_ok() && next == parts.len() {
        display.farewell(&view.status(&progress, results.len()));
    }
    drop(display);
    if let Some(error) = trouble {
        eprintln!("translate-noi-na: {error:#}");
    }
    let fatal = pipeline.finish();
    outcome?;
    if let Some(reason) = fatal {
        bail!(reason);
    }
    if next < parts.len() {
        if journal.is_some() {
            bail!("stopped, run the same command again to continue");
        }
        bail!("stopped");
    }
    writer.publish()?;
    if output != Path::new("-") {
        eprintln!("Saved {}", output.display());
    }

    let failed = results.iter().filter(|result| result.failed()).count();
    if failed == 0
        && let Some(journal) = journal
    {
        journal.remove();
    }
    if !document.skipped_pages.is_empty() {
        eprintln!(
            "Left out {} contents or index pages",
            document.skipped_pages.len()
        );
    }
    if hidden > 0 {
        eprintln!("Left out {hidden} code or formula blocks, use -o with a .md name to keep them");
    }
    report(&results, &sources, failed);
    if cli.stats {
        eprintln!(
            "passages {}  reused {}  tokens {}  time {:.0}s  {:.1} tokens/s",
            results.len(),
            reused,
            progress.produced,
            progress.seconds,
            progress.produced as f32 / progress.seconds.max(0.001)
        );
    }
    if let Some(path) = &cli.readings {
        let text: Vec<&str> = results.iter().map(|result| result.text.as_str()).collect();
        write_readings(path, &text.join("\n"), cli, &model)?;
    }
    Ok(failed == 0)
}

fn report(results: &[Translation], sources: &[String], failed: usize) {
    if failed > 0 {
        eprintln!("{failed} passages could not be translated and stay in English:");
        let passages = results.iter().zip(sources).filter(|(r, _)| r.failed());
        for (result, source) in passages.take(SHOWN_PROBLEMS) {
            let reason = result.issues.iter().find(|issue| issue.critical());
            let start: String = source.chars().take(60).collect();
            eprintln!(
                "  {}: {start}",
                reason.map(ToString::to_string).unwrap_or_default()
            );
        }
    }
    let mut doubts: HashMap<String, usize> = HashMap::new();
    for issue in results
        .iter()
        .filter(|r| !r.failed())
        .flat_map(|r| &r.issues)
    {
        *doubts.entry(issue.to_string()).or_default() += 1;
    }
    if !doubts.is_empty() {
        let mut doubts: Vec<(String, usize)> = doubts.into_iter().collect();
        doubts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        eprintln!("Worth checking:");
        for (doubt, count) in doubts.iter().take(SHOWN_PROBLEMS) {
            eprintln!("  {doubt} ({count}x)");
        }
        if doubts.len() > SHOWN_PROBLEMS {
            eprintln!("  and {} more", doubts.len() - SHOWN_PROBLEMS);
        }
    }
}

fn quiet_worker_panics() {
    let usual = panic::take_hook();
    panic::set_hook(Box::new(move |details| {
        if thread::current().name() == Some("main") {
            usual(details);
        }
    }));
}

fn main() -> ExitCode {
    quiet_worker_panics();
    match run(&Cli::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(2),
        Err(error) => {
            eprintln!("translate-noi-na: {error:#}");
            ExitCode::FAILURE
        }
    }
}
