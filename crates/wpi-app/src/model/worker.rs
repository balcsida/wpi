//! The background thread that owns the phone.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use wpi_core::Bus;

use super::download::Downloader;
use super::engine::Engine;
use super::env::Environment;
use super::event::Event;
use super::operation::{Operation, Request, Sink};

/// How often the bus is looked at while nothing else is to be done.
pub const POLL_EVERY: Duration = Duration::from_millis(500);

/// What the background thread is asked to do.
pub enum Dispatch<B: Bus> {
    /// A request of a screen.
    Request(Request),
    /// An operation that is not one of the built-in requests, such as one
    /// that is ported later.
    Run(Box<dyn Operation<B>>),
}

/// Runs an [`Engine`] on a background thread.
///
/// The interface sends requests with [`send`](Self::send) and collects what
/// happened with [`events`](Self::events); neither ever waits for the phone.
/// The thread ends when the worker is dropped, after the operation that is
/// running, if any, has finished.
pub struct Worker<B: Bus> {
    requests: Option<Sender<Dispatch<B>>>,
    events: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
    environment: Environment,
    /// The firmware downloads. They have threads of their own, so that a
    /// download and an operation on the phone do not wait for each other.
    downloader: Downloader,
}

impl<B> Worker<B>
where
    B: Bus + Send + 'static,
{
    /// Starts the background thread on a bus, without disks and with empty
    /// settings in memory. `notify` is called after every event, from the
    /// background thread, so that the interface can wake up and collect it.
    pub fn spawn(bus: B, notify: impl Fn() + Send + Sync + 'static) -> Self {
        Self::spawn_with(bus, Environment::default(), None, notify)
    }

    /// Starts the background thread on a bus, with the disks and the
    /// settings of `environment`. With a `socket` only the phone there is
    /// used, from the first look at the bus on.
    pub fn spawn_with(
        bus: B,
        environment: Environment,
        socket: Option<String>,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (request_sender, request_receiver) = mpsc::channel::<Dispatch<B>>();
        let (event_sender, events) = mpsc::channel();
        let sink: Sink = Arc::new(move |event| {
            // The interface is gone when this fails; nobody is left to tell.
            let _ = event_sender.send(event);
            notify();
        });
        let downloader = Downloader::new(&environment, Arc::clone(&sink));
        let engine_environment = environment.clone();
        let thread = thread::Builder::new()
            .name("phone".to_owned())
            .spawn(move || {
                let mut engine = Engine::with_environment(bus, sink, engine_environment);
                match socket {
                    Some(socket) => engine.handle(Request::Use(socket)),
                    None => engine.poll(),
                }
                loop {
                    match request_receiver.recv_timeout(POLL_EVERY) {
                        Ok(Dispatch::Request(request)) => engine.handle(request),
                        Ok(Dispatch::Run(operation)) => engine.run(operation),
                        Err(RecvTimeoutError::Timeout) => engine.poll(),
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            // Without a thread there is no program; the system is out of resources.
            .expect("the background thread could not be started");
        Worker {
            requests: Some(request_sender),
            events,
            thread: Some(thread),
            environment,
            downloader,
        }
    }
}

impl<B: Bus> Worker<B> {
    /// Asks the background thread to answer a request.
    ///
    /// [`Request::Cancel`] is not queued: the operation that runs would hold
    /// it up. It raises the flag that the operation looks at.
    /// [`Request::Lumiadb`] goes to the downloader, which never waits for
    /// the phone either.
    pub fn send(&self, request: Request) {
        match request {
            Request::Cancel => self.environment.cancel(),
            Request::Lumiadb(request) => self.downloader.handle(request),
            request => self.dispatch(Dispatch::Request(request)),
        }
    }

    /// Asks the background thread to run an operation.
    pub fn run(&self, operation: Box<dyn Operation<B>>) {
        self.dispatch(Dispatch::Run(operation));
    }

    fn dispatch(&self, dispatch: Dispatch<B>) {
        if let Some(requests) = &self.requests {
            // The thread only ends when this worker is dropped.
            let _ = requests.send(dispatch);
        }
    }

    /// The disks, the settings and the cancel flag of the operations.
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    /// The events that arrived since the last call. Never waits.
    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// Waits up to `timeout` for the next event. For tests and for programs
    /// without a window.
    pub fn next_event(&self, timeout: Duration) -> Option<Event> {
        self.events.recv_timeout(timeout).ok()
    }

    /// Stops the background thread and waits until it has ended, which is
    /// after the operation that is running, if any.
    pub fn stop(self) {
        self.finish();
    }

    /// Stops the background thread like [`stop`](Self::stop), and returns
    /// the events that it sent until its end and that were not collected
    /// yet: how the operation that was running has ended.
    pub fn finish(mut self) -> Vec<Event> {
        self.requests = None;
        if let Some(thread) = self.thread.take() {
            // A thread that panicked has nothing more to say.
            let _ = thread.join();
        }
        self.events.try_iter().collect()
    }
}

impl<B: Bus> Drop for Worker<B> {
    fn drop(&mut self) {
        // Ends the loop of the thread. It is not waited for: an operation
        // on the phone may take minutes, and the window should close now.
        self.requests = None;
    }
}
