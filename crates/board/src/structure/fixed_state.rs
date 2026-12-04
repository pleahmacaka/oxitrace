// ported from: board/model/structure/FixedState.java

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FixedState {
    Unfixed,
    ShoveFixed,
    UserFixed,
    SystemFixed,
    InputFixed,
}

impl FixedState {
    pub fn is_fix(self) -> bool {
        self == FixedState::SystemFixed || self == FixedState::InputFixed
    }

    pub fn is_preserved_route(self) -> bool {
        self == FixedState::UserFixed || self == FixedState::InputFixed
    }
}
