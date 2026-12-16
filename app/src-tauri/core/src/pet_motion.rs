//! Activity-driven pet poses, independent of either desktop renderer.
use crate::activity::Session;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub enum State {
    #[default]
    #[serde(rename = "idle")]
    Idle,
    #[serde(rename = "running")]
    Working,
    #[serde(rename = "waiting")]
    Waiting,
    #[serde(rename = "review")]
    Review,
    #[serde(rename = "jumping")]
    Completed,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "waving")]
    Waving,
    #[serde(rename = "running-right")]
    MovingRight,
    #[serde(rename = "running-left")]
    MovingLeft,
}
impl State {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "idle" => Self::Idle,
            "running" => Self::Working,
            "waiting" => Self::Waiting,
            "review" => Self::Review,
            "jumping" => Self::Completed,
            "failed" => Self::Failed,
            "waving" => Self::Waving,
            "running-right" => Self::MovingRight,
            "running-left" => Self::MovingLeft,
            _ => return None,
        })
    }
    pub fn row(self) -> usize {
        match self {
            Self::Idle => 0,
            Self::MovingRight => 1,
            Self::MovingLeft => 2,
            Self::Waving => 3,
            Self::Completed => 4,
            Self::Failed => 5,
            Self::Waiting => 6,
            Self::Working => 7,
            Self::Review => 8,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Working => "Working",
            Self::Waiting => "Needs input",
            Self::Review => "Reviewing",
            Self::Completed => "Task complete",
            Self::Failed => "Failed",
            Self::Waving => "Ready",
            Self::MovingRight | Self::MovingLeft => "Moving",
        }
    }
    /// The documented Codex row timing, with a safe default for longer Claude rows.
    pub fn frame_ms(self, index: usize, count: usize) -> u64 {
        if self == Self::Idle {
            return [280, 110, 110, 140, 140, 320]
                .get(index)
                .copied()
                .unwrap_or(160);
        }
        let last = index + 1 == count;
        match self {
            Self::Working | Self::MovingRight | Self::MovingLeft => {
                if last {
                    220
                } else {
                    120
                }
            }
            Self::Waiting => {
                if last {
                    260
                } else {
                    150
                }
            }
            Self::Review => {
                if last {
                    280
                } else {
                    150
                }
            }
            Self::Failed => {
                if last {
                    240
                } else {
                    140
                }
            }
            _ => {
                if last {
                    280
                } else {
                    140
                }
            }
        }
    }
}
#[derive(Default)]
pub struct Animator {
    known: HashMap<String, String>,
    greeting_until: Option<f64>,
    complete_until: f64,
    movement: Option<(State, f64)>,
    reaction: Option<(State, f64)>,
}
impl Animator {
    pub fn completed(&mut self, now: f64) {
        self.complete_until = now + 2.4;
    }
    pub fn moving(&mut self, dx: f64, now: f64) {
        if dx.abs() > 0.5 {
            self.movement = Some((
                if dx > 0.0 {
                    State::MovingRight
                } else {
                    State::MovingLeft
                },
                now + 0.35,
            ));
        }
    }
    pub fn react(&mut self, state: State, now: f64, duration: f64) {
        self.reaction = Some((state, now + duration.clamp(0.0, 6.0)));
    }
    pub fn update(&mut self, sessions: &[Session], manual_focus: bool, now: f64) -> State {
        let seeded = self.greeting_until.is_some();
        if !seeded {
            self.greeting_until = Some(now + 1.0);
        }
        for session in sessions {
            if seeded
                && session.status == "idle"
                && self
                    .known
                    .get(&session.id)
                    .is_some_and(|s| matches!(s.as_str(), "running" | "waiting"))
            {
                self.completed(now);
            }
        }
        self.known
            .retain(|id, _| sessions.iter().any(|s| &s.id == id));
        for session in sessions {
            if self.known.get(&session.id) != Some(&session.status) {
                self.known
                    .insert(session.id.clone(), session.status.clone());
            }
        }
        if let Some((state, until)) = self.movement
            && now < until
        {
            return state;
        }
        if let Some((state, until)) = self.reaction
            && now < until
        {
            return state;
        }
        if sessions.iter().any(|s| s.status == "waiting") {
            return State::Waiting;
        }
        if now < self.complete_until {
            return State::Completed;
        }
        if manual_focus {
            return State::Working;
        }
        if sessions.iter().filter(|s| s.status == "running").any(|s| {
            let action = s.action.to_ascii_lowercase();
            [
                "review",
                "checking",
                "verifying",
                "running tests",
                "testing",
            ]
            .iter()
            .any(|prefix| action.starts_with(prefix))
        }) {
            return State::Review;
        }
        if sessions.iter().any(|s| s.status == "running") {
            return State::Working;
        }
        if sessions.iter().any(|s| s.status == "error") {
            return State::Failed;
        }
        if now < self.greeting_until.unwrap_or(0.0) {
            State::Waving
        } else {
            State::Idle
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn session(status: &str) -> Session {
        Session {
            id: "codex:one".into(),
            source: "Codex".into(),
            title: "Task".into(),
            status: status.into(),
            action: String::new(),
            observed: 0,
        }
    }
    #[test]
    fn live_work_takes_priority_over_historical_errors() {
        let mut animator = Animator::default();
        let mut failed = session("error");
        failed.id = "old:error".into();
        let running = session("running");
        assert_eq!(
            animator.update(&[failed.clone(), running], false, 0.0),
            State::Working
        );
        assert_eq!(
            animator.update(&[failed.clone()], true, 1.0),
            State::Working
        );
        assert_eq!(animator.update(&[failed], false, 4.0), State::Failed);
    }
    #[test]
    fn historical_completed_sessions_do_not_celebrate_at_startup() {
        let mut a = Animator::default();
        a.update(&[session("idle")], false, 0.0);
        assert_eq!(a.update(&[session("idle")], false, 2.0), State::Idle);
    }
    #[test]
    fn work_completion_is_a_short_reaction_then_idle() {
        let mut a = Animator::default();
        assert_eq!(a.update(&[session("running")], false, 0.0), State::Working);
        assert_eq!(a.update(&[session("idle")], false, 1.0), State::Completed);
        assert_eq!(a.update(&[session("idle")], false, 4.0), State::Idle);
    }
    #[test]
    fn pausing_manual_focus_does_not_celebrate() {
        let mut a = Animator::default();
        assert_eq!(a.update(&[], true, 0.0), State::Working);
        assert_eq!(a.update(&[], false, 2.0), State::Idle);
        a.completed(3.0);
        assert_eq!(a.update(&[], false, 3.0), State::Completed);
    }
    #[test]
    fn waiting_sessions_override_background_work() {
        let mut a = Animator::default();
        assert_eq!(a.update(&[session("error")], false, 0.0), State::Failed);
        assert_eq!(a.update(&[session("waiting")], true, 1.0), State::Waiting);
        assert_eq!(a.update(&[session("unknown")], false, 3.0), State::Idle);
    }
    #[test]
    fn drag_is_directional_and_expires() {
        let mut a = Animator::default();
        a.update(&[], false, 0.0);
        a.moving(-2.0, 2.0);
        assert_eq!(a.update(&[], true, 2.1), State::MovingLeft);
        a.moving(2.0, 2.2);
        assert_eq!(a.update(&[], true, 2.3), State::MovingRight);
        assert_eq!(a.update(&[], true, 3.0), State::Working);
    }
    #[test]
    fn review_and_explicit_reactions_return_to_live_state() {
        let mut a = Animator::default();
        let mut s = session("running");
        s.action = "Running tests".into();
        assert_eq!(a.update(&[s.clone()], false, 0.0), State::Review);
        a.react(State::Waving, 1.0, 1.0);
        assert_eq!(a.update(&[s.clone()], false, 1.1), State::Waving);
        assert_eq!(a.update(&[s], false, 3.0), State::Review);
    }
    #[test]
    fn disappearing_or_stale_sessions_do_not_celebrate() {
        let mut a = Animator::default();
        a.update(&[session("running")], false, 0.0);
        assert_eq!(a.update(&[], false, 2.0), State::Idle);
        a.update(&[session("running")], false, 3.0);
        assert_eq!(a.update(&[session("unknown")], false, 4.0), State::Idle);
    }
}
