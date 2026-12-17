//! Progress reporting and cancellation shared by every long running operation.

use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize)]
pub struct ProgressEvent {
    /// Machine readable stage id (`prepare`, `video`, `match`, `optimize`, `render`, `blend`, `fill`, `export`).
    pub stage: String,
    /// Human readable French label.
    pub label: String,
    /// Overall progress of the job, 0..1.
    pub progress: f32,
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
        JobCtx { cancel, sink: Arc::new(sink), start: 0.0, end: 1.0 }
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
        JobCtx { cancel: self.cancel.clone(), sink: self.sink.clone(), start: self.start + span * from, end: self.start + span * to }
    }

    pub fn report(&self, stage: &str, label: &str, local: f32) {
        let p = self.start + (self.end - self.start) * local.clamp(0.0, 1.0);
        (self.sink)(&ProgressEvent { stage: stage.into(), label: label.into(), progress: p });
    }
}
