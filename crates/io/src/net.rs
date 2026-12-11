// ported from: io/specctra/parser/Net.java

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::sync::Arc;

use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::rules::{Net as BoardNet, NetMeanderConstraint};

use crate::identifier_type::IdentifierType;
use crate::indent_file_writer::IndentFileWriter;
use crate::java_double;
use crate::write_scope_parameter::WriteScopeParameter;

pub(crate) fn java_compare(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetId {
    pub name: String,
    pub subnet_number: i32,
}

impl NetId {
    pub fn new(name: &str, subnet_number: i32) -> NetId {
        NetId {
            name: name.to_string(),
            subnet_number,
        }
    }
}

impl Ord for NetId {
    fn cmp(&self, other: &Self) -> Ordering {
        java_compare(&self.name, &other.name).then(self.subnet_number.cmp(&other.subnet_number))
    }
}

impl PartialOrd for NetId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetPin {
    pub component_name: String,
    pub pin_name: String,
}

impl NetPin {
    pub fn new(component_name: String, pin_name: String) -> NetPin {
        NetPin {
            component_name,
            pin_name,
        }
    }
}

impl Ord for NetPin {
    fn cmp(&self, other: &Self) -> Ordering {
        java_compare(&self.component_name, &other.component_name)
            .then_with(|| java_compare(&self.pin_name, &other.pin_name))
    }
}

impl PartialOrd for NetPin {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug)]
pub struct Net {
    pub id: NetId,
    pins: Option<BTreeSet<NetPin>>,
}

impl Net {
    pub fn new(id: NetId) -> Net {
        Net { id, pins: None }
    }

    pub fn pins(&self) -> Option<&BTreeSet<NetPin>> {
        self.pins.as_ref()
    }

    pub fn set_pins(&mut self, pins: impl IntoIterator<Item = NetPin>) {
        self.pins = Some(pins.into_iter().collect());
    }
}

pub(crate) fn write_scope(p: &mut WriteScopeParameter, net: &BoardNet, pins: &[Arc<Item>]) {
    p.file.start_scope();
    write_net_id(net, &mut p.file, &p.identifier);
    p.file.start_scope();
    p.file.write("pins");

    for pin in pins {
        if pin.contains_net(net.net_number) {
            write_pin(p, pin);
        }
    }

    p.file.end_scope();

    if net.has_explicit_length_constraint() || net.has_explicit_meander_constraint() {
        write_circuit(net, p);
    }

    p.file.end_scope();
}

fn write_circuit(net: &BoardNet, p: &mut WriteScopeParameter) {
    let length_constraint = net
        .explicit_length_constraint()
        .filter(|c| c.is_constrained());
    let meander_constraint = net
        .explicit_meander_constraint()
        .filter(|c| c.is_constrained());

    if length_constraint.is_none() && meander_constraint.is_none() {
        return;
    }

    p.file.start_scope();
    p.file.write("circuit");

    if let Some(length_constraint) = length_constraint {
        write_length(
            p,
            length_constraint.min_length,
            length_constraint.max_length,
        );
    }

    if let Some(meander_constraint) = meander_constraint {
        write_meander_properties(&meander_constraint, p);
    }

    p.file.end_scope();
}

pub(crate) fn write_length(
    p: &mut WriteScopeParameter,
    min_trace_length: f64,
    max_trace_length: f64,
) {
    let transform = p.coordinate_transform;
    let max_length = if max_trace_length <= 0.0 {
        -1.0
    } else {
        transform.board_to_dsn(max_trace_length)
    };
    let min_length = if min_trace_length <= 0.0 {
        0.0
    } else {
        transform.board_to_dsn(min_trace_length)
    };

    p.file.new_line();
    p.file.write("(length ");
    p.file.write(&java_double::to_string(max_length));
    p.file.write(" ");
    p.file.write(&java_double::to_string(min_length));
    p.file.write(")");
}

pub(crate) fn write_meander_properties(
    meander: &NetMeanderConstraint,
    p: &mut WriteScopeParameter,
) {
    let transform = p.coordinate_transform;

    if meander.has_amplitude() {
        p.file.new_line();
        p.file.write("(length_amplitude ");
        p.file.write(&java_double::to_string(
            transform.board_to_dsn(meander.max_amplitude),
        ));
        p.file.write(" ");
        p.file.write(&java_double::to_string(
            transform.board_to_dsn(meander.min_amplitude),
        ));
        p.file.write(")");
    }

    if meander.has_spacing() {
        p.file.new_line();
        p.file.write("(length_gap ");
        p.file.write(&java_double::to_string(
            transform.board_to_dsn(meander.spacing),
        ));
        p.file.write(")");
    }

    p.file.new_line();
    p.file
        .write(&format!("(corner_style {})", meander.corner_style));

    if meander.radius_percentage >= 0.0 {
        p.file.new_line();
        p.file.write("(radius ");
        p.file
            .write(&java_double::to_string(meander.radius_percentage));
        p.file.write(")");
    }

    p.file.new_line();
    p.file.write("(single_sided ");
    p.file
        .write(if meander.single_sided { "on" } else { "off" });
    p.file.write(")");
}

pub(crate) fn write_net_id(
    net: &BoardNet,
    file: &mut IndentFileWriter,
    identifier: &IdentifierType,
) {
    file.write("net ");
    identifier.write(&net.name, file);
    file.write(&format!(" {}", net.subnet_number));
}

fn write_pin(p: &mut WriteScopeParameter, pin: &Item) {
    let board = p.board;
    let ItemKind::Pin(board_pin) = &pin.kind else {
        return;
    };

    if pin.component_id < 1 || pin.component_id as usize > board.components.count() {
        return;
    }

    let component = board.components.get(pin.component_id);
    let package_pin = component
        .package()
        .zip(board.library.packages.as_ref())
        .and_then(|(id, packages)| packages.get(id).pin(board_pin.pin_index));
    let Some(package_pin) = package_pin else {
        return;
    };

    p.file.new_line();
    p.write_identifier(&component.name);
    p.file.write("-");
    p.write_identifier(&package_pin.name);
}
