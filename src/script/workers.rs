//! Dedicated workers: scripts a page starts that run beside it, each on a thread of its own
//! with an engine of its own, and that talk to the page only in messages.
//!
//! A worker is a page with nothing in it, whose platform script makes a worker's global scope
//! of it rather than a window's. Messages go back and forth as text, written and read by the
//! platform script, so that nothing is shared between the two threads but that text.
//!
//! Threads are kept for the next worker once one ends, because the engine each thread has is
//! never taken down.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::LivePage;
use super::host::{Context, Transport};
use crate::page::{Page, Viewport};
use crate::policy::Mode;
use crate::profile::{Profile, TabStorage};

/// What a page tells its worker.
pub enum ToWorker {
    /// A message, as the platform script wrote it.
    Message(String),
}

/// What a worker tells the page that started it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromWorker {
    /// A message, as the platform script wrote it.
    Message(String),
    /// An error that nothing in the worker handled.
    Error(String),
}

/// How a worker is to be started.
pub struct Spec {
    /// The address of its script, which is also its address.
    pub url: String,
    /// Its script, where the page has it already, as it has a `blob:` address's.
    pub source: Option<String>,
    /// Whether the script is a module.
    pub module: bool,
    /// The name the page gave it.
    pub name: String,
    /// The address of the page that starts it, which its script must come from.
    pub page: String,
    pub transport: Transport,
    pub profile: Arc<Profile>,
    pub tab: Arc<TabStorage>,
}

/// The worker's side of the line to its page.
#[derive(Clone)]
pub struct Link {
    outbox: Sender<FromWorker>,
    /// The name the page gave it.
    pub name: String,
    closed: Arc<Mutex<bool>>,
}

impl Link {
    /// Sends something to the page.
    pub fn send(&self, news: FromWorker) {
        let _ = self.outbox.send(news);
    }

    /// Ends the worker once what it is doing is done, as `close()` does.
    pub fn close(&self) {
        *self.closed.lock().unwrap_or_else(PoisonError::into_inner) = true;
    }

    fn is_closed(&self) -> bool {
        *self.closed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A worker as its page holds it.
struct Running {
    to: Sender<ToWorker>,
    from: Receiver<FromWorker>,
}

/// The workers a page has started.
#[derive(Default)]
pub struct Workers {
    next: Cell<u32>,
    running: RefCell<HashMap<u32, Running>>,
}

/// The most workers one page may have at once.
const MOST: usize = 64;

impl Workers {
    /// Starts a worker. Returns its number, or nothing if the page has too many.
    pub fn start(&self, spec: Spec) -> Option<u32> {
        if self.running.borrow().len() >= MOST {
            return None;
        }
        let id = self.next.get() + 1;
        self.next.set(id);
        let (to, inbox) = channel();
        let (outbox, from) = channel();
        run_on_a_thread(Box::new(move || run(spec, &inbox, outbox)));
        self.running.borrow_mut().insert(id, Running { to, from });
        Some(id)
    }

    /// Sends a message to a worker.
    pub fn post(&self, id: u32, text: String) {
        if let Some(worker) = self.running.borrow().get(&id) {
            let _ = worker.to.send(ToWorker::Message(text));
        }
    }

    /// Ends a worker at once.
    pub fn terminate(&self, id: u32) {
        // The worker sees its page hang up, and stops.
        self.running.borrow_mut().remove(&id);
    }

    /// What workers have said since this was last asked, oldest first for each.
    pub fn news(&self) -> Vec<(u32, FromWorker)> {
        let mut news = Vec::new();
        for (&id, worker) in self.running.borrow().iter() {
            while let Ok(said) = worker.from.try_recv() {
                news.push((id, said));
            }
        }
        news.sort_by_key(|(id, _)| *id);
        news
    }

    /// Ends every worker, as when the page goes away.
    pub fn end_all(&self) {
        self.running.borrow_mut().clear();
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// Threads waiting for a worker to run, each by where its next one is sent.
static IDLE: Mutex<Vec<Sender<Job>>> = Mutex::new(Vec::new());

fn run_on_a_thread(job: Job) {
    let mut job = Some(job);
    loop {
        let waiting = IDLE.lock().unwrap_or_else(PoisonError::into_inner).pop();
        let Some(thread) = waiting else {
            break;
        };
        match thread.send(job.take().unwrap_or_else(|| Box::new(|| {}))) {
            Ok(()) => return,
            // A thread that has gone gives the job back.
            Err(failed) => job = Some(failed.0),
        }
    }
    let Some(job) = job else {
        return;
    };
    let (sender, jobs) = channel::<Job>();
    let spawned = std::thread::Builder::new()
        .name("worker".to_owned())
        .spawn(move || {
            let mut next = Some(job);
            while let Some(job) = next.take() {
                job();
                IDLE.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(sender.clone());
                next = jobs.recv().ok();
            }
        });
    drop(spawned);
}

/// How long a worker with nothing to do waits before looking at its timers again.
const IDLE_WAIT: Duration = Duration::from_millis(15);
const BUSY_WAIT: Duration = Duration::from_millis(1);

/// Runs a worker on the thread it was given, until its page hangs up or it closes itself.
fn run(spec: Spec, inbox: &Receiver<ToWorker>, outbox: Sender<FromWorker>) {
    let fail = |message: String| {
        let _ = outbox.send(FromWorker::Error(message));
    };
    let source = match spec.source {
        Some(source) => source,
        None => {
            let request = crate::net::Request::get(&spec.url);
            match super::host::load(&spec.page, request, Mode::Resource, &spec.transport) {
                Ok(reply) if (200..300).contains(&reply.status) => {
                    String::from_utf8_lossy(&reply.body).into_owned()
                }
                Ok(reply) => {
                    return fail(format!(
                        "{} could not be loaded ({})",
                        spec.url, reply.status
                    ));
                }
                Err(error) => return fail(format!("{} could not be loaded: {error}", spec.url)),
            }
        }
    };
    let viewport = Viewport {
        width: 1,
        height: 1,
    };
    let page = Page::open("", &spec.url, viewport, &mut |_| None);
    let link = Link {
        outbox: outbox.clone(),
        name: spec.name,
        closed: Arc::default(),
    };
    let mut context = Context::in_tab(spec.profile, spec.tab);
    context.transport = spec.transport;
    context.worker = Some(link.clone());
    let mut live = match LivePage::start(page, context) {
        Ok(live) => live,
        Err(error) => return fail(error.to_string()),
    };
    if let Err(error) = live.run_worker(&spec.url, &source, spec.module) {
        // As browsers say it: the error, without where in the script it was thrown.
        fail(format!(
            "Uncaught {}",
            error.lines().next().unwrap_or_default()
        ));
    }
    let mut wait = BUSY_WAIT;
    while !link.is_closed() {
        match inbox.recv_timeout(wait) {
            Ok(ToWorker::Message(text)) => live.worker_message(text),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        // Whatever else came is taken now, so that messages do not wait on timers.
        while let Ok(ToWorker::Message(text)) = inbox.try_recv() {
            live.worker_message(text);
        }
        wait = if live.turn() { BUSY_WAIT } else { IDLE_WAIT };
    }
}
