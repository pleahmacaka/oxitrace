use oxitrace_geometry::{FloatPoint, IntBox};
use oxitrace_router::maze::{DestinationDistance, ExpansionCostFactor};

fn single_layer() -> DestinationDistance {
    let costs = [ExpansionCostFactor {
        horizontal: 1.0,
        vertical: 1.0,
    }];

    DestinationDistance::new(&costs, &[true], 50.0, 10.0)
}

#[test]
fn empty_destination_is_unreachable() {
    let distance = single_layer();

    assert_eq!(
        distance.calculate(FloatPoint::new(0.0, 5.0), 0),
        f64::from(i32::MAX)
    );
}

#[test]
fn same_layer_distance_is_gap_to_box() {
    let mut distance = single_layer();
    distance.join(&IntBox::new(10, 0, 20, 10), 0);

    assert_eq!(distance.calculate(FloatPoint::new(0.0, 5.0), 0), 10.0);
    assert_eq!(distance.calculate(FloatPoint::new(15.0, 5.0), 0), 0.0);
}
