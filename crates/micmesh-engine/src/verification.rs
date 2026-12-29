//! A strictly timed output gate. Inference runs elsewhere. Neither a match
//! for a different utterance nor a late match can open the live microphone.
use micmesh_core::{Frame, HOP, array::Id};
use std::collections::VecDeque;

/// Experimental operating point for CAM++ only. A cosine score is not an
/// identity guarantee. Replay and speech overlap require separate evaluation.
pub const STRICT_MATCH: f32 = 0.55;
pub fn strict_match(score: f32) -> bool {
    (STRICT_MATCH..=1.).contains(&score)
}
pub const NATURAL_WINDOW: usize = 150;
pub const NATURAL_EXPIRY: u64 = 220;
/// A soft, bounded selection preference. It never authorizes a strict segment.
pub fn natural_bias(similarity: f32) -> f32 {
    if !similarity.is_finite() {
        return 0.;
    }
    ((similarity - 0.32) * 3.5).clamp(0., 1.)
}
pub const WINDOW: usize = 100;
pub const GRACE: usize = 15;
pub const DELAY: usize = WINDOW + GRACE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub revision: u64,
    pub source: Id,
    pub first_tick: u64,
}
pub struct Request {
    pub ticket: Ticket,
    pub samples: Vec<f32>,
}

pub struct StrictGate {
    revision: u64,
    next: u64,
    origin: Option<Ticket>,
    collecting: Vec<f32>,
    pending: VecDeque<(Ticket, Frame)>,
    approved: VecDeque<Ticket>,
    playing: Option<(Ticket, bool)>,
}
impl StrictGate {
    pub fn new(revision: u64) -> Self {
        Self {
            revision,
            next: 0,
            origin: None,
            collecting: Vec::with_capacity(WINDOW * HOP),
            pending: VecDeque::with_capacity(DELAY + 1),
            approved: VecDeque::with_capacity(2),
            playing: None,
        }
    }

    /// Only allow a whole segment if evidence arrived before its first sample
    /// was due. A late positive cannot unmute the remainder of a rejected word.
    pub fn approve(&mut self, ticket: Ticket) -> bool {
        if ticket.revision != self.revision
            || self.next > ticket.first_tick.saturating_add(DELAY as u64)
            || self.next < ticket.first_tick.saturating_add(WINDOW as u64)
            || !self.pending.iter().any(|(key, _)| *key == ticket)
            || self.approved.contains(&ticket)
        {
            return false;
        }
        self.approved.push_back(ticket);
        true
    }

    pub fn push(&mut self, source: Option<Id>, audio: Frame) -> (Frame, Option<Request>, bool) {
        if self
            .pending
            .back()
            .is_some_and(|(t, _)| Some(t.source) != source)
        {
            self.pending.clear();
            self.collecting.clear();
            self.approved.clear();
            self.playing = None;
            self.origin = None;
        }
        let mut request = None;
        if let Some(id) = source {
            let key = *self.origin.get_or_insert(Ticket {
                source: id,
                revision: self.revision,
                first_tick: self.next,
            });
            self.pending.push_back((key, audio));
            self.collecting.extend_from_slice(&audio);
            if self.collecting.len() == WINDOW * HOP {
                request = Some(Request {
                    ticket: key,
                    samples: std::mem::replace(
                        &mut self.collecting,
                        Vec::with_capacity(WINDOW * HOP),
                    ),
                });
                self.origin = None;
            }
        }
        self.next += 1;
        if self.pending.len() <= DELAY {
            return ([0.; HOP], request, false);
        }
        let (key, frame) = self.pending.pop_front().unwrap();
        if self.playing.is_none_or(|(t, _)| t != key) {
            let permit = self
                .approved
                .iter()
                .position(|t| *t == key)
                .and_then(|i| self.approved.remove(i))
                .is_some();
            self.playing = Some((key, permit));
        }
        let permit = self.playing.is_some_and(|(_, ok)| ok);
        (if permit { frame } else { [0.; HOP] }, request, permit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preference_is_finite_and_thresholds_remain_distinct() {
        for bad in [-1., 0., f32::NAN, f32::INFINITY] {
            assert_eq!(natural_bias(bad), 0.);
        }
        assert_eq!(natural_bias(0.99), 1.);
        let ambiguous = 0.5142;
        assert!(natural_bias(ambiguous) > 0. && !strict_match(ambiguous));
        assert!(strict_match(STRICT_MATCH));
        assert!(!strict_match(f32::NAN) && !strict_match(f32::INFINITY));
    }
    #[test]
    fn no_leak_on_late_reply_or_template_change() {
        let mut gate = StrictGate::new(5);
        let mut last = None;
        for i in 0..DELAY + 1 {
            let (y, job, _) = gate.push(Some(3), [0.6; HOP]);
            if let Some(job) = job {
                last = Some(job.ticket);
            }
            assert_eq!(y, [0.; HOP], "tick {i}");
        }
        assert!(!gate.approve(last.unwrap()));
        let mut fresh = StrictGate::new(6);
        assert!(!fresh.approve(last.unwrap()));
        for _ in 0..2 * DELAY {
            assert_eq!(fresh.push(Some(3), [0.8; HOP]).0, [0.; HOP]);
        }
    }
    #[test]
    fn switching_at_window_boundary_revokes_pending_audio() {
        for source in [None, Some(8)] {
            let mut g = StrictGate::new(1);
            let mut ticket = None;
            for _ in 0..WINDOW {
                let (_, job, _) = g.push(Some(7), [0.5; HOP]);
                if let Some(job) = job {
                    ticket = Some(job.ticket);
                }
            }
            assert!(g.approve(ticket.unwrap()));
            for _ in 0..DELAY * 2 {
                assert!(!g.push(source, [0.3; HOP]).2);
            }
        }
    }
    #[test]
    fn permit_only_exact_window_then_close() {
        let mut gate = StrictGate::new(6);
        for i in 0..DELAY + WINDOW * 2 {
            let (y, job, open) = gate.push(Some(2), [0.5; HOP]);
            if let Some(job) = job
                && job.ticket.first_tick == 0
            {
                assert!(!gate.approve(Ticket {
                    source: 3,
                    ..job.ticket
                }));
                assert!(gate.approve(job.ticket));
            }
            assert_eq!(open, (DELAY..DELAY + WINDOW).contains(&i));
            assert_eq!(y, [if open { 0.5 } else { 0. }; HOP]);
        }
    }
}
