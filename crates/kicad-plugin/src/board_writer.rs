// ported from: integrations/KiCad/kicad-freerouting/plugins/ipc_bridge/ipc_board_writer.py

use std::collections::HashMap;

use oxitrace_io::kicad::{KiCadBoardJson, Point2D};
use prost_types::Any;

use crate::board_reader::{OpenBoard, arc_samples, layer_name};
use crate::ipc::KiCadClient;
use crate::proto::kiapi::board::commands::{GetNets, NetsResponse, RefillZones};
use crate::proto::kiapi::board::types::{
    Arc as ArcTrack, BoardLayer, DrillProperties, Net, PadStack, PadStackLayer, PadStackShape,
    PadStackType, Track, Via, ViaType,
};
use crate::proto::kiapi::common::commands::{
    BeginCommit, BeginCommitResponse, CommitAction, CreateItems, CreateItemsResponse, DeleteItems,
    DeleteItemsResponse, EndCommit, EndCommitResponse, GetItems, GetItemsResponse, ItemStatusCode,
};
use crate::proto::kiapi::common::types::{
    Distance, ItemRequestStatus, KiCadObjectType, Kiid, LockedState, Vector2,
};

const MATCH_TOLERANCE_NM: i64 = 10_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WriteCounts {
    pub created_tracks: usize,
    pub created_vias: usize,
    pub removed_tracks: usize,
    pub removed_vias: usize,
}

pub fn write_routed_board(
    client: &mut KiCadClient,
    board: &OpenBoard,
    routed: &KiCadBoardJson,
    replace_unfixed: bool,
    message: &str,
) -> Result<WriteCounts, String> {
    let nets = board_nets(client, board)?;
    let layers = layer_map(board, routed);
    let commit = client
        .call::<_, BeginCommitResponse>(&BeginCommit {})?
        .id
        .ok_or_else(|| "KiCad returned no commit id".to_string())?;

    let outcome = (|| {
        let mut counts = WriteCounts::default();
        let mut kept = Kept::default();
        let mut removed: Vec<Kiid> = Vec::new();

        for track in items::<Track>(client, board, KiCadObjectType::KotPcbTrace)? {
            if replace_unfixed && track.locked != LockedState::LsLocked as i32 {
                removed.extend(track.id);
                counts.removed_tracks += 1;
            } else {
                kept.tracks.push(track);
            }
        }

        for via in items::<Via>(client, board, KiCadObjectType::KotPcbVia)? {
            if replace_unfixed && via.locked != LockedState::LsLocked as i32 {
                removed.extend(via.id);
                counts.removed_vias += 1;
            } else {
                kept.vias.push(via);
            }
        }

        for arc in items::<ArcTrack>(client, board, KiCadObjectType::KotPcbArc)? {
            let samples: Vec<Vector2> = arc_samples(&arc).iter().map(vector).collect();
            let unlocked = arc.locked != LockedState::LsLocked as i32;

            if replace_unfixed && unlocked && !routed_has_path(routed, &layers, arc.layer, &samples)
            {
                removed.extend(arc.id);
                counts.removed_tracks += 1;
            } else {
                kept.arcs.push((arc.layer, samples));
            }
        }

        if !removed.is_empty() {
            let response: DeleteItemsResponse = client.call(&DeleteItems {
                header: Some(board.header()),
                item_ids: removed,
            })?;
            request_ok(response.status, "DeleteItems")?;
        }

        let mut created: Vec<Any> = Vec::new();

        for trace in &routed.traces {
            let net = net_for(&nets, trace.net_name.as_deref())?;
            let layer = layers
                .get(&trace.layer_index)
                .copied()
                .unwrap_or(BoardLayer::BlFCu);
            let width = Distance {
                value_nm: nm(trace.width),
            };

            for pair in trace.points.windows(2) {
                let start = vector(&pair[0]);
                let end = vector(&pair[1]);

                if kept.has_track(&start, &end, layer) {
                    continue;
                }

                created.push(any(&Track {
                    id: None,
                    start: Some(start),
                    end: Some(end),
                    width: Some(width),
                    locked: LockedState::LsUnlocked as i32,
                    layer: layer as i32,
                    net: Some(net.clone()),
                })?);
                counts.created_tracks += 1;
            }
        }

        let last_index = (layers.len() as i32 - 1).max(1);

        for via in &routed.vias {
            let net = net_for(&nets, via.net_name.as_deref())?;
            let position = vector(&via.position);

            if kept.has_via(&position) {
                continue;
            }

            let start = layers
                .get(&via.start_layer_index)
                .copied()
                .unwrap_or(BoardLayer::BlFCu);
            let end = layers
                .get(&via.end_layer_index)
                .copied()
                .unwrap_or(BoardLayer::BlBCu);
            let through = via.start_layer_index == 0 && via.end_layer_index >= last_index;
            let diameter = nm(via.diameter);
            let drill = nm(via.drill);

            created.push(any(&Via {
                id: None,
                position: Some(position),
                pad_stack: Some(PadStack {
                    r#type: PadStackType::PstNormal as i32,
                    layers: vec![start as i32, end as i32],
                    drill: Some(DrillProperties {
                        start_layer: start as i32,
                        end_layer: end as i32,
                        diameter: Some(Vector2 {
                            x_nm: drill,
                            y_nm: drill,
                        }),
                        ..DrillProperties::default()
                    }),
                    copper_layers: vec![PadStackLayer {
                        layer: BoardLayer::BlFCu as i32,
                        shape: PadStackShape::PssCircle as i32,
                        size: Some(Vector2 {
                            x_nm: diameter,
                            y_nm: diameter,
                        }),
                        ..PadStackLayer::default()
                    }],
                    ..PadStack::default()
                }),
                locked: LockedState::LsUnlocked as i32,
                net: Some(net.clone()),
                r#type: if through {
                    ViaType::VtThrough
                } else {
                    ViaType::VtBlindBuried
                } as i32,
            })?);
            counts.created_vias += 1;
        }

        if !created.is_empty() {
            let response: CreateItemsResponse = client.call(&CreateItems {
                header: Some(board.header()),
                items: created,
                container: None,
            })?;
            request_ok(response.status, "CreateItems")?;

            for result in &response.created_items {
                let status = result.status.clone().unwrap_or_default();

                if status.code != ItemStatusCode::IscOk as i32 {
                    return Err(format!(
                        "KiCad rejected a routed item: {}",
                        status.error_message
                    ));
                }
            }
        }

        client.call::<_, EndCommitResponse>(&EndCommit {
            id: Some(commit.clone()),
            action: CommitAction::CmaCommit as i32,
            message: message.to_string(),
        })?;

        Ok(counts)
    })();

    if outcome.is_err() {
        let _ = client.call::<_, EndCommitResponse>(&EndCommit {
            id: Some(commit),
            action: CommitAction::CmaDrop as i32,
            message: String::new(),
        });
    }

    outcome
}

