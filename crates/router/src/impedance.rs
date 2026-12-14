use std::f64::consts::{E, PI};

const FREE_SPACE_OHMS: f64 = 376.730_313_668;
pub const PS_PER_MM_IN_VACUUM: f64 = 3.335_640_952;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Geometry {
    Microstrip { height_mm: f64 },
    Stripline { above_mm: f64, below_mm: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stackup {
    pub geometry: Geometry,
    pub permittivity: f64,
    pub thickness_mm: f64,
}

impl Stackup {
    pub fn single_ended_ohms(&self, width_mm: f64) -> f64 {
        match self.geometry {
            Geometry::Microstrip { height_mm } => {
                microstrip(width_mm, height_mm, self.thickness_mm, self.permittivity)
            }
            Geometry::Stripline { above_mm, below_mm } => {
                let z = |h: f64| {
                    symmetric_stripline(
                        width_mm,
                        2.0 * h + self.thickness_mm,
                        self.thickness_mm,
                        self.permittivity,
                    )
                };
                let (za, zb) = (z(above_mm), z(below_mm));

                2.0 * za * zb / (za + zb)
            }
        }
    }

    pub fn differential_ohms(&self, width_mm: f64, gap_mm: f64) -> f64 {
        let z0 = self.single_ended_ohms(width_mm);

        match self.geometry {
            Geometry::Microstrip { height_mm } => {
                2.0 * z0 * (1.0 - 0.48 * (-0.96 * gap_mm / height_mm).exp())
            }
            Geometry::Stripline { above_mm, below_mm } => {
                let spacing = above_mm + below_mm + self.thickness_mm;

                2.0 * z0 * (1.0 - 0.347 * (-2.9 * gap_mm / spacing).exp())
            }
        }
    }

    pub fn effective_permittivity(&self, width_mm: f64) -> f64 {
        let er = self.permittivity;

        match self.geometry {
            Geometry::Microstrip { height_mm } => {
                (er + 1.0) / 2.0 + (er - 1.0) / 2.0 / (1.0 + 12.0 * height_mm / width_mm).sqrt()
            }
            Geometry::Stripline { .. } => er,
        }
    }

    pub fn delay_ps_per_mm(&self, width_mm: f64) -> f64 {
        PS_PER_MM_IN_VACUUM * self.effective_permittivity(width_mm).sqrt()
    }

    pub fn width_for(&self, ohms: f64) -> Option<f64> {
        solve(|w| self.single_ended_ohms(w), ohms)
    }

    pub fn width_for_differential(&self, ohms: f64, gap_mm: f64) -> Option<f64> {
        solve(|w| self.differential_ohms(w, gap_mm), ohms)
    }

    pub fn gap_for_differential(&self, ohms: f64, width_mm: f64) -> Option<f64> {
        let (low, high) = (0.01, 20.0);
        let at = |g: f64| self.differential_ohms(width_mm, g);

        if !(at(low) <= ohms && ohms <= at(high)) {
            return None;
        }

        Some(bisect(low, high, |g| at(g) < ohms))
    }
}

fn solve(ohms_at: impl Fn(f64) -> f64, ohms: f64) -> Option<f64> {
    let (narrow, wide) = (0.001, 50.0);

    if !(ohms_at(wide) <= ohms && ohms <= ohms_at(narrow)) {
        return None;
    }

    Some(bisect(narrow, wide, |w| ohms_at(w) > ohms))
}

fn bisect(mut low: f64, mut high: f64, go_up: impl Fn(f64) -> bool) -> f64 {
    for _ in 0..100 {
        let mid = 0.5 * (low + high);

        if go_up(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }

    0.5 * (low + high)
}

fn microstrip(width: f64, height: f64, thickness: f64, er: f64) -> f64 {
    let u = width / height;
    let t = thickness / height;
    let du1 = if t > 0.0 {
        let coth = 1.0 / (6.517 * u).sqrt().tanh();

        t / PI * (1.0 + 4.0 * E / (t * coth * coth)).ln()
    } else {
        0.0
    };
    let dur = 0.5 * (1.0 + 1.0 / (er - 1.0).sqrt().cosh()) * du1;
    let (u1, ur) = (u + du1, u + dur);
    let z01 = |u: f64| {
        let f = 6.0 + (2.0 * PI - 6.0) * (-(30.666 / u).powf(0.7528)).exp();

        FREE_SPACE_OHMS / (2.0 * PI) * (f / u + (1.0 + 4.0 / (u * u)).sqrt()).ln()
    };
    let effective = |u: f64| {
        let a = 1.0
            + ((u.powi(4) + (u / 52.0).powi(2)) / (u.powi(4) + 0.432)).ln() / 49.0
            + (1.0 + (u / 18.1).powi(3)).ln() / 18.7;
        let b = 0.564 * ((er - 0.9) / (er + 3.0)).powf(0.053);

        (er + 1.0) / 2.0 + (er - 1.0) / 2.0 * (1.0 + 10.0 / u).powf(-a * b)
    };

    z01(ur) * z01(ur) / (z01(u1) * effective(ur).sqrt())
}

fn symmetric_stripline(width: f64, spacing: f64, thickness: f64, er: f64) -> f64 {
    let free = spacing - thickness;
    let effective_width = if thickness > 0.0 {
        let x = thickness / spacing;
        let m = 6.0 / (3.0 + 2.0 * thickness / free);
        let term = (x / (2.0 - x)).powi(2) + (0.0796 * x / (width / spacing + 1.1 * x)).powf(m);

        width + free * x / PI * (1.0 - 0.5 * term.ln())
    } else {
        width
    };
    let ratio = 4.0 * free / (PI * effective_width);

    30.0 / er.sqrt() * (1.0 + ratio * (2.0 * ratio + ((2.0 * ratio).powi(2) + 6.27).sqrt())).ln()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Target {
    pub width_mm: Option<f64>,
    pub ohms: Option<f64>,
    pub diff_ohms: Option<f64>,
    pub gap_mm: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub struct Design {
    pub width_mm: f64,
    pub ohms: f64,
    pub delay_ps_per_mm: f64,
    pub gap_mm: Option<f64>,
    pub diff_ohms: Option<f64>,
}

pub fn geometry(
    height_mm: Option<f64>,
    above_mm: Option<f64>,
    below_mm: Option<f64>,
) -> Result<Geometry, String> {
    match (height_mm, above_mm, below_mm) {
        (Some(height_mm), None, None) => Ok(Geometry::Microstrip { height_mm }),
        (None, Some(above_mm), Some(below_mm)) => Ok(Geometry::Stripline { above_mm, below_mm }),
        _ => Err("give the height for microstrip, or above and below for stripline".to_string()),
    }
}

impl Stackup {
    pub fn design(&self, target: &Target) -> Result<Design, String> {
        let unreachable = |what: &str| format!("no {what} reaches the target impedance");
        let width_mm = match (
            target.width_mm,
            target.ohms,
            target.diff_ohms,
            target.gap_mm,
        ) {
            (Some(w), _, _, _) => w,
            (None, Some(z), _, _) => self.width_for(z).ok_or_else(|| unreachable("width"))?,
            (None, None, Some(zd), Some(g)) => self
                .width_for_differential(zd, g)
                .ok_or_else(|| unreachable("width"))?,
            _ => {
                return Err(
                    "give a width, a target impedance, or a differential target with a gap"
                        .to_string(),
                );
            }
        };
        let gap_mm = match (target.gap_mm, target.diff_ohms) {
            (Some(g), _) => Some(g),
            (None, Some(zd)) => Some(
                self.gap_for_differential(zd, width_mm)
                    .ok_or_else(|| unreachable("gap"))?,
            ),
            (None, None) => None,
        };

        Ok(Design {
            width_mm,
            ohms: self.single_ended_ohms(width_mm),
            delay_ps_per_mm: self.delay_ps_per_mm(width_mm),
            gap_mm,
            diff_ohms: gap_mm.map(|g| self.differential_ohms(width_mm, g)),
        })
    }
}
