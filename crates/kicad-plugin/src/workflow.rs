// ported from: integrations/KiCad/kicad-freerouting/plugins/router_ipc.py

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use oxitrace_io::kicad::{KiCadBoardJson, KiCadProject, append_routing, read_kicad_pcb};
use oxitrace_protocol::transport::{Client, Endpoint};
use oxitrace_protocol::{JobId, JobState, Request, Response, RouteOptions, SessionId, SessionOp};

use crate::board_reader::read_open_board;
use crate::board_writer::{WriteCounts, drop_unlocked_copper, refill_zones, write_routed_board};
use crate::ipc::KiCadClient;

const COMMIT_MESSAGE: &str = "oxitrace autoroute";
const POLL_INTERVAL: Duration = Duration::from_millis(200);

pub struct PluginOptions {
    pub kicad_socket: String,
    pub kicad_token: Option<String>,
    pub kicad_timeout: Duration,
    pub endpoint: Endpoint,
    pub oxt: Option<PathBuf>,
    pub view: bool,
    pub route: RouteOptions,
    pub replace_unfixed: bool,
    pub remove_existing: bool,
    pub refill_zones: bool,
    pub save_board: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginReport {
    pub design: String,
    pub job: JobId,
    pub state: JobState,
    pub unrouted: Option<i32>,
    pub counts: WriteCounts,
}

pub fn run(options: &PluginOptions) -> Result<PluginReport, String> {
    let mut kicad = KiCadClient::connect(
        &options.kicad_socket,
        options.kicad_token.clone(),
        options.kicad_timeout,
    )?;
    let mut board = read_open_board(&mut kicad)?;

    if options.remove_existing {
        drop_unlocked_copper(&mut kicad, &mut board)?;
    }

    let design = board
        .json
        .design_name
        .clone()
        .unwrap_or_else(|| "board".to_string());
    let (job, state, unrouted, routed) = route_json(options, &board.json, &design)?;
    let counts = write_routed_board(
        &mut kicad,
        &board,
        &routed,
        options.replace_unfixed || options.remove_existing,
        COMMIT_MESSAGE,
    )?;

    if options.refill_zones {
        refill_zones(&mut kicad, &board)?;
    }

    Ok(PluginReport {
        design,
        job,
        state,
        unrouted,
        counts,
    })
}

pub fn run_file(
    options: &PluginOptions,
    input: &Path,
    output: &Path,
) -> Result<PluginReport, String> {
    let text = std::fs::read_to_string(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let design = input
        .file_stem()
        .map_or_else(|| "board".to_string(), |s| s.to_string_lossy().into_owned());
    let project = std::fs::read_to_string(input.with_extension("kicad_pro"))
        .ok()
        .map(|t| KiCadProject::parse(&t, &design))
        .transpose()?
        .map(|p| p.with_custom_rules_from(&input.with_extension("kicad_dru")))
        .transpose()?;
    let json = read_kicad_pcb(&text, project.as_ref(), &design)?;
    let (job, state, unrouted, routed) = route_json(options, &json, &design)?;
    let (written, created_tracks, created_vias) = append_routing(&text, &json, &routed)?;

    std::fs::write(output, written).map_err(|e| format!("{}: {e}", output.display()))?;

    Ok(PluginReport {
        design,
        job,
        state,
        unrouted,
        counts: WriteCounts {
            created_tracks,
            created_vias,
            ..WriteCounts::default()
        },
    })
}

fn route_json(
    options: &PluginOptions,
    json: &KiCadBoardJson,
    design: &str,
) -> Result<Routed, String> {
    if let Some(path) = &options.save_board {
        let bytes = serde_json::to_vec_pretty(json).map_err(|e| e.to_string())?;
        std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    }

    ensure_daemon(&options.endpoint, options.oxt.as_deref())?;

    let bytes = serde_json::to_vec(json).map_err(|e| e.to_string())?;
    let session = match daemon(
        &options.endpoint,
        &Request::SessionLoad {
            file_name: format!("{design}.json"),
            dsn: bytes,
            options: options.route.clone(),
        },
    )? {
        Response::Session { session, .. } => session,
        other => return Err(format!("unexpected response {other:?}")),
    };

    let outcome = route_session(options, session, design);
    let _ = daemon(
        &options.endpoint,
        &Request::Session {
            session,
            op: SessionOp::Close,
        },
    );

    outcome
}

type Routed = (JobId, JobState, Option<i32>, KiCadBoardJson);

fn route_session(
    options: &PluginOptions,
    session: SessionId,
    design: &str,
) -> Result<Routed, String> {
    let job = match daemon(
        &options.endpoint,
        &Request::Session {
            session,
            op: SessionOp::Autoroute {
                options: options.route.clone(),
            },
        },
    )? {
        Response::Submitted { job } => job,
        other => return Err(format!("unexpected response {other:?}")),
    };

    if options.view {
        spawn_viewer(&options.endpoint, options.oxt.as_deref(), job)?;
    }

    let info = loop {
        match daemon(&options.endpoint, &Request::Status { job })? {
            Response::Job { job: info } if info.state.is_finished() => break info,
            Response::Job { .. } => std::thread::sleep(POLL_INTERVAL),
            other => return Err(format!("unexpected response {other:?}")),
        }
    };

    if info.state != JobState::Completed {
        return Err(format!("routing {design} ended {:?}", info.state));
    }

    let bytes = match daemon(&options.endpoint, &Request::Result { job })? {
        Response::Result { ses, .. } => ses,
        other => return Err(format!("unexpected response {other:?}")),
    };
    let routed: KiCadBoardJson =
        serde_json::from_slice(&bytes).map_err(|e| format!("routed result: {e}"))?;

    Ok((job, info.state, info.unrouted, routed))
}

fn daemon(endpoint: &Endpoint, request: &Request) -> Result<Response, String> {
    let mut client = Client::connect(endpoint)
        .map_err(|e| format!("cannot reach the daemon at {endpoint}: {e}"))?;

    match client.request(request) {
        Ok(Response::Error { message }) => Err(message),
        Ok(response) => Ok(response),
        Err(e) => Err(e.to_string()),
    }
}

fn ensure_daemon(endpoint: &Endpoint, oxt: Option<&Path>) -> Result<(), String> {
    if matches!(daemon(endpoint, &Request::Ping), Ok(Response::Pong { .. })) {
        return Ok(());
    }

    let status = Command::new(oxt_path(oxt))
        .args(["daemon", "start", "--endpoint", &endpoint.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("cannot start the daemon: {e}"))?;

    let deadline = Instant::now() + Duration::from_secs(10);

    while Instant::now() < deadline {
        if matches!(daemon(endpoint, &Request::Ping), Ok(Response::Pong { .. })) {
            return Ok(());
        }

        std::thread::sleep(Duration::from_millis(100));
    }

    Err(format!(
        "the daemon did not answer at {endpoint} ({status})"
    ))
}

fn spawn_viewer(endpoint: &Endpoint, oxt: Option<&Path>, job: JobId) -> Result<(), String> {
    Command::new(oxt_path(oxt))
        .args([
            "view",
            &job.to_string(),
            "--endpoint",
            &endpoint.to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot start the viewer: {e}"))
}

fn oxt_path(oxt: Option<&Path>) -> PathBuf {
    if let Some(path) = oxt {
        return path.to_path_buf();
    }

    let name = format!("oxt{}", std::env::consts::EXE_SUFFIX);
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join(&name)))
        .filter(|path| path.exists());

    sibling.unwrap_or_else(|| PathBuf::from(name))
}
