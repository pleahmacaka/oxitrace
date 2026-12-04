// ported from: board/model/structure/Layer.java

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    pub is_signal: bool,
    pub z_mm: Option<f64>,
}

impl Layer {
    pub fn new(name: impl Into<String>, is_signal: bool) -> Layer {
        Layer::with_z(name, is_signal, None)
    }

    pub fn with_z(name: impl Into<String>, is_signal: bool, z_mm: Option<f64>) -> Layer {
        assert!(
            z_mm.is_none_or(f64::is_finite),
            "Layer Z position must be finite, got: {z_mm:?}"
        );

        Layer {
            name: name.into(),
            is_signal,
            z_mm,
        }
    }
}
