use crate::check::{is_thai, repeats};
use crate::chunk;
use crate::engine::{Lanes, Request};
use crate::prompt;
use anyhow::Result;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, JoinHandle};

const PENALTY: f32 = 1.05;
const LANE: usize = 0;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Ready,
    Text(String),
    Done(Option<&'static str>),
    Failed(String),
}

pub struct Chat {
    messages: Option<Sender<String>>,
    events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

struct Worker {
    messages: Receiver<String>,
    events: Sender<Event>,
    stop: Arc<AtomicBool>,
}

fn parts(message: &str) -> Vec<(&'static str, String)> {
    let mut paragraphs: Vec<Vec<&str>> = vec![Vec::new()];
    for line in message.lines() {
        if line.trim().is_empty() {
            paragraphs.push(Vec::new());
        } else if let Some(paragraph) = paragraphs.last_mut() {
            paragraph.push(line);
        }
    }
    let mut parts = Vec::new();
    for paragraph in paragraphs.iter().filter(|lines| !lines.is_empty()) {
        for (at, text) in chunk::split(&paragraph.join("\n")).into_iter().enumerate() {
            let gap = match (parts.is_empty(), at) {
                (true, _) => "",
                (_, 0) => "\n\n",
                _ => " ",
            };
            parts.push((gap, text));
        }
    }
    parts
}

impl Worker {
    fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn serve(&self, lanes: &mut dyn Lanes) -> Result<()> {
        self.send(Event::Ready);
        while let Ok(message) = self.messages.recv() {
            let note = self.answer(lanes, &message)?;
            self.send(Event::Done(note));
        }
        Ok(())
    }

    fn answer(&self, lanes: &mut dyn Lanes, message: &str) -> Result<Option<&'static str>> {
        if !message.chars().any(is_thai) {
            return Ok(Some("There is no Thai text in this message"));
        }
        let mut note = None;
        for (gap, text) in parts(message) {
            if self.stopped() {
                return Ok(Some("Stopped"));
            }
            if !gap.is_empty() {
                self.send(Event::Text(gap.to_string()));
            }
            if !text.chars().any(is_thai) {
                self.send(Event::Text(text));
                continue;
            }
            let request = Request {
                prompt: prompt::to_english(&text),
                limit: text.chars().count() / 2 + 80,
                penalty: PENALTY,
            };
            if lanes.begin(LANE, &request).is_err() {
                note = Some("A part of the message was too long to translate");
                continue;
            }
            let mut shown = 0;
            let answer = loop {
                let finished = lanes.step()?.into_iter().next();
                let whole = finished
                    .as_ref()
                    .map_or_else(|| lanes.partial(LANE), |(_, answer)| answer.text.clone());
                let visible = whole.trim();
                if let Some(fresh) = visible.get(shown..).filter(|fresh| !fresh.is_empty()) {
                    self.send(Event::Text(fresh.to_string()));
                    shown = visible.len();
                }
                if let Some((_, answer)) = finished {
                    break answer;
                }
                if self.stopped() {
                    return Ok(Some("Stopped"));
                }
            };
            if !answer.complete {
                note = Some("The translation was cut off");
            } else if repeats(&answer.text) && !repeats(&text) {
                note = Some("The translation repeats itself, please check it");
            }
        }
        Ok(note)
    }
}

