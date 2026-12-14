use crate::check::{Issue, inspect};
use crate::engine::{Answer, Lanes, Request};
use crate::prompt;
use crate::terms::Wanted;
use anyhow::Result;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const PENALTY: f32 = 1.05;
const STRONG_PENALTY: f32 = 1.15;

#[derive(Clone, Debug, PartialEq)]
pub struct Passage {
    pub text: String,
    pub wanted: Vec<Wanted>,
    pub table: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Translation {
    pub text: String,
    pub issues: Vec<Issue>,
}

impl Translation {
    pub fn failed(&self) -> bool {
        self.issues.iter().any(Issue::critical)
    }

    fn needs_retry(&self) -> bool {
        self.failed() || self.issues.iter().any(|i| matches!(i, Issue::Term(_)))
    }

    fn cost(&self) -> (bool, usize) {
        (self.failed(), self.issues.len())
    }
}

impl Passage {
    pub fn prompt(&self) -> String {
        prompt::translate(&self.text, &self.wanted, self.table, &[])
    }

    fn limit(&self) -> usize {
        self.text.chars().count() * 5 / 4 + 80
    }

    fn first(&self) -> Request {
        Request {
            prompt: self.prompt(),
            limit: self.limit(),
            penalty: PENALTY,
        }
    }

    fn second(&self, earlier: &Translation) -> Request {
        let missing: Vec<String> = self
            .wanted
            .iter()
            .filter(|term| earlier.issues.contains(&Issue::Term(term.found.clone())))
            .map(|term| term.target.clone())
            .collect();
        Request {
            prompt: prompt::translate(&self.text, &self.wanted, self.table, &missing),
            limit: self.limit(),
            penalty: if earlier.failed() {
                STRONG_PENALTY
            } else {
                PENALTY
            },
        }
    }

    fn judge(&self, answer: Answer) -> Translation {
        let issues = inspect(&self.text, &self.wanted, &answer.text, answer.complete);
        Translation {
            text: answer.text.split_whitespace().collect::<Vec<_>>().join(" "),
            issues,
        }
    }
}

enum Slot {
    Waiting,
    Running,
    Ready(Translation),
    Taken,
}

struct State {
    slots: Vec<Slot>,
    taken: usize,
    fresh: Vec<usize>,
    produced: usize,
    lanes: usize,
    stopped: bool,
    fatal: Option<String>,
    started: Option<Instant>,
    translated_chars: usize,
}

struct Shared {
    passages: Vec<Passage>,
    window: usize,
    state: Mutex<State>,
    changed: Condvar,
}

pub struct Pipeline {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub done: usize,
    pub produced: usize,
    pub seconds: f32,
    pub translated_chars: usize,
    pub current: Option<usize>,
    pub busy: usize,
    pub lanes: usize,
}

#[derive(Debug, Default)]
pub struct Harvest {
    pub fresh: Vec<(usize, Translation)>,
    pub ordered: Vec<(usize, Translation)>,
    pub finished: bool,
}

struct Attempt {
    job: usize,
    earlier: Option<Translation>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn next_job(&self, state: &State) -> Option<usize> {
        let end = (state.taken + self.window).min(self.passages.len());
        (state.taken..end).find(|at| matches!(state.slots[*at], Slot::Waiting))
    }

    fn store(&self, job: usize, translation: Translation) {
        let mut state = self.lock();
        state.slots[job] = Slot::Ready(translation);
        state.fresh.push(job);
        state.translated_chars += self.passages[job].text.chars().count();
        drop(state);
        self.changed.notify_all();
    }

