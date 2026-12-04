// ported from: rules/PinClearanceSource.java

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinClearanceSource {
    pub original_class: i32,
    pub mask_clearance: i32,
    pub local_clearance: Option<i32>,
}
