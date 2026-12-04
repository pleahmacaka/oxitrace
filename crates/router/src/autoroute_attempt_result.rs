// ported from: autoroute/AutorouteAttemptResult.java, autoroute/AutorouteAttemptState.java

use std::fmt;

use crate::failure_reason::FailureReason;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AutorouteAttemptState {
    Unknown,
    Skipped,
    NoUnconnectedNets,
    ConnectedToPlane,
    AlreadyConnected,
    NoConnections,
    Routed,
    Failed,
    InsertError,
}

impl AutorouteAttemptState {
    pub fn name(self) -> &'static str {
        match self {
            AutorouteAttemptState::Unknown => "UNKNOWN",
            AutorouteAttemptState::Skipped => "SKIPPED",
            AutorouteAttemptState::NoUnconnectedNets => "NO_UNCONNECTED_NETS",
            AutorouteAttemptState::ConnectedToPlane => "CONNECTED_TO_PLANE",
            AutorouteAttemptState::AlreadyConnected => "ALREADY_CONNECTED",
            AutorouteAttemptState::NoConnections => "NO_CONNECTIONS",
            AutorouteAttemptState::Routed => "ROUTED",
            AutorouteAttemptState::Failed => "FAILED",
            AutorouteAttemptState::InsertError => "INSERT_ERROR",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutorouteAttemptResult {
    pub state: AutorouteAttemptState,
    pub details: String,
    pub failure_reason: Option<FailureReason>,
}

impl AutorouteAttemptResult {
    pub fn new(state: AutorouteAttemptState) -> AutorouteAttemptResult {
        AutorouteAttemptResult::with_details(state, "")
    }

    pub fn with_details(
        state: AutorouteAttemptState,
        details: impl Into<String>,
    ) -> AutorouteAttemptResult {
        AutorouteAttemptResult {
            state,
            details: details.into(),
            failure_reason: None,
        }
    }

    pub fn failed(details: impl Into<String>, reason: FailureReason) -> AutorouteAttemptResult {
        AutorouteAttemptResult {
            state: AutorouteAttemptState::Failed,
            details: details.into(),
            failure_reason: Some(reason),
        }
    }
}

impl fmt::Display for AutorouteAttemptResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.state.name(), self.details)
    }
}