#[derive(Default)]
struct Kept {
    tracks: Vec<Track>,
    arcs: Vec<(i32, Vec<Vector2>)>,
    vias: Vec<Via>,
}

impl Kept {
    fn has_track(&self, start: &Vector2, end: &Vector2, layer: BoardLayer) -> bool {
        self.tracks.iter().any(|t| {
            let (Some(a), Some(b)) = (&t.start, &t.end) else {
                return false;
            };

            t.layer == layer as i32 && same_segment(a, b, start, end)
        }) || self.arcs.iter().any(|(arc_layer, samples)| {
            *arc_layer == layer as i32
                && samples
                    .windows(2)
                    .any(|w| same_segment(&w[0], &w[1], start, end))
        })
    }

    fn has_via(&self, position: &Vector2) -> bool {
        self.vias
            .iter()
            .any(|v| v.position.as_ref().is_some_and(|p| near(p, position)))
    }
}

pub fn drop_unlocked_copper(client: &mut KiCadClient, board: &mut OpenBoard) -> Result<(), String> {
    let locked = |state: i32| state == LockedState::LsLocked as i32;
    let mut anchors: Vec<Vector2> = Vec::new();

    for track in items::<Track>(client, board, KiCadObjectType::KotPcbTrace)? {
        if locked(track.locked) {
            anchors.extend(track.start.into_iter().chain(track.end));
        }
    }

    for arc in items::<ArcTrack>(client, board, KiCadObjectType::KotPcbArc)? {
        if locked(arc.locked) {
            anchors.extend(arc_samples(&arc).iter().map(vector));
        }
    }

    for via in items::<Via>(client, board, KiCadObjectType::KotPcbVia)? {
        if locked(via.locked) {
            anchors.extend(via.position);
        }
    }

    let anchored = |p: &Point2D| anchors.iter().any(|a| near(a, &vector(p)));
    board.json.traces.retain(|t| t.points.iter().all(&anchored));
    board.json.vias.retain(|v| anchored(&v.position));

    Ok(())
}

