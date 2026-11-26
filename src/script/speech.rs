//! Speech recognition: a program of its own listens, and this starts it, reads what it
//! writes and stops it. A page gets to use it only when someone has clicked on it and has
//! allowed its site to listen.

use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// Names a program to listen with, in the place of the one that comes with the browser.
pub const LISTENER_ENV: &str = "WAVELENGTH_LISTENER";
const LISTENER: &str = "wavelength-listen";
/// How long a click lets a page start listening.
const ACTIVE: Duration = Duration::from_secs(5);

/// The program that listens, if there is one.
pub fn listener() -> Option<PathBuf> {
    let program = match std::env::var_os(LISTENER_ENV) {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe().ok()?.with_file_name(LISTENER),
    };
    program.is_file().then_some(program)
}

/// What a page wants to listen for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wish {
    /// The number the page's script gave it.
    pub id: u32,
    /// The language, or nothing for the system's.
    pub language: String,
    /// Whether it goes on after something has been understood.
    pub continuous: bool,
    /// Whether what is understood so far is wanted too.
    pub interim: bool,
}

/// One listening program.
struct Session {
    id: u32,
    child: Child,
    input: Option<ChildStdin>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // It stops when its input is closed, and is made to in any case.
        self.input.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The listening of one page.
pub struct Speech {
    program: Option<PathBuf>,
    session: RefCell<Option<Session>>,
    /// What waits for someone to allow it.
    asking: RefCell<Option<Wish>>,
    clicked: Cell<Option<Instant>>,
    /// Whether a window has been opened for the last click.
    used: Cell<bool>,
    sender: Sender<(u32, String)>,
    /// Where the lines the program writes arrive.
    pub receiver: Receiver<(u32, String)>,
}

impl Speech {
    /// With a program to listen with, if there is one.
    pub fn new(program: Option<PathBuf>) -> Self {
        let (sender, receiver) = channel();
        Self {
            program,
            session: RefCell::default(),
            asking: RefCell::default(),
            clicked: Cell::new(None),
            used: Cell::new(false),
            sender,
            receiver,
        }
    }

    /// Whether there is anything to listen with.
    pub fn is_available(&self) -> bool {
        self.program.is_some()
    }

    /// Notes that someone clicked on the page or pressed a key.
    pub fn note_click(&self) {
        self.clicked.set(Some(Instant::now()));
        self.used.set(false);
    }

    /// Whether someone clicked on the page or pressed a key just now.
    pub fn is_active(&self) -> bool {
        let clicked = self.clicked.get();
        clicked.is_some_and(|when| when.elapsed() < ACTIVE)
    }

    /// Whether someone clicked on the page or pressed a key in the last minute.
    pub fn was_active(&self) -> bool {
        let clicked = self.clicked.get();
        clicked.is_some_and(|when| when.elapsed() < Duration::from_secs(60))
    }

    /// Whether someone did so and no window has been opened for it yet. Now one is.
    pub fn use_click(&self) -> bool {
        self.is_active() && !self.used.replace(true)
    }

    fn report(&self, id: u32, line: &str) {
        let _ = self.sender.send((id, line.to_owned()));
    }

    fn refuse(&self, id: u32, why: &str) {
        self.report(id, &format!("error\t{why}\tListening was not allowed."));
        self.report(id, "end");
    }

    /// Starts listening, or asks whether it may. `allowed` is what has been decided for the
    /// page's site, and `secure` whether its address can be trusted to be its own.
    pub fn start(&self, wish: Wish, allowed: Option<bool>, secure: bool) {
        let clicked = self.is_active();
        let busy = self.session.borrow().is_some() || self.asking.borrow().is_some();
        match allowed {
            _ if busy => {
                self.report(wish.id, "error\taborted\tAnother is listening.");
                self.report(wish.id, "end");
            }
            _ if !secure || !clicked => self.refuse(wish.id, "not-allowed"),
            Some(false) => self.refuse(wish.id, "not-allowed"),
            Some(true) => self.listen(&wish),
            None => *self.asking.borrow_mut() = Some(wish),
        }
    }

    /// Whether someone has to say if the page may listen.
    pub fn is_asking(&self) -> bool {
        self.asking.borrow().is_some()
    }

    /// Whether the page is being listened for.
    pub fn is_listening(&self) -> bool {
        self.session.borrow().is_some()
    }

    /// What someone said about the page listening.
    pub fn answer(&self, allowed: bool) {
        let Some(wish) = self.asking.borrow_mut().take() else {
            return;
        };
        match allowed {
            true => self.listen(&wish),
            false => self.refuse(wish.id, "not-allowed"),
        }
    }

    fn listen(&self, wish: &Wish) {
        let Some(program) = &self.program else {
            self.refuse(wish.id, "service-not-allowed");
            return;
        };
        let flags = [(wish.continuous, "continuous"), (wish.interim, "interim")];
        let started = Command::new(program)
            .arg(&wish.language)
            .args(flags.iter().filter(|flag| flag.0).map(|flag| flag.1))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = started else {
            self.refuse(wish.id, "service-not-allowed");
            return;
        };
        let (input, output) = (child.stdin.take(), child.stdout.take());
        let (id, sender) = (wish.id, self.sender.clone());
        std::thread::spawn(move || {
            let mut ended = false;
            for line in output
                .into_iter()
                .flat_map(|out| BufReader::new(out).lines())
            {
                let Ok(line) = line else {
                    break;
                };
                ended = line == "end";
                if sender.send((id, line)).is_err() {
                    return;
                }
            }
            // The system ends it without a word when it may not use the microphone.
            if !ended {
                let line = "error\tservice-not-allowed\tThe listener stopped.";
                let _ = sender.send((id, line.to_owned()));
                let _ = sender.send((id, "end".to_owned()));
            }
        });
        *self.session.borrow_mut() = Some(Session { id, child, input });
    }

    /// Stops listening. What was said until now is still understood.
    pub fn stop(&self, id: Option<u32>) {
        self.forget(id);
        if let Some(session) = self.session.borrow_mut().as_mut()
            && id.is_none_or(|id| id == session.id)
            && let Some(input) = &mut session.input
        {
            let _ = input.write_all(b"stop\n");
            let _ = input.flush();
        }
    }

    /// Stops listening and leaves what was said.
    pub fn abort(&self, id: u32) {
        self.forget(Some(id));
        let own = self.session.borrow().as_ref().is_some_and(|s| s.id == id);
        if own {
            self.report(id, "error\taborted\tListening was given up.");
            self.report(id, "end");
            self.session.borrow_mut().take();
        }
    }

    /// Stops at once, as when the page is no longer seen.
    pub fn hush(&self) {
        let id = self.session.borrow().as_ref().map(|session| session.id);
        match id {
            Some(id) => self.abort(id),
            None => self.forget(None),
        }
    }

    fn forget(&self, id: Option<u32>) {
        let mut asking = self.asking.borrow_mut();
        if let Some(wish) = asking
            .as_ref()
            .filter(|wish| id.is_none_or(|id| id == wish.id))
        {
            self.report(wish.id, "end");
            *asking = None;
        }
    }

    /// Notes that a program has ended.
    pub fn ended(&self, id: u32) {
        let mut session = self.session.borrow_mut();
        if session.as_ref().is_some_and(|session| session.id == id) {
            *session = None;
        }
    }
}
