use oxitrace_board::datastructures::MinAreaTree;
use oxitrace_geometry::{BoundingDirections, IntBox, RegularTileShape, TileShape};

fn boxes() -> Vec<IntBox> {
    (0..40)
        .map(|i| {
            let x = (i * 37) % 200;
            let y = (i * 53) % 170;

            IntBox::new(x, y, x + 10 + i % 7, y + 12 + i % 5)
        })
        .collect()
}

fn brute_force(boxes: &[IntBox], removed: &[usize], query: &IntBox) -> Vec<usize> {
    (0..boxes.len())
        .filter(|i| !removed.contains(i))
        .filter(|&i| TileShape::Box(boxes[i]).intersects_tile(&TileShape::Box(*query)))
        .collect()
}

#[test]
fn overlaps_match_brute_force_after_removal() {
    let boxes = boxes();
    let mut tree: MinAreaTree<usize> = MinAreaTree::new(BoundingDirections::Orthogonal);
    let leaves: Vec<_> = boxes
        .iter()
        .enumerate()
        .map(|(i, b)| {
            tree.insert_shape(i, 0, &TileShape::Box(*b), u64::MAX)
                .unwrap()
        })
        .collect();

    assert_eq!(tree.size(), boxes.len());
    assert_eq!(tree.to_array().len(), boxes.len());

    let removed = [3, 17, 18, 39];

    for &r in &removed {
        tree.remove_leaf(leaves[r]);
    }

    tree.remove_leaf(leaves[3]);
    assert_eq!(tree.size(), boxes.len() - removed.len());

    for query in [
        IntBox::new(0, 0, 50, 50),
        IntBox::new(100, 20, 180, 90),
        IntBox::new(-10, -10, 300, 300),
    ] {
        let found: Vec<usize> = tree
            .overlaps(&RegularTileShape::Box(query))
            .into_iter()
            .map(|leaf| tree.leaf(leaf).0)
            .collect();

        assert_eq!(found, brute_force(&boxes, &removed, &query));
    }
}