impl Chat {
    pub fn start<F>(open: F) -> Self
    where
        F: FnOnce(&mut dyn FnMut(&mut dyn Lanes) -> Result<()>) -> Result<()> + Send + 'static,
    {
        let (messages, inbox) = channel();
        let (outbox, events) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            messages: inbox,
            events: outbox,
            stop: stop.clone(),
        };
        let worker = thread::spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                open(&mut |lanes: &mut dyn Lanes| worker.serve(lanes))
            }));
            match outcome {
                Ok(Ok(())) => {}
                Ok(Err(error)) => worker.send(Event::Failed(format!("{error:#}"))),
                Err(_) => worker.send(Event::Failed("the translator crashed".to_string())),
            }
        });
        Self {
            messages: Some(messages),
            events,
            stop,
            worker: Some(worker),
        }
    }

    pub fn send(&self, message: String) {
        self.stop.store(false, Ordering::Relaxed);
        if let Some(messages) = &self.messages {
            let _ = messages.send(message);
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn next(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.stop();
        self.messages.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Answer;
    use anyhow::bail;
    use std::time::Duration;

    struct Fake {
        text: Vec<char>,
        at: usize,
    }

    impl Lanes for Fake {
        fn count(&self) -> usize {
            1
        }

        fn produced(&self) -> usize {
            self.at
        }

        fn begin(&mut self, _lane: usize, request: &Request) -> Result<()> {
            let source = request.prompt.split("Source Text:\n").nth(1).unwrap();
            let source = source.split("<|im_end|>").next().unwrap();
            self.text = format!(" <{source}> ok").chars().collect();
            self.at = 0;
            Ok(())
        }

        fn step(&mut self) -> Result<Vec<(usize, Answer)>> {
            let source: String = self.text.iter().collect();
            if source.contains("พัง") {
                bail!("out of memory");
            }
            if source.contains("ช้า") {
                thread::sleep(Duration::from_millis(1));
                self.at = (self.at + 1) % self.text.len().min(5);
                return Ok(Vec::new());
            }
            self.at += 1;
            if self.at < self.text.len() {
                return Ok(Vec::new());
            }
            let answer = Answer {
                text: source.trim().to_string(),
                complete: !source.contains("ขาด"),
            };
            Ok(vec![(0, answer)])
        }

        fn partial(&self, _lane: usize) -> String {
            self.text[..self.at].iter().collect()
        }
    }

    fn chat() -> Chat {
        let chat = Chat::start(|work| {
            work(&mut Fake {
                text: Vec::new(),
                at: 0,
            })
        });
        assert_eq!(wait(&chat), Event::Ready);
        chat
    }

    fn wait(chat: &Chat) -> Event {
        chat.events.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    fn collect(chat: &Chat) -> (Vec<String>, Option<&'static str>) {
        let mut pieces = Vec::new();
        loop {
            match wait(chat) {
                Event::Text(piece) => pieces.push(piece),
                Event::Done(note) => return (pieces, note),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn streams_every_answer_in_order() {
        let chat = chat();
        chat.send("หนึ่ง".into());
        chat.send("สอง\nสาม\n\n\nfn main() {}\n\nสี่".into());
        chat.send("ขาด".into());
        chat.send("only English".into());
        let (pieces, note) = collect(&chat);
        assert!(pieces.len() > 5);
        assert_eq!((pieces.concat().as_str(), note), ("<หนึ่ง> ok", None));
        assert_eq!(
            collect(&chat).0.concat(),
            "<สอง\nสาม> ok\n\nfn main() {}\n\n<สี่> ok"
        );
        assert_eq!(collect(&chat).1, Some("The translation was cut off"));
        let (pieces, note) = collect(&chat);
        assert!(pieces.is_empty() && note.is_some());
    }

    #[test]
    fn splits_long_messages() {
        let message = "ระบบเก็บข้อมูลไว้ในหน่วยความจำ ".repeat(80);
        let parts = parts(&message);
        assert!(parts.len() > 2);
        assert_eq!((parts[0].0, parts[1].0), ("", " "));
        let compact = |t: &str| t.split_whitespace().collect::<String>();
        let joined: String = parts.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(compact(&joined), compact(&message));
    }

    #[test]
    fn keeps_working_after_a_stop() {
        let chat = chat();
        chat.send("ช้า".into());
        let Event::Text(first) = wait(&chat) else {
            panic!("no text");
        };
        chat.stop();
        let (rest, note) = collect(&chat);
        assert!("<ช้า> ok".starts_with(&(first + &rest.concat())));
        assert_eq!(note, Some("Stopped"));
        chat.send("ต่อ".into());
        assert_eq!(collect(&chat).0.concat(), "<ต่อ> ok");
    }

    #[test]
    fn reports_engine_failures() {
        let broken = chat();
        broken.send("พัง".into());
        assert_eq!(wait(&broken), Event::Failed("out of memory".into()));
        let missing = Chat::start(|_| bail!("no model"));
        assert_eq!(wait(&missing), Event::Failed("no model".into()));
    }
}
