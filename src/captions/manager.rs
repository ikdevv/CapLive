use std::collections::{BTreeMap, VecDeque};

use super::events::SpeechEvent;

/// Finalized lines kept in memory. Older ones are dropped so a multi-hour session stays bounded.
const MAX_FINAL_LINES: usize = 200;

/// One displayable caption line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub is_final: bool,
}

/// Merges recognition events into an ordered caption list.
///
/// * a partial replaces the previous partial of the *same task* (never appends);
/// * a final removes that task's partial and appends permanently;
/// * partials are always shown after finals, ordered by task id, which is chronological
///   because task ids only grow.
#[derive(Default)]
pub struct CaptionManager {
    finals: VecDeque<String>,
    partials: BTreeMap<u64, String>,
    /// Events from tasks below this id are ignored (set by `clear`).
    floor: u64,
}

impl CaptionManager {
    /// Returns true when the visible captions changed.
    pub fn apply(&mut self, event: SpeechEvent) -> bool {
        match event {
            SpeechEvent::Partial { task, text } => {
                if task < self.floor {
                    return false;
                }
                let text = text.trim().to_owned();
                if text.is_empty() {
                    return self.partials.remove(&task).is_some();
                }
                self.partials.insert(task, text.clone()) != Some(text)
            }
            SpeechEvent::Final { task, text } => {
                if task < self.floor {
                    return false;
                }
                let removed = self.partials.remove(&task).is_some();
                let text = text.trim();
                if text.is_empty() {
                    return removed;
                }
                self.finals.push_back(text.to_owned());
                while self.finals.len() > MAX_FINAL_LINES {
                    self.finals.pop_front();
                }
                true
            }
        }
    }

    /// Drops all captions. `floor` is the id of the first task that may still be shown, so the
    /// in-flight task's cumulative partial cannot resurrect text that was just cleared.
    pub fn clear(&mut self, floor: u64) {
        self.finals.clear();
        self.partials.clear();
        self.floor = self.floor.max(floor);
    }

    pub fn lines(&self) -> Vec<Line> {
        let finals = self.finals.iter().map(|t| Line { text: t.clone(), is_final: true });
        let partials = self.partials.values().map(|t| Line { text: t.clone(), is_final: false });
        finals.chain(partials).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn partial(task: u64, t: &str) -> SpeechEvent {
        SpeechEvent::Partial { task, text: t.into() }
    }
    fn fin(task: u64, t: &str) -> SpeechEvent {
        SpeechEvent::Final { task, text: t.into() }
    }
    fn texts(m: &CaptionManager) -> Vec<(String, bool)> {
        m.lines().into_iter().map(|l| (l.text, l.is_final)).collect()
    }

    #[test]
    fn partials_replace_not_append() {
        let mut m = CaptionManager::default();
        assert!(m.apply(partial(1, "hello")));
        assert!(m.apply(partial(1, "hello wor")));
        assert!(!m.apply(partial(1, "hello wor")));
        assert_eq!(texts(&m), vec![("hello wor".into(), false)]);
    }

    #[test]
    fn final_replaces_its_partial_and_is_kept() {
        let mut m = CaptionManager::default();
        m.apply(partial(1, "hello wor"));
        m.apply(fin(1, "Hello world."));
        m.apply(partial(2, "next"));
        assert_eq!(
            texts(&m),
            vec![("Hello world.".into(), true), ("next".into(), false)]
        );
    }

    #[test]
    fn late_final_of_old_task_stays_before_new_partial() {
        let mut m = CaptionManager::default();
        m.apply(partial(1, "one two"));
        m.apply(partial(2, "three"));
        m.apply(fin(1, "One two."));
        assert_eq!(
            texts(&m),
            vec![("One two.".into(), true), ("three".into(), false)]
        );
    }

    #[test]
    fn clear_ignores_cumulative_partials_of_cleared_tasks() {
        let mut m = CaptionManager::default();
        m.apply(fin(1, "old"));
        m.apply(partial(2, "old text still growing"));
        m.clear(3);
        assert!(m.lines().is_empty());
        assert!(!m.apply(partial(2, "old text still growing more")));
        assert!(!m.apply(fin(2, "old text.")));
        assert!(m.apply(partial(3, "fresh")));
        assert_eq!(texts(&m), vec![("fresh".into(), false)]);
    }

    #[test]
    fn empty_final_does_not_add_a_line() {
        let mut m = CaptionManager::default();
        m.apply(partial(1, "x"));
        assert!(m.apply(fin(1, "  ")));
        assert!(m.lines().is_empty());
    }

    #[test]
    fn finals_are_bounded() {
        let mut m = CaptionManager::default();
        for i in 0..(MAX_FINAL_LINES as u64 + 50) {
            m.apply(fin(i, &format!("line {i}")));
        }
        assert_eq!(m.lines().len(), MAX_FINAL_LINES);
        assert_eq!(m.lines()[0].text, "line 50");
    }
}
