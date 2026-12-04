// ported from: rules/DifferentialPair.java

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairNet {
    pub net_number: i32,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DifferentialPair {
    pub positive_net: PairNet,
    pub negative_net: PairNet,
    pub base_name: String,
    pub coupled_spacing: f64,
    pub max_skew: f64,
}

impl DifferentialPair {
    pub fn new(
        positive_net: PairNet,
        negative_net: PairNet,
        base_name: String,
        coupled_spacing: f64,
        max_skew: f64,
    ) -> Result<DifferentialPair, String> {
        if positive_net.net_number == negative_net.net_number {
            return Err(format!(
                "positiveNet and negativeNet cannot be the same net: {}",
                positive_net.name
            ));
        }

        Ok(DifferentialPair {
            positive_net,
            negative_net,
            base_name,
            coupled_spacing: if coupled_spacing < 0.0 {
                0.0
            } else {
                coupled_spacing
            },
            max_skew: if max_skew < 0.0 { 0.0 } else { max_skew },
        })
    }

    fn matches(side: &PairNet, net: &PairNet) -> bool {
        side.net_number == net.net_number || side.name == net.name
    }

    pub fn contains(&self, net: &PairNet) -> bool {
        Self::matches(&self.positive_net, net) || Self::matches(&self.negative_net, net)
    }

    pub fn partner(&self, net: &PairNet) -> Option<&PairNet> {
        if Self::matches(&self.positive_net, net) {
            Some(&self.negative_net)
        } else if Self::matches(&self.negative_net, net) {
            Some(&self.positive_net)
        } else {
            None
        }
    }

    pub fn is_positive(&self, net: &PairNet) -> bool {
        Self::matches(&self.positive_net, net)
    }

    pub fn is_negative(&self, net: &PairNet) -> bool {
        Self::matches(&self.negative_net, net)
    }

    pub fn has_coupled_spacing(&self) -> bool {
        self.coupled_spacing > 0.0
    }

    pub fn has_max_skew(&self) -> bool {
        self.max_skew > 0.0
    }

    pub fn with_coupled_spacing(&self, spacing: f64) -> DifferentialPair {
        DifferentialPair {
            coupled_spacing: if spacing < 0.0 { 0.0 } else { spacing },
            ..self.clone()
        }
    }

    pub fn with_max_skew(&self, max_skew: f64) -> DifferentialPair {
        DifferentialPair {
            max_skew: if max_skew < 0.0 { 0.0 } else { max_skew },
            ..self.clone()
        }
    }
}
