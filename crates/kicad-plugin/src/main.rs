use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use oxitrace_kicad_plugin::ipc::{socket_from_env, token_from_env};
use oxitrace_kicad_plugin::workflow::{PluginOptions, run, run_file};
use oxitrace_protocol::RouteOptions;
use oxitrace_protocol::transport::Endpoint;

#[derive(Parser)]
#[command(
    name = "oxitrace-kicad-plugin",
    about = "Autoroute the board open in KiCad"
)]
struct Args {
    #[arg(long, value_name = "URI")]
    socket: Option<String>,

    #[arg(long, value_name = "TOKEN")]
    token: Option<String>,

    #[arg(long, value_name = "NAME|tcp:ADDR", default_value_t = Endpoint::default())]
    endpoint: Endpoint,

    #[arg(long, value_name = "PATH")]
    oxt: Option<PathBuf>,

    #[arg(long)]
    view: bool,

    #[arg(long = "keep-existing", conflicts_with = "remove_existing")]
    keep_existing: bool,

    #[arg(long = "remove-existing")]
    remove_existing: bool,

    #[arg(long = "no-refill")]
    no_refill: bool,

    #[arg(long = "save-board", value_name = "PATH")]
    save_board: Option<PathBuf>,

    #[arg(long = "max-passes", value_name = "N")]
    max_passes: Option<i32>,

    #[arg(long = "timeout", value_name = "SECONDS")]
    timeout: Option<u64>,

    #[arg(long = "kicad-timeout-ms", value_name = "MS", default_value_t = 5000)]
    kicad_timeout_ms: u64,

    #[arg(long, value_name = "PATH", requires = "output")]
    pcb: Option<PathBuf>,

    #[arg(long, value_name = "PATH", requires = "pcb")]
    output: Option<PathBuf>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let options = PluginOptions {
        kicad_socket: args.socket.unwrap_or_else(socket_from_env),
        kicad_token: args.token.or_else(token_from_env),
        kicad_timeout: Duration::from_millis(args.kicad_timeout_ms),
        endpoint: args.endpoint,
        oxt: args.oxt,
        view: args.view,
        route: RouteOptions {
            max_passes: args.max_passes,
            job_timeout_seconds: args.timeout,
            ..RouteOptions::default()
        },
        replace_unfixed: !args.keep_existing,
        remove_existing: args.remove_existing,
        refill_zones: !args.no_refill,
        save_board: args.save_board,
    };

    let result = match (&args.pcb, &args.output) {
        (Some(input), Some(output)) => run_file(&options, input, output),
        _ => run(&options),
    };

    match result {
        Ok(report) => {
            println!(
                "{}: job {} {:?}, {} tracks and {} vias written, {} tracks and {} vias replaced, unrouted {}",
                report.design,
                report.job,
                report.state,
                report.counts.created_tracks,
                report.counts.created_vias,
                report.counts.removed_tracks,
                report.counts.removed_vias,
                report
                    .unrouted
                    .map_or_else(|| "unknown".to_string(), |u| u.to_string()),
            );

            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("oxitrace-kicad-plugin: {e}");

            ExitCode::FAILURE
        }
    }
}
