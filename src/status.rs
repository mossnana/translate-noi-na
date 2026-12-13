use crate::pipeline::{Harvest, Progress};
use std::time::{Duration, Instant};

const SURPRISE: Duration = Duration::from_secs(3);
const ENOUGH_PASSAGES: usize = 8;
const ENOUGH_SECONDS: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Waking,
    Translating,
    Surprised(usize),
    Goodbye,
}

#[derive(Clone, Debug)]
pub struct Status {
    pub mood: Mood,
    pub source: String,
    pub device: String,
    pub written: usize,
    pub done: usize,
    pub total: usize,
    pub busy: usize,
    pub lanes: usize,
    pub rate: Option<f32>,
    pub left: Option<f32>,
    pub failures: usize,
    pub english: String,
    pub thai: String,
    pub next: String,
}

impl Status {
    pub fn percent(&self) -> usize {
        self.done * 100 / self.total.max(1)
    }
}

pub struct View<'a> {
    source: String,
    device: String,
    passages: &'a [String],
    reused: usize,
    fresh_chars: usize,
    latest: Option<(usize, String)>,
    surprise: Option<(usize, Instant)>,
    failures: usize,
}

impl<'a> View<'a> {
    pub fn new(
        source: String,
        device: String,
        passages: &'a [String],
        reused: usize,
        fresh_chars: usize,
    ) -> Self {
        Self {
            source,
            device,
            passages,
            reused,
            fresh_chars,
            latest: None,
            surprise: None,
            failures: 0,
        }
    }

    pub fn note(&mut self, harvest: &Harvest) {
        for (at, translation) in &harvest.fresh {
            if translation.failed() {
                self.failures += 1;
                self.surprise = Some((*at, Instant::now()));
            } else {
                self.latest = Some((*at, translation.text.clone()));
            }
        }
    }

    fn mood(&self, progress: &Progress) -> Mood {
        if progress.done == self.passages.len() {
            return Mood::Goodbye;
        }
        match self.surprise {
            Some((at, since)) if since.elapsed() < SURPRISE => Mood::Surprised(at),
            _ if progress.lanes == 0 => Mood::Waking,
            _ => Mood::Translating,
        }
    }

    pub fn status(&self, progress: &Progress, written: usize) -> Status {
        let text = |at: Option<usize>| {
            at.and_then(|at| self.passages.get(at))
                .cloned()
                .unwrap_or_default()
        };
        let (english, thai, next) = match &self.latest {
            Some((at, thai)) => (text(Some(*at)), thai.clone(), text(progress.current)),
            None => (text(progress.current), String::new(), String::new()),
        };
        let fresh = progress.done.saturating_sub(self.reused);
        let measured = fresh >= ENOUGH_PASSAGES && progress.seconds > ENOUGH_SECONDS;
        let left = self.fresh_chars.saturating_sub(progress.translated_chars) as f32;
        Status {
            mood: self.mood(progress),
            source: self.source.clone(),
            device: self.device.clone(),
            written,
            done: progress.done,
            total: self.passages.len(),
            busy: progress.busy,
            lanes: progress.lanes,
            rate: (progress.produced > 0)
                .then(|| progress.produced as f32 / progress.seconds.max(0.001)),
            left: measured
                .then(|| left * progress.seconds / progress.translated_chars.max(1) as f32),
            failures: self.failures,
            english,
            thai,
            next,
        }
    }
}

pub fn clock(seconds: f32) -> String {
    let minutes = (seconds / 60.0).ceil() as u64;
    match minutes / 60 {
        0 => format!("{minutes} min"),
        hours => format!("{hours} h {:02} min", minutes % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::Issue;
    use crate::pipeline::Translation;

    #[test]
    fn follows_the_work() {
        let passages: Vec<String> = (0..20).map(|n| format!("text {n}")).collect();
        let mut view = View::new("book.pdf".into(), "CPU".into(), &passages, 2, 180);
        let mut progress = Progress {
            done: 2,
            current: Some(2),
            ..Progress::default()
        };
        let status = view.status(&progress, 2);
        assert_eq!(status.mood, Mood::Waking);
        assert_eq!(
            (status.english.as_str(), status.thai.as_str()),
            ("text 2", "")
        );
        assert!(status.left.is_none() && status.rate.is_none());

        let translation = |text: &str, issues| Translation {
            text: text.into(),
            issues,
        };
        view.note(&Harvest {
            fresh: vec![
                (3, translation("สาม", vec![])),
                (4, translation("", vec![Issue::Length])),
            ],
            ..Harvest::default()
        });
        progress = Progress {
            done: 12,
            produced: 600,
            seconds: 30.0,
            translated_chars: 90,
            current: Some(5),
            busy: 4,
            lanes: 8,
        };
        let status = view.status(&progress, 3);
        assert_eq!(status.mood, Mood::Surprised(4));
        assert_eq!(status.failures, 1);
        assert_eq!(
            (status.english, status.thai, status.next),
            ("text 3".into(), "สาม".into(), "text 5".into())
        );
        assert_eq!((status.rate, status.left), (Some(20.0), Some(30.0)));

        progress.done = 20;
        assert_eq!(view.status(&progress, 20).mood, Mood::Goodbye);
    }

    #[test]
    fn formats_time() {
        assert_eq!(clock(61.0), "2 min");
        assert_eq!(clock(3900.0), "1 h 05 min");
    }
}