pub fn refill_zones(client: &mut KiCadClient, board: &OpenBoard) -> Result<(), String> {
    client.call::<_, ()>(&RefillZones {
        board: Some(board.document.clone()),
        zones: Vec::new(),
    })?;

    Ok(())
}

fn same_segment(a: &Vector2, b: &Vector2, start: &Vector2, end: &Vector2) -> bool {
    (near(a, start) && near(b, end)) || (near(a, end) && near(b, start))
}

fn routed_has_path(
    routed: &KiCadBoardJson,
    layers: &HashMap<i32, BoardLayer>,
    layer: i32,
    samples: &[Vector2],
) -> bool {
    let segments: Vec<(Vector2, Vector2)> = routed
        .traces
        .iter()
        .filter(|t| {
            layers
                .get(&t.layer_index)
                .is_some_and(|l| *l as i32 == layer)
        })
        .flat_map(|t| t.points.windows(2).map(|w| (vector(&w[0]), vector(&w[1]))))
        .collect();

    samples.windows(2).all(|w| {
        segments
            .iter()
            .any(|(a, b)| same_segment(a, b, &w[0], &w[1]))
    })
}

fn near(a: &Vector2, b: &Vector2) -> bool {
    (a.x_nm - b.x_nm).abs() <= MATCH_TOLERANCE_NM && (a.y_nm - b.y_nm).abs() <= MATCH_TOLERANCE_NM
}

fn nm(mm: f64) -> i64 {
    (mm * 1e6).round() as i64
}

fn vector(p: &Point2D) -> Vector2 {
    Vector2 {
        x_nm: nm(p.x),
        y_nm: nm(p.y),
    }
}

fn any<M: prost::Name>(message: &M) -> Result<Any, String> {
    Any::from_msg(message).map_err(|e| e.to_string())
}

fn request_ok(status: i32, command: &str) -> Result<(), String> {
    if status == ItemRequestStatus::IrsOk as i32 {
        Ok(())
    } else {
        Err(format!("{command} failed with request status {status}"))
    }
}

fn items<M: prost::Name + Default>(
    client: &mut KiCadClient,
    board: &OpenBoard,
    kind: KiCadObjectType,
) -> Result<Vec<M>, String> {
    let response: GetItemsResponse = client.call(&GetItems {
        header: Some(board.header()),
        types: vec![kind as i32],
    })?;

    Ok(response
        .items
        .iter()
        .filter_map(|a| a.to_msg::<M>().ok())
        .collect())
}

fn board_nets(client: &mut KiCadClient, board: &OpenBoard) -> Result<HashMap<String, Net>, String> {
    let response: NetsResponse = client.call(&GetNets {
        board: Some(board.document.clone()),
        netclass_filter: Vec::new(),
    })?;
    let mut nets = HashMap::new();

    for net in response.nets {
        if net.name.is_empty() {
            nets.insert("<no net>".to_string(), net.clone());
        }

        nets.insert(net.name.clone(), net);
    }

    Ok(nets)
}

fn net_for<'a>(nets: &'a HashMap<String, Net>, name: Option<&str>) -> Result<&'a Net, String> {
    let name = name.unwrap_or_default();

    nets.get(name)
        .or_else(|| name.is_empty().then(|| nets.get("<no net>")).flatten())
        .ok_or_else(|| format!("net '{name}' from the routed result does not exist on the board"))
}

fn layer_map(board: &OpenBoard, routed: &KiCadBoardJson) -> HashMap<i32, BoardLayer> {
    let mut map: HashMap<i32, BoardLayer> = routed
        .layers
        .iter()
        .filter_map(|l| {
            let name = l.name.as_deref()?;
            let layer = board.layers.iter().find(|b| layer_name(**b) == name)?;

            Some((l.index, *layer))
        })
        .collect();

    map.entry(0).or_insert(BoardLayer::BlFCu);
    map.entry(1).or_insert(BoardLayer::BlBCu);

    map
}
