use crate::status::{Status, clock};
use std::io::{IsTerminal, stderr};
use std::time::{Duration, Instant};

const STEP: usize = 5;
const REDRAW: Duration = Duration::from_millis(500);

pub struct Plain {
    live: bool,
    shown: usize,
    drawn: Option<Instant>,
}

impl Plain {
    pub fn new() -> Self {
        Self {
            live: stderr().is_terminal(),
            shown: 0,
            drawn: None,
        }
    }

    pub fn show(&mut self, status: &Status) {
        let percent = status.percent();
        let time = status
            .left
            .map_or("estimating the time".to_string(), |left| {
                format!("about {} left", clock(left))
            });
        let line = format!(
            "{percent}%  passage {} of {}  {time}",
            status.done, status.total
        );
        if self.live {
            if self.drawn.is_none_or(|at| at.elapsed() > REDRAW) {
                eprint!("\r\x1b[K{line}");
                self.drawn = Some(Instant::now());
            }
        } else if percent >= self.shown + STEP {
            eprintln!("{line}");
            self.shown = percent - percent % STEP;
        }
    }
}

impl Drop for Plain {
    fn drop(&mut self) {
        if self.live {
            eprint!("\r\x1b[K");
        }
    }
}
