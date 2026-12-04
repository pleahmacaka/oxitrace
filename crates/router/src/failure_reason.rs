// ported from: autoroute/FailureReason.java

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureCategory {
    Design,
    Rules,
    Congestion,
    Interrupted,
    Internal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FailureType {
    ClearanceWalkedExhausted,
    TimeLimitExceeded,
    InitializationFailed,
    NoValidDestinationItems,
    StartPinEscapeFailed,
    ViaPlacementBlocked,
    MaxRipupDepthReached,
    LayerRestrictionConflict,
    ConnectionInsertionFailed,
    StrictDrcRejected,
    UnexpectedException,
    TraceWidthTooWide,
    RipupDisallowed,
    RipupBlocked,
    DesignBlocked,
}

impl FailureType {
    fn traits(self) -> (FailureCategory, bool, bool) {
        use FailureCategory::*;

        match self {
            FailureType::ClearanceWalkedExhausted => (Congestion, true, false),
            FailureType::TimeLimitExceeded => (Interrupted, false, false),
            FailureType::InitializationFailed => (Internal, false, false),
            FailureType::NoValidDestinationItems => (Design, false, true),
            FailureType::StartPinEscapeFailed => (Congestion, true, false),
            FailureType::ViaPlacementBlocked => (Congestion, true, false),
            FailureType::MaxRipupDepthReached => (Congestion, true, false),
            FailureType::LayerRestrictionConflict => (Rules, false, true),
            FailureType::ConnectionInsertionFailed => (Internal, false, false),
            FailureType::StrictDrcRejected => (Congestion, true, false),
            FailureType::UnexpectedException => (Internal, false, false),
            FailureType::TraceWidthTooWide => (Rules, false, true),
            FailureType::RipupDisallowed => (Congestion, true, false),
            FailureType::RipupBlocked => (Congestion, true, false),
            FailureType::DesignBlocked => (Design, false, true),
        }
    }

    pub fn category(self) -> FailureCategory {
        self.traits().0
    }

    pub fn is_retryable_with_ripup(self) -> bool {
        self.traits().1
    }

    pub fn is_permanent_board_or_rule_blocker(self) -> bool {
        self.traits().2
    }

    pub fn name(self) -> &'static str {
        match self {
            FailureType::ClearanceWalkedExhausted => "CLEARANCE_WALKED_EXHAUSTED",
            FailureType::TimeLimitExceeded => "TIME_LIMIT_EXCEEDED",
            FailureType::InitializationFailed => "INITIALIZATION_FAILED",
            FailureType::NoValidDestinationItems => "NO_VALID_DESTINATION_ITEMS",
            FailureType::StartPinEscapeFailed => "START_PIN_ESCAPE_FAILED",
            FailureType::ViaPlacementBlocked => "VIA_PLACEMENT_BLOCKED",
            FailureType::MaxRipupDepthReached => "MAX_RIPUP_DEPTH_REACHED",
            FailureType::LayerRestrictionConflict => "LAYER_RESTRICTION_CONFLICT",
            FailureType::ConnectionInsertionFailed => "CONNECTION_INSERTION_FAILED",
            FailureType::StrictDrcRejected => "STRICT_DRC_REJECTED",
            FailureType::UnexpectedException => "UNEXPECTED_EXCEPTION",
            FailureType::TraceWidthTooWide => "TRACE_WIDTH_TOO_WIDE",
            FailureType::RipupDisallowed => "RIPUP_DISALLOWED",
            FailureType::RipupBlocked => "RIPUP_BLOCKED",
            FailureType::DesignBlocked => "DESIGN_BLOCKED",
        }
    }

    pub fn message_key(self) -> String {
        format!("failure_type_{}", self.name().to_lowercase())
    }

    pub fn guidance_key(self) -> String {
        format!("failure_guidance_{}", self.name().to_lowercase())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FailureContext {
    pub net_number: Option<i32>,
    pub layer_index: Option<i32>,
    pub attempted_vias: Option<i32>,
    pub rejected_start_doors: Option<i32>,
    pub blocked_obstacles: Option<i32>,
}

impl FailureContext {
    pub const EMPTY: FailureContext = FailureContext {
        net_number: None,
        layer_index: None,
        attempted_vias: None,
        rejected_start_doors: None,
        blocked_obstacles: None,
    };

    pub fn is_empty(&self) -> bool {
        *self == FailureContext::EMPTY
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureReason {
    pub failure_type: FailureType,
    pub description: String,
    pub context: FailureContext,
}

impl FailureReason {
    pub fn new(failure_type: FailureType, description: impl Into<String>) -> FailureReason {
        FailureReason::with_context(failure_type, description, FailureContext::EMPTY)
    }

    pub fn with_context(
        failure_type: FailureType,
        description: impl Into<String>,
        context: FailureContext,
    ) -> FailureReason {
        FailureReason {
            failure_type,
            description: description.into(),
            context,
        }
    }
}
