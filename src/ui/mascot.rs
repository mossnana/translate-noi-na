use crate::status::Mood;

pub const WIDTH: u16 = 22;
pub const HEIGHT: u16 = 6;

struct Pose {
    eyes: &'static str,
    mouth: &'static str,
    feet: &'static str,
    aside: [&'static str; 3],
}

fn pick<T: Copy, const N: usize>(frames: [T; N], tick: usize, hold: usize) -> T {
    frames[tick / hold % N]
}

fn pose(mood: Mood, tick: usize) -> Pose {
    match mood {
        Mood::Waking => Pose {
            eyes: pick(["-  -", "-  -", "o  -", "o  o"], tick, 3),
            mouth: pick(["__", "()", "()", "__"], tick, 3),
            feet: "d  b",
            aside: pick([["", "", ""], ["", "  ~yawn", ""]], tick, 6),
        },
        Mood::Translating => Pose {
            eyes: if tick % 34 < 2 { "-  -" } else { "o  o" },
            mouth: pick(["--", "<>", "()", "<>"], tick, 3),
            feet: pick(["d  b", "d b "], tick, 8),
            aside: pick(
                [
                    ["  Eng", "", ""],
                    ["  Eng", "  ~", ""],
                    ["  Eng", "  ~~>", ""],
                    ["  Eng", "  ~~>", "  Thai"],
                    ["", "  ~~>", "  Thai"],
                    ["", "", "  Thai"],
                ],
                tick,
                3,
            ),
        },
        Mood::Surprised(_) => Pose {
            eyes: "O  O",
            mouth: "()",
            feet: "d  b",
            aside: pick([["  !", "  !", "  ."], ["", "", ""]], tick, 4),
        },
        Mood::Goodbye => Pose {
            eyes: "^  ^",
            mouth: "\\/",
            feet: "d  b",
            aside: pick([["  \\", " --", ""], ["   /", " --", ""]], tick, 3),
        },
    }
}

pub fn frame(mood: Mood, tick: usize) -> [String; HEIGHT as usize] {
    let Pose {
        eyes,
        mouth,
        feet,
        aside: [top, middle, bottom],
    } = pose(mood, tick);
    [
        "     \\|/".to_string(),
        format!("  .(_)(_).  {top}"),
        format!(" (_ {eyes} _) {middle}"),
        format!(" (_  {mouth}  _) {bottom}"),
        "  '(_)(_)'".to_string(),
        format!("    {feet}"),
    ]
}

pub fn caption(mood: Mood) -> String {
    match mood {
        Mood::Waking => "Waking up the translator".to_string(),
        Mood::Translating => "Translating for you".to_string(),
        Mood::Surprised(passage) => format!("Could not translate passage {}", passage + 1),
        Mood::Goodbye => "All done, bye!".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_frame_fits_and_every_mood_moves() {
        for mood in [
            Mood::Waking,
            Mood::Translating,
            Mood::Surprised(4),
            Mood::Goodbye,
        ] {
            let frames: Vec<_> = (0..80).map(|tick| frame(mood, tick)).collect();
            assert!(
                frames
                    .iter()
                    .flatten()
                    .all(|line| line.is_ascii() && line.len() <= WIDTH as usize)
            );
            assert!(frames.iter().any(|f| *f != frames[0]), "{mood:?}");
        }
    }
}