    fn work(&self, lanes: &mut dyn Lanes) -> Result<()> {
        let mut attempts: Vec<Option<Attempt>> = (0..lanes.count()).map(|_| None).collect();
        self.lock().lanes = lanes.count();
        loop {
            let mut begin = Vec::new();
            let mut state = self.lock();
            loop {
                if state.stopped {
                    return Ok(());
                }
                for (lane, attempt) in attempts.iter_mut().enumerate() {
                    if attempt.is_none()
                        && let Some(job) = self.next_job(&state)
                    {
                        state.slots[job] = Slot::Running;
                        state.started.get_or_insert_with(Instant::now);
                        *attempt = Some(Attempt { job, earlier: None });
                        begin.push((lane, job));
                    }
                }
                if attempts.iter().any(Option::is_some) {
                    break;
                }
                if !state.slots.iter().any(|s| matches!(s, Slot::Waiting)) {
                    return Ok(());
                }
                state = self
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            drop(state);
            for (lane, job) in begin {
                if lanes.begin(lane, &self.passages[job].first()).is_err() {
                    attempts[lane] = None;
                    self.store(
                        job,
                        Translation {
                            text: String::new(),
                            issues: vec![Issue::Length],
                        },
                    );
                }
            }
            let answers = lanes.step()?;
            self.lock().produced = lanes.produced();
            for (lane, answer) in answers {
                let Some(attempt) = attempts[lane].take() else {
                    continue;
                };
                let passage = &self.passages[attempt.job];
                let result = passage.judge(answer);
                let retry = result.needs_retry() && attempt.earlier.is_none();
                if retry && lanes.begin(lane, &passage.second(&result)).is_ok() {
                    attempts[lane] = Some(Attempt {
                        job: attempt.job,
                        earlier: Some(result),
                    });
                    continue;
                }
                let result = match attempt.earlier {
                    Some(earlier) if earlier.cost() <= result.cost() => earlier,
                    _ => result,
                };
                self.store(attempt.job, result);
            }
        }
    }

    fn fail(&self, reason: String) {
        let mut state = self.lock();
        state.fatal = Some(reason);
        state.stopped = true;
        drop(state);
        self.changed.notify_all();
    }
}

impl Pipeline {
    pub fn start<F>(
        passages: Vec<Passage>,
        known: Vec<Option<Translation>>,
        window: usize,
        open: F,
    ) -> Self
    where
        F: FnOnce(&mut dyn FnMut(&mut dyn Lanes) -> Result<()>) -> Result<()> + Send + 'static,
    {
        let slots: Vec<Slot> = known
            .into_iter()
            .map(|known| known.map_or(Slot::Waiting, Slot::Ready))
            .collect();
        let needed = slots.iter().any(|slot| matches!(slot, Slot::Waiting));
        let shared = Arc::new(Shared {
            passages,
            window: window.max(1),
            state: Mutex::new(State {
                slots,
                taken: 0,
                fresh: Vec::new(),
                produced: 0,
                lanes: 0,
                stopped: false,
                fatal: None,
                started: None,
                translated_chars: 0,
            }),
            changed: Condvar::new(),
        });
        let worker = needed.then(|| {
            let shared = shared.clone();
            thread::spawn(move || {
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    open(&mut |lanes: &mut dyn Lanes| shared.work(lanes))
                }));
                match outcome {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => shared.fail(format!("{error:#}")),
                    Err(_) => shared.fail("the translator crashed".to_string()),
                }
            })
        });
        Self { shared, worker }
    }

    pub fn harvest(&self, patience: Duration) -> Harvest {
        let idle = |state: &mut State| {
            !state.stopped
                && state.fresh.is_empty()
                && state.taken < state.slots.len()
                && !matches!(state.slots[state.taken], Slot::Ready(_))
        };
        let mut state = self
            .shared
            .changed
            .wait_timeout_while(self.shared.lock(), patience, idle)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
        let mut harvest = Harvest::default();
        for at in std::mem::take(&mut state.fresh) {
            if let Slot::Ready(translation) = &state.slots[at] {
                harvest.fresh.push((at, translation.clone()));
            }
        }
        while let Some(slot @ Slot::Ready(_)) = state.slots.get(state.taken) {
            let Slot::Ready(translation) = slot else {
                break;
            };
            harvest.ordered.push((state.taken, translation.clone()));
            let at = state.taken;
            state.slots[at] = Slot::Taken;
            state.taken += 1;
        }
        harvest.finished = state.taken == state.slots.len() || state.stopped;
        drop(state);
        self.shared.changed.notify_all();
        harvest
    }

    pub fn progress(&self) -> Progress {
        let state = self.shared.lock();
        Progress {
            done: state
                .slots
                .iter()
                .filter(|slot| matches!(slot, Slot::Ready(_) | Slot::Taken))
                .count(),
            produced: state.produced,
            seconds: state.started.map_or(0.0, |s| s.elapsed().as_secs_f32()),
            translated_chars: state.translated_chars,
            current: state
                .slots
                .iter()
                .position(|slot| matches!(slot, Slot::Waiting | Slot::Running)),
            busy: state
                .slots
                .iter()
                .filter(|slot| matches!(slot, Slot::Running))
                .count(),
            lanes: state.lanes,
        }
    }

    pub fn stop(&self) {
        self.shared.lock().stopped = true;
        self.shared.changed.notify_all();
    }

    pub fn finish(mut self) -> Option<String> {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.shared.lock().fatal.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{anyhow, bail};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PATIENCE: Duration = Duration::from_secs(10);

    struct Fake {
        lanes: Vec<Option<(usize, usize, f32)>>,
        highest: Arc<AtomicUsize>,
        begun: Arc<AtomicUsize>,
        crash_at: Option<usize>,
    }

    fn number(prompt: &str) -> usize {
        let text = prompt.split("Source Text:\n").nth(1).unwrap();
        text.split('<').next().unwrap().parse().unwrap()
    }

    impl Lanes for Fake {
        fn count(&self) -> usize {
            self.lanes.len()
        }

        fn produced(&self) -> usize {
            0
        }

        fn begin(&mut self, lane: usize, request: &Request) -> Result<()> {
            let number = number(&request.prompt);
            self.highest.fetch_max(number, Ordering::SeqCst);
            self.begun.fetch_add(1, Ordering::SeqCst);
            if number % 50 == 13 {
                bail!("too long");
            }
            self.lanes[lane] = Some((number, (number * 7919) % 11 + 1, request.penalty));
            Ok(())
        }

        fn step(&mut self) -> Result<Vec<(usize, Answer)>> {
            let mut finished = Vec::new();
            for (at, slot) in self.lanes.iter_mut().enumerate() {
                let Some((number, left, penalty)) = slot else {
                    continue;
                };
                if self.crash_at == Some(*number) {
                    return Err(anyhow!("out of memory"));
                }
                *left -= 1;
                if *left == 0 {
                    let complete = *number % 50 != 29 && (*number % 50 != 7 || *penalty > 1.1);
                    let text = format!("ผล {number}");
                    finished.push((at, Answer { text, complete }));
                    *slot = None;
                }
            }
            Ok(finished)
        }

        fn partial(&self, _lane: usize) -> String {
            String::new()
        }
    }

    struct Bench {
        pipeline: Pipeline,
        highest: Arc<AtomicUsize>,
        begun: Arc<AtomicUsize>,
    }

    fn bench(
        count: usize,
        lanes: usize,
        window: usize,
        known: Vec<Option<Translation>>,
        crash_at: Option<usize>,
    ) -> Bench {
        let passages = (0..count)
            .map(|n| Passage {
                text: n.to_string(),
                wanted: Vec::new(),
                table: false,
            })
            .collect();
        let highest = Arc::new(AtomicUsize::new(0));
        let begun = Arc::new(AtomicUsize::new(0));
        let mut fake = Fake {
            lanes: vec![None; lanes],
            highest: highest.clone(),
            begun: begun.clone(),
            crash_at,
        };
        Bench {
            pipeline: Pipeline::start(passages, known, window, move |work| work(&mut fake)),
            highest,
            begun,
        }
    }

    fn collect(pipeline: &Pipeline) -> Vec<(usize, Translation)> {
        let deadline = Instant::now() + PATIENCE;
        let mut all = Vec::new();
        loop {
            assert!(Instant::now() < deadline, "deadlock");
            let harvest = pipeline.harvest(Duration::from_millis(50));
            all.extend(harvest.ordered);
            if harvest.finished {
                return all;
            }
        }
    }

    #[test]
    fn returns_everything_in_order() {
        for lanes in [1, 4, 7] {
            let bench = bench(300, lanes, 20, vec![None; 300], None);
            let all = collect(&bench.pipeline);
            let order: Vec<usize> = all.iter().map(|(at, _)| *at).collect();
            assert_eq!(order, (0..300).collect::<Vec<_>>());
            for (at, translation) in &all {
                assert_eq!(translation.failed(), matches!(at % 50, 13 | 29), "{at}");
                if at % 50 != 13 {
                    assert_eq!(translation.text, format!("ผล {at}"));
                }
            }
            assert_eq!(bench.begun.load(Ordering::SeqCst), 312);
            assert!(bench.pipeline.finish().is_none());
        }
    }

    #[test]
    fn stays_inside_the_window() {
        let bench = bench(100, 4, 10, vec![None; 100], None);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(bench.highest.load(Ordering::SeqCst), 9);
        assert_eq!(collect(&bench.pipeline).len(), 100);
        bench.pipeline.finish();
    }

    #[test]
    fn reuses_known_translations() {
        let known: Vec<Option<Translation>> = (0..40)
            .map(|n| {
                (n % 2 == 0).then(|| Translation {
                    text: "เดิม".to_string(),
                    issues: Vec::new(),
                })
            })
            .collect();
        let bench = bench(40, 3, 8, known, None);
        let all = collect(&bench.pipeline);
        assert!(all.iter().all(|(at, t)| (t.text == "เดิม") == (at % 2 == 0)));
        assert_eq!(bench.pipeline.progress().done, 40);
        bench.pipeline.finish();
    }

    #[test]
    fn reports_engine_failures() {
        let broken = bench(60, 4, 10, vec![None; 60], Some(30));
        assert!(collect(&broken.pipeline).len() <= 30);
        assert!(broken.pipeline.finish().unwrap().contains("out of memory"));

        let passages = vec![Passage {
            text: "1".into(),
            wanted: Vec::new(),
            table: false,
        }];
        let missing = Pipeline::start(passages, vec![None], 4, |_| bail!("no model"));
        assert!(collect(&missing).is_empty());
        assert!(missing.finish().unwrap().contains("no model"));
    }
}
