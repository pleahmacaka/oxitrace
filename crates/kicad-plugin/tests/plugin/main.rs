mod fake_kicad;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use oxitrace_daemon::serve;
use oxitrace_io::kicad::KiCadBoardJson;
use oxitrace_kicad_plugin::board_reader::read_open_board;
use oxitrace_kicad_plugin::ipc::KiCadClient;
use oxitrace_kicad_plugin::workflow::{PluginOptions, run};
use oxitrace_protocol::transport::{Client, Endpoint};
use oxitrace_protocol::{JobState, Request, Response, RouteOptions};
use oxitrace_scheduler::SchedulerConfig;

use fake_kicad::{FakeKiCad, millimeters_to_nm};

static NEXT: AtomicU32 = AtomicU32::new(0);

fn unique(prefix: &str) -> String {
    format!(
        "{prefix}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    )
}

fn fixture_board() -> KiCadBoardJson {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/freerouting/fixtures/Issue787-kicad-ipc/dev-board-ipc.json");
    let bytes = std::fs::read(&path).expect("fixture exists");

    serde_json::from_slice(&bytes).expect("fixture parses")
}

fn start_daemon() -> Endpoint {
    let endpoint = Endpoint::Local(unique("oxt-plugin-test"));
    let served = endpoint.clone();
    std::thread::spawn(move || serve(&[served], SchedulerConfig::default()));

    let deadline = Instant::now() + Duration::from_secs(10);

    loop {
        let pong = Client::connect(&endpoint).and_then(|mut c| c.request(&Request::Ping));

        if matches!(pong, Ok(Response::Pong { .. })) {
            return endpoint;
        }

        assert!(Instant::now() < deadline, "daemon did not answer");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn reader_recovers_the_board_from_ipc_items() {
    let board = fixture_board();
    let kicad = FakeKiCad::start(&unique("fake-kicad"), &board);
    let mut client =
        KiCadClient::connect(&kicad.uri, None, Duration::from_secs(5)).expect("connects");
    let read = read_open_board(&mut client).expect("board reads");
    let json = &read.json;
    let pads = |b: &KiCadBoardJson| b.components.iter().map(|c| c.pads.len()).sum::<usize>();

    assert_eq!(json.design_name.as_deref(), Some("dev-board"));
    assert_eq!(json.layers.len(), 2);
    assert_eq!(json.components.len(), board.components.len());
    assert_eq!(pads(json), pads(&board));
    assert_eq!(json.nets.len(), board.nets.len());
    assert_eq!(json.net_classes.len(), board.net_classes.len());
    assert_eq!(json.outline.as_ref().map(|o| o.clearance), Some(0.5));

    for (got, want) in json.components.iter().zip(&board.components) {
        assert_eq!(got.reference, want.reference);

        for (got, want) in got.pads.iter().zip(&want.pads) {
            assert!(
                (got.offset.x - want.offset.x).abs() < 1e-6,
                "{got:?} {want:?}"
            );
            assert!(
                (got.offset.y - want.offset.y).abs() < 1e-6,
                "{got:?} {want:?}"
            );
            assert_eq!(got.net_name, want.net_name);
        }
    }
}

#[test]
fn plugin_routes_and_commits_tracks_and_vias_in_one_commit() {
    let board = fixture_board();
    let kicad = FakeKiCad::start(&unique("fake-kicad"), &board);
    let endpoint = start_daemon();
    let options = PluginOptions {
        kicad_socket: kicad.uri.clone(),
        kicad_token: None,
        kicad_timeout: Duration::from_secs(5),
        endpoint: endpoint.clone(),
        oxt: None,
        view: false,
        route: RouteOptions {
            max_passes: Some(2),
            optimizer_enabled: Some(false),
            fanout_enabled: Some(false),
            ..RouteOptions::default()
        },
        replace_unfixed: true,
        remove_existing: false,
        refill_zones: false,
        save_board: None,
    };

    let report = run(&options).expect("plugin run");
    let state = kicad.state();

    assert_eq!(report.state, JobState::Completed);
    assert_eq!(state.begun, 1);
    assert_eq!(state.committed, vec!["oxitrace autoroute".to_string()]);
    assert_eq!(state.dropped, 0);
    assert!(report.counts.created_tracks > 0);
    assert_eq!(state.tracks.len(), report.counts.created_tracks);
    assert_eq!(state.vias.len(), report.counts.created_vias);

    let Ok(Response::Result { ses, .. }) = Client::connect(&endpoint)
        .and_then(|mut c| c.request(&Request::Result { job: report.job }))
    else {
        panic!("job result expected");
    };
    let routed: KiCadBoardJson = serde_json::from_slice(&ses).expect("session JSON");

    let mut expected_tracks: Vec<_> = routed
        .traces
        .iter()
        .flat_map(|t| {
            t.points.windows(2).map(move |p| {
                (
                    millimeters_to_nm(p[0].x),
                    millimeters_to_nm(p[0].y),
                    millimeters_to_nm(p[1].x),
                    millimeters_to_nm(p[1].y),
                    t.layer_index,
                    millimeters_to_nm(t.width),
                    t.net_name.clone().unwrap_or_default(),
                )
            })
        })
        .collect();
    let mut committed_tracks = state.tracks.clone();
    expected_tracks.sort();
    committed_tracks.sort();

    assert_eq!(committed_tracks, expected_tracks);

    let mut expected_vias: Vec<_> = routed
        .vias
        .iter()
        .map(|v| {
            (
                millimeters_to_nm(v.position.x),
                millimeters_to_nm(v.position.y),
                millimeters_to_nm(v.diameter),
                millimeters_to_nm(v.drill),
                v.net_name.clone().unwrap_or_default(),
            )
        })
        .collect();
    let mut committed_vias = state.vias.clone();
    expected_vias.sort();
    committed_vias.sort();

    assert_eq!(committed_vias, expected_vias);
}
