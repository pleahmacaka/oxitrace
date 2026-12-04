// ported from: rules/DifferentialPairDetector.java

use std::collections::{HashMap, HashSet};

use super::board_rules::BoardRules;
use super::differential_pair::{DifferentialPair, PairNet};
use super::net::Net;
use super::nets::Nets;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Polarity {
    Positive,
    Negative,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SuffixStyle {
    PN,
    DpDm,
    DPlusMinus,
    PlusMinus,
    PosNeg,
    BareDPlusMinus,
    PNUndelimited,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedNetInfo {
    pub base_name: String,
    pub polarity: Polarity,
    pub style: SuffixStyle,
}

const DELIMITED_PATTERNS: [(&str, &str, SuffixStyle); 5] = [
    ("POS", "NEG", SuffixStyle::PosNeg),
    ("DP", "DM", SuffixStyle::DpDm),
    ("D+", "D-", SuffixStyle::DPlusMinus),
    ("P", "N", SuffixStyle::PN),
    ("+", "-", SuffixStyle::PlusMinus),
];

fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

fn is_blank(s: &str) -> bool {
    s.chars().all(char::is_whitespace)
}

fn local_name(upper: &str) -> &str {
    upper.rsplit('/').next().unwrap_or(upper)
}

fn is_power_rail(name: &str) -> bool {
    let bytes = name.as_bytes();
    let is_v = |c: u8| c == b'V' || c == b'v';
    let mut i = 0;

    if bytes.first().is_some_and(|&c| c == b'+' || c == b'-') {
        i += 1;
    }

    let digits_start = i;

    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }

    if i == digits_start {
        return false;
    }

    match &bytes[i..] {
        [] => true,
        [first, tail @ ..] if *first == b'.' || is_v(*first) => {
            let digits = tail.iter().take_while(|c| c.is_ascii_digit()).count();

            match &tail[digits..] {
                [] => true,
                [last] => is_v(*last),
                _ => false,
            }
        }
        _ => false,
    }
}

pub fn is_excluded_net(net_name: &str) -> bool {
    if is_blank(net_name) {
        return true;
    }

    let upper = java_trim(net_name).to_uppercase();
    let local = local_name(&upper);

    if is_power_rail(local) {
        return true;
    }

    const EQUALS: [&str; 13] = [
        "GND", "GROUND", "VCC", "VDD", "VSS", "VBUS", "VBAT", "V+", "V-", "VS+", "VS-", "PWR",
        "POWER",
    ];
    const STARTS: [&str; 10] = [
        "GND_", "GND-", "VCC_", "VDD_", "VSS_", "VBUS_", "VBAT_", "BAT", "VIN", "VOUT",
    ];
    const ENDS: [&str; 4] = ["GND", "VCC", "VDD", "VSS"];

    EQUALS.contains(&local)
        || STARTS.iter().any(|s| local.starts_with(s))
        || ENDS.iter().any(|s| local.ends_with(s))
}

fn try_extract_delimited(
    trimmed: &[char],
    upper: &str,
    pos_token: &str,
    neg_token: &str,
    style: SuffixStyle,
) -> Option<ExtractedNetInfo> {
    let (polarity, token_len) = if upper.ends_with(pos_token) {
        (Polarity::Positive, pos_token.chars().count())
    } else if upper.ends_with(neg_token) {
        (Polarity::Negative, neg_token.chars().count())
    } else {
        return None;
    };
    let delim_index = trimmed.len().checked_sub(token_len + 1)?;
    let delim = trimmed[delim_index];

    if delim != '_' && delim != '.' {
        return None;
    }

    let base: String = trimmed[..delim_index].iter().collect();

    (!base.is_empty() && !is_excluded_net(&base)).then_some(ExtractedNetInfo {
        base_name: base,
        polarity,
        style,
    })
}

pub fn extract(net_name: &str) -> Option<ExtractedNetInfo> {
    if is_blank(net_name) || is_excluded_net(net_name) {
        return None;
    }

    let trimmed = java_trim(net_name);
    let upper = trimmed.to_uppercase();
    let chars: Vec<char> = trimmed.chars().collect();

    for (pos_token, neg_token, style) in DELIMITED_PATTERNS {
        if let Some(info) = try_extract_delimited(&chars, &upper, pos_token, neg_token, style) {
            return Some(info);
        }
    }

    let polarity = match local_name(&upper) {
        "D+" => Polarity::Positive,
        "D-" => Polarity::Negative,
        _ => return None,
    };

    Some(ExtractedNetInfo {
        base_name: chars[..chars.len() - 1].iter().collect(),
        polarity,
        style: SuffixStyle::BareDPlusMinus,
    })
}

fn extract_undelimited(net_name: &str) -> Option<ExtractedNetInfo> {
    if is_excluded_net(net_name) {
        return None;
    }

    let trimmed = java_trim(net_name);
    let upper = trimmed.to_uppercase();

    if !upper.ends_with('P') && !upper.ends_with('N') {
        return None;
    }

    let chars: Vec<char> = trimmed.chars().collect();
    let base_chars = &chars[..chars.len() - 1];
    let local_start = base_chars
        .iter()
        .rposition(|&c| c == '/')
        .map_or(0, |i| i + 1);
    let base: String = base_chars.iter().collect();

    if base_chars.len() < local_start + 1
        || !base_chars.last().is_some_and(|c| c.is_alphanumeric())
        || is_excluded_net(&base)
    {
        return None;
    }

    Some(ExtractedNetInfo {
        base_name: base,
        polarity: if upper.ends_with('P') {
            Polarity::Positive
        } else {
            Polarity::Negative
        },
        style: SuffixStyle::PNUndelimited,
    })
}

struct CandidateEntry<'a> {
    base_name: String,
    style: SuffixStyle,
    positive_net: Option<&'a Net>,
    negative_net: Option<&'a Net>,
    ambiguous: bool,
}

