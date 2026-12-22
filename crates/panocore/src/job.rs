//! Progress reporting and cancellation shared by every long running operation.

use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Serialize)]
pub struct ProgressEvent {
    /// Machine readable stage id: `read`, `track`, `extract`, `prepare`, `match`,
    /// `align`, `project`, `blend`, `fill`, `save`, `preview`, `download`.
    pub stage: String,
    /// Human readable French label.
    pub label: String,
    /// What was counted so far in this stage (« 12 / 51 images »), if anything.
    pub detail: String,
    /// Overall progress of the job, 0..1. Never goes back.
    pub progress: f32,
    /// Where `progress` will be once the piece of work under way is done.
    pub next: f32,
    /// Progress within the stage's current count, 0..1 (to estimate the time left).
    pub share: f32,
}

type Sink = Arc<dyn Fn(&ProgressEvent) + Send + Sync>;

/// Context passed to long operations: cancellation flag + progress sink.
///
/// `sub()` maps a sub-task's local 0..1 progress into a slice of the parent's range,
/// so every function can simply report its own progress.
#[derive(Clone)]
pub struct JobCtx {
    cancel: Arc<AtomicBool>,
    sink: Sink,
    start: f32,
    end: f32,
    /// Furthest progress reported.
    top: Arc<Mutex<f32>>,
    /// Reports everything under this stage (a render that is part of another step).
    stage: Option<&'static str>,
}

#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "opération annulée")
    }
}

impl std::error::Error for Cancelled {}

pub fn is_cancelled(err: &anyhow::Error) -> bool {
    err.downcast_ref::<Cancelled>().is_some()
}

impl JobCtx {
    pub fn new(cancel: Arc<AtomicBool>, sink: impl Fn(&ProgressEvent) + Send + Sync + 'static) -> JobCtx {
        JobCtx { cancel, sink: Arc::new(sink), start: 0.0, end: 1.0, top: Arc::default(), stage: None }
    }

    /// A context that reports nothing and is never cancelled.
    pub fn silent() -> JobCtx {
        JobCtx::new(Arc::new(AtomicBool::new(false)), |_| {})
    }

    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> anyhow::Result<()> {
        if self.is_cancelled() {
            Err(Cancelled.into())
        } else {
            Ok(())
        }
    }

    pub fn sub(&self, from: f32, to: f32) -> JobCtx {
        let span = self.end - self.start;
        JobCtx { start: self.start + span * from, end: self.start + span * to, ..self.clone() }
    }

    /// Same slice, everything reported under one stage.
    pub fn as_stage(&self, stage: &'static str) -> JobCtx {
        JobCtx { stage: Some(stage), ..self.clone() }
    }

    pub fn report(&self, stage: &str, label: &str, local: f32) {
        self.send(stage, label, String::new(), local, local, 0.0);
    }

    /// `done` pieces of work out of `total` are finished, another one is under way.
    pub fn count(&self, stage: &str, label: &str, done: usize, total: usize, what: &str) {
        let total = total.max(1);
        let done = done.min(total);
        let share = done as f32 / total as f32;
        let next = ((done + 1) as f32 / total as f32).min(1.0);
        self.send(stage, label, format!("{done} / {total} {what}"), share, next, share);
    }

    /// Progress of a piece of work whose end is only guessed: `detail` says what goes on.
    pub fn detail(&self, stage: &str, label: &str, detail: String, local: f32, next: f32) {
        self.send(stage, label, detail, local, next, 0.0);
    }

    fn send(&self, stage: &str, label: &str, detail: String, local: f32, next: f32, share: f32) {
        let place = |v: f32| self.start + (self.end - self.start) * v.clamp(0.0, 1.0);
        let progress = {
            let mut top = self.top.lock().unwrap();
            *top = top.max(place(local));
            *top
        };
        (self.sink)(&ProgressEvent { stage: self.stage.unwrap_or(stage).into(), label: label.into(), detail, progress, next: place(next).max(progress), share });
    }
}

/// Bytes of memory that can still be used, where the system tells it simply
/// (Linux, Android).
pub fn free_memory() -> Option<u64> {
    available(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

fn available(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    line.split_whitespace().next()?.parse::<u64>().ok().map(|k| k * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_memory_of_a_phone() {
        let free = super::available("MemTotal:       11800000 kB\nMemFree:          300000 kB\nMemAvailable:    5000000 kB\n");
        assert_eq!(free, Some(5_120_000_000));
        assert_eq!(super::available(""), None);
    }

    #[test]
    fn progress_counts_and_never_goes_back() {
        let seen: Arc<Mutex<Vec<ProgressEvent>>> = Arc::default();
        let sink = seen.clone();
        let ctx = JobCtx::new(Arc::default(), move |e| sink.lock().unwrap().push(e.clone()));
        let half = ctx.sub(0.5, 1.0);
        half.count("blend", "Fusion", 2, 4, "images");
        half.report("blend", "Fusion", 0.1);
        ctx.sub(0.9, 1.0).as_stage("preview").count("blend", "Fusion", 9, 4, "images");
        let e = seen.lock().unwrap();
        assert_eq!((e[0].progress, e[0].next, e[0].detail.as_str()), (0.75, 0.875, "2 / 4 images"));
        assert_eq!((e[1].progress, e[1].next), (0.75, 0.75));
        assert_eq!((e[2].stage.as_str(), e[2].progress, e[2].detail.as_str()), ("preview", 1.0, "4 / 4 images"));
    }
}
