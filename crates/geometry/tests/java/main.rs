use oxitrace_geometry::java::JavaRandom;

#[test]
fn next_double_matches_java_util_random() {
    let mut random = JavaRandom::new(42);

    assert_eq!(random.next_double(), 0.7275636800328681);
    assert_eq!(random.next_double(), 0.6832234717598454);
    assert_eq!(random.next_double(), 0.30871945533265976);
}