fn record<'a>(slot: &mut Option<&'a Net>, ambiguous: &mut bool, net: &'a Net) {
    match slot {
        Some(existing) => {
            if existing.name != net.name || existing.subnet_number == net.subnet_number {
                *ambiguous = true;
            }
        }
        None => *slot = Some(net),
    }
}

fn pair_net(net: &Net) -> PairNet {
    PairNet {
        net_number: net.net_number,
        name: net.name.clone(),
    }
}

pub fn detect(rules: &BoardRules) -> Vec<DifferentialPair> {
    let pairs = &rules.differential_pairs;
    let mut candidates: Vec<CandidateEntry> = Vec::new();
    let mut candidate_index: HashMap<(String, SuffixStyle), usize> = HashMap::new();

    for i in 1..=rules.nets.max_net_number() {
        let Some(net) = rules.nets.get(i) else {
            continue;
        };

        if !Nets::is_normal_net_number(net.net_number)
            || pairs.find_for_net(net.net_number).is_some()
        {
            continue;
        }

        let Some(info) = extract(&net.name).or_else(|| extract_undelimited(&net.name)) else {
            continue;
        };

        if pairs.get(&info.base_name).is_some() {
            continue;
        }

        let key = (info.base_name.to_lowercase(), info.style);
        let index = *candidate_index.entry(key).or_insert_with(|| {
            candidates.push(CandidateEntry {
                base_name: info.base_name.clone(),
                style: info.style,
                positive_net: None,
                negative_net: None,
                ambiguous: false,
            });
            candidates.len() - 1
        });
        let entry = &mut candidates[index];

        match info.polarity {
            Polarity::Positive => record(&mut entry.positive_net, &mut entry.ambiguous, net),
            Polarity::Negative => record(&mut entry.negative_net, &mut entry.ambiguous, net),
        }
    }

    let mut best_by_base: Vec<(String, usize)> = Vec::new();

    for (index, entry) in candidates.iter().enumerate() {
        if entry.ambiguous || entry.positive_net.is_none() || entry.negative_net.is_none() {
            continue;
        }

        let base_key = entry.base_name.to_lowercase();

        match best_by_base.iter_mut().find(|(k, _)| *k == base_key) {
            Some((_, existing)) => {
                if entry.style < candidates[*existing].style {
                    *existing = index;
                }
            }
            None => best_by_base.push((base_key, index)),
        }
    }

    let mut result = Vec::new();
    let mut taken_nets = HashSet::new();

    for (_, index) in best_by_base {
        let entry = &candidates[index];
        let (Some(positive), Some(negative)) = (entry.positive_net, entry.negative_net) else {
            continue;
        };

        if taken_nets.contains(&positive.net_number) || taken_nets.contains(&negative.net_number) {
            continue;
        }

        if pairs.find_for_net(positive.net_number).is_none()
            && pairs.find_for_net(negative.net_number).is_none()
            && pairs.get(&entry.base_name).is_none()
            && let Ok(pair) = DifferentialPair::new(
                pair_net(positive),
                pair_net(negative),
                entry.base_name.clone(),
                0.0,
                0.0,
            )
        {
            result.push(pair);
            taken_nets.insert(positive.net_number);
            taken_nets.insert(negative.net_number);
        }
    }

    result
}

pub fn detect_and_register(rules: &mut BoardRules) -> Vec<DifferentialPair> {
    let detected = detect(rules);

    for pair in &detected {
        rules
            .differential_pairs
            .add(pair.clone(), &rules.nets)
            .expect("detected pair has no registered net");
    }

    detected
}
