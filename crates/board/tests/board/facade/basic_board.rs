use oxitrace_board::facade::java_hash_map_order;

#[test]
fn hash_map_order_follows_buckets_then_insertion() {
    assert_eq!(
        java_hash_map_order(&[20, 3, 17, 1, 33]),
        vec![17, 1, 33, 3, 20]
    );
}

#[test]
fn hash_map_order_resizes_past_load_factor() {
    let keys: Vec<i32> = (0..13).map(|i| 31 - i).collect();
    let ordered = java_hash_map_order(&keys);

    assert_eq!(ordered.first(), Some(&19));
    assert_eq!(ordered.last(), Some(&31));
}
