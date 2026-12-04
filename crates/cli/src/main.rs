use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use oxitrace_board::facade::BasicBoard;
use oxitrace_io::{BoardReadResult, read_board, write_ses};

#[derive(Parser)]
#[command(name = "oxt", about = "PCB autorouter")]
struct Cli {
    #[arg(long = "input", value_name = "DSN")]
    input: PathBuf,

    #[arg(long = "output", value_name = "SES")]
    output: PathBuf,
}

fn freerouting_flags(args: impl Iterator<Item = String>) -> impl Iterator<Item = String> {
    args.map(|a| match a.as_str() {
        "-de" => "--input".to_string(),
        "-do" => "--output".to_string(),
        _ => a,
    })
}

fn route(_board: &mut BasicBoard) {}

fn run(cli: &Cli) -> Result<(), String> {
    let bytes = std::fs::read(&cli.input).map_err(|e| format!("{}: {e}", cli.input.display()))?;
    let file_name = file_name(&cli.input);
    let design_name = match file_name.rfind('.') {
        Some(dot) => &file_name[..dot],
        None => &file_name,
    };

    let (mut board, parser) = match read_board(&bytes, Some(&file_name)) {
        BoardReadResult::Success { board, parser, .. } => (board, parser),
        BoardReadResult::OutlineMissing { .. } => {
            return Err(format!("{file_name}: board outline missing"));
        }
        BoardReadResult::ParseError { location, detail } => {
            return Err(format!("{file_name}: parse error at {location}: {detail}"));
        }
    };

    route(&mut board);

    let ses = write_ses(&board, &parser, design_name).map_err(|e| e.to_string())?;

    std::fs::write(&cli.output, ses).map_err(|e| format!("{}: {e}", cli.output.display()))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

fn main() -> ExitCode {
    let cli = Cli::parse_from(freerouting_flags(std::env::args()));

    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("oxt: {e}");
            ExitCode::FAILURE
        }
    }
}
