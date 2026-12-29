//! A single source of truth for capture and delivery. The UI observes this
//! state. Closing a window never ends a client's session.

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Transport {
    BuiltIn,
    Usb,
    Bluetooth,
    Continuity,
    Virtual,
    Aggregate,
    Unknown,
    Own,
}

#[derive(Debug, Copy, Clone, Default, Eq, PartialEq)]
pub enum Choice {
    #[default]
    Auto,
    Include,
    Exclude,
}

impl Transport {
    pub fn enabled(self, option: Choice) -> bool {
        match (self, option) {
            (Self::Own | Self::Aggregate, _) | (_, Choice::Exclude) => false,
            (_, Choice::Include) => true,
            (_, Choice::Auto) => matches!(self, Self::BuiltIn | Self::Usb),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Demand {
    pub running: bool,
    pub permission: bool,
    pub clients: usize,
    pub muted: bool,
    pub warm: bool,
    pub listen: bool,
    pub enroll: bool,
    pub suspended: bool,
    pub strict: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunState {
    #[default]
    Off,
    Restricted,
    Muted,
    Standby,
    Warm,
    Monitor,
    Enroll,
    Active,
    Strict,
}
impl RunState {
    pub fn capture(self) -> bool {
        matches!(
            self,
            Self::Warm | Self::Monitor | Self::Enroll | Self::Active | Self::Strict
        )
    }
    pub fn program(self) -> bool {
        matches!(self, Self::Active | Self::Strict)
    }
}

impl Demand {
    pub fn state(self) -> RunState {
        if !self.running || self.suspended {
            return RunState::Off;
        }
        if self.muted {
            return RunState::Muted;
        }
        if !self.permission {
            return RunState::Restricted;
        }
        if self.enroll {
            return RunState::Enroll;
        }
        if self.clients != 0 {
            return if self.strict {
                RunState::Strict
            } else {
                RunState::Active
            };
        }
        if self.listen {
            return RunState::Monitor;
        }
        if self.warm {
            return RunState::Warm;
        }
        RunState::Standby
    }
}

#[derive(Debug, Default)]
pub struct Policy {
    generation: u64,
    state: RunState,
}
impl Policy {
    /// True on an audio boundary. The caller must first revoke queued media
    /// and then reset all stages, including any output rate conversion.
    pub fn update(&mut self, demand: Demand) -> bool {
        let next = demand.state();
        if next == self.state {
            return false;
        }
        self.state = next;
        self.invalidate();
        true
    }
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn state(&self) -> RunState {
        self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn demand_and_privacy_have_separate_lifetimes() {
        let mut p = Policy::default();
        let mut d = Demand {
            running: true,
            permission: true,
            ..Default::default()
        };
        p.update(d);
        assert_eq!(p.state(), RunState::Standby);
        d.warm = true;
        p.update(d);
        assert!(p.state().capture() && !p.state().program());
        d.clients = 1;
        assert!(p.update(d));
        let first = p.generation();
        d.clients = 2;
        assert!(!p.update(d));
        d.clients = 1;
        assert!(!p.update(d));
        assert_eq!(p.generation(), first);
        d.enroll = true;
        p.update(d);
        assert!(!p.state().program());
        d.muted = true;
        d.listen = true;
        p.update(d);
        assert!(!p.state().capture());
        d.muted = false;
        d.permission = false;
        p.update(d);
        assert!(!p.state().capture());
        d.permission = true;
        d.suspended = true;
        p.update(d);
        assert!(!p.state().capture());
        assert_ne!(p.generation(), first);
    }
    #[test]
    fn unknown_is_not_a_physical_mic_by_default() {
        for p in [Transport::BuiltIn, Transport::Usb] {
            assert!(p.enabled(Choice::Auto));
            assert!(!p.enabled(Choice::Exclude));
        }
        for p in [
            Transport::Unknown,
            Transport::Bluetooth,
            Transport::Continuity,
            Transport::Virtual,
        ] {
            assert!(!p.enabled(Choice::Auto));
            assert!(p.enabled(Choice::Include));
        }
        assert!(!Transport::Own.enabled(Choice::Include));
        assert!(!Transport::Aggregate.enabled(Choice::Include));
    }
}
