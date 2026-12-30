mod analyze;
mod proc;
mod report;
mod rules;
mod style;
mod watch;

use analyze::{Analyzer, Outcome, Stream};
use lexopt::prelude::*;
use report::Report;
use rules::Rules;
use std::io::{BufRead, BufReader, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use style::{ColorChoice, Screen, Style};

const HELP: &str = "\
Wraps a training job, watches it, and explains why it failed.

Usage:
  train-medic run [options] -- <command>...   Run a job and watch it
  train-medic diagnose <log file>             Explain a failure from a saved log

Options for run:
  --stall-after <seconds>   Warn after this long without output (default 600)
  --dir <path>              Where to keep logs and reports (default .train-medic)
  --color <when>            auto, always or never (default auto)

`run` exits with the job's own exit code.
";

fn main() -> ExitCode {
    match start() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("train-medic: {error}");
            ExitCode::from(2)
        }
    }
}

fn start() -> Result<ExitCode, lexopt::Error> {
    let mut args = lexopt::Parser::from_env();
    match args.next()? {
        Some(Value(name)) if name == "run" => run(args),
        Some(Value(name)) if name == "diagnose" => diagnose(args),
        Some(Long("version") | Short('V')) => {
            println!("train-medic {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        Some(Long("help") | Short('h')) => {
            print!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(other.unexpected()),
        None => {
            eprint!("{HELP}");
            Ok(ExitCode::from(2))
        }
    }
}

fn run(mut args: lexopt::Parser) -> Result<ExitCode, lexopt::Error> {
    let mut options = watch::Options {
        command: Vec::new(),
        base_dir: PathBuf::from(".train-medic"),
        stall_after: Duration::from_secs(600),
    };
    let mut color = ColorChoice::Auto;
    while let Some(arg) = args.next()? {
        match arg {
            Long("stall-after") => {
                options.stall_after = Duration::from_secs(args.value()?.parse()?);
            }
            Long("color") => color = args.value()?.parse()?,
            Long("dir") => options.base_dir = args.value()?.into(),
            // Everything from the first plain word on belongs to the job.
            Value(program) => {
                options.command.push(program.string()?);
                for value in args.raw_args()? {
                    options.command.push(value.string()?);
                }
            }
            other => return Err(other.unexpected()),
        }
    }
    if options.command.is_empty() {
        return Err("no command given; try: train-medic run -- python train.py".into());
    }
    let mut screen = Screen::new(Style::new(color, std::io::stderr().is_terminal()));
    let (case, dir) = watch::run(&options, Rules::builtin(), &mut screen)
        .map_err(|e| format!("could not run {}: {e}", options.command[0]))?;
    eprintln!("\n[train-medic] exit code {} after {:.1}s", case.exit_code, case.duration_ms as f64 / 1000.0);
    let mut report = Report::new(&case.diagnosis);
    report.rows.push(("Saved in", dir.display().to_string()));
    eprint!("{}", report.plain());
    Ok(ExitCode::from(case.exit_code as u8))
}

fn diagnose(mut args: lexopt::Parser) -> Result<ExitCode, lexopt::Error> {
    let path: PathBuf = match args.next()? {
        Some(Value(path)) => path.into(),
        Some(other) => return Err(other.unexpected()),
        None => return Err("no log file given".into()),
    };
    let read = |e: std::io::Error| format!("could not read {}: {e}", path.display());
    let mut reader = BufReader::new(std::fs::File::open(&path).map_err(read)?);
    let mut analyzer = Analyzer::new(Rules::builtin());
    let (mut bytes, mut number) = (Vec::new(), 0);
    while reader.read_until(b'\n', &mut bytes).map_err(read)? > 0 {
        number += 1;
        // Line order stands in for time: a saved log has no clock we can trust.
        analyzer.line(Stream::Log, &String::from_utf8_lossy(&bytes), number);
        bytes.clear();
    }
    print!("{}", Report::new(&analyzer.diagnose(Outcome::Failure)).plain());
    Ok(ExitCode::SUCCESS)
}
