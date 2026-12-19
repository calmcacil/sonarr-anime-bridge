use std::{
    future::Future,
    io::{self, IoSlice},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use hyper::rt;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
    time::{self, Instant, Sleep},
};

use super::http::RequestLog;

pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(120);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct ConnectionIo {
    stream: TcpStream,
    state: Arc<Mutex<State>>,
    write_timer: Timer,
}

pub(super) struct State {
    reading: ReadPhase,
    read_blocked: bool,
    read_timer: Timer,
    write_until: Option<Instant>,
    pub response: Option<RequestLog>,
    wrote_response: bool,
}

#[derive(Clone, Copy)]
enum ReadPhase {
    Head(Instant),
    Body(Instant),
    Active,
    NextHead { buffered: bool },
    Idle(Instant),
}

impl ReadPhase {
    fn deadline(self) -> Option<Instant> {
        match self {
            Self::Head(deadline) | Self::Body(deadline) => Some(deadline),
            Self::Idle(since) => Some(since + IDLE_TIMEOUT),
            Self::Active | Self::NextHead { .. } => None,
        }
    }
}

impl State {
    pub(super) fn begin(&mut self, now: Instant, has_body: bool) {
        self.reading = if has_body {
            ReadPhase::Body(self.reading.deadline().unwrap_or(now + READ_TIMEOUT))
        } else {
            ReadPhase::Active
        };
        self.write_until = Some(now + WRITE_TIMEOUT);
    }
}

// Hyper signals header parsing; the shared read phase supplies its live deadline.
pub(super) struct HeaderTimer(pub(super) Arc<Mutex<State>>);

impl HeaderTimer {
    fn start(&self) {
        let mut state = self.0.lock().expect("HTTP state lock");
        // Before starting the next head, Hyper probes the socket only if its buffer is
        // empty and its last read did not block. No pending read means bytes are ready.
        let buffered = !state.read_blocked;
        match state.reading {
            ReadPhase::Idle(since) if buffered => {
                state.reading = ReadPhase::Head(since + READ_TIMEOUT);
            }
            ReadPhase::Active | ReadPhase::Body(_) => {
                state.reading = ReadPhase::NextHead { buffered };
            }
            _ => {}
        }
    }

    fn new_sleep(&self) -> Pin<Box<dyn rt::Sleep>> {
        self.start();
        Box::pin(HeaderSleep(self.0.clone()))
    }
}

impl rt::Timer for HeaderTimer {
    fn sleep(&self, _: Duration) -> Pin<Box<dyn rt::Sleep>> {
        self.new_sleep()
    }

    fn sleep_until(&self, _: std::time::Instant) -> Pin<Box<dyn rt::Sleep>> {
        self.new_sleep()
    }

    fn reset(&self, _: &mut Pin<Box<dyn rt::Sleep>>, _: std::time::Instant) {
        self.start();
    }
}

// Poll the live deadline: an empty connection can become active during the same header read.
struct HeaderSleep(Arc<Mutex<State>>);

impl rt::Sleep for HeaderSleep {}

impl Future for HeaderSleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut state = self.0.lock().expect("HTTP state lock");
        let deadline = state.reading.deadline();
        state.read_timer.poll(cx, deadline)
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(log) = self.response.take() {
            log.emit(Some(("response_write_failed", "write")));
        }
    }
}

impl ConnectionIo {
    pub(super) fn new(stream: TcpStream) -> (Self, Arc<Mutex<State>>) {
        let state = Arc::new(Mutex::new(State {
            reading: ReadPhase::Head(Instant::now() + READ_TIMEOUT),
            read_blocked: false,
            read_timer: Timer::default(),
            write_until: None,
            response: None,
            wrote_response: false,
        }));
        (
            Self {
                stream,
                state: state.clone(),
                write_timer: Timer::default(),
            },
            state,
        )
    }

    fn written(&self, result: &Poll<io::Result<usize>>) {
        if matches!(result, Poll::Ready(Ok(n)) if *n > 0) {
            let mut state = self.state.lock().expect("HTTP state lock");
            if state.response.is_some() {
                state.wrote_response = true;
            }
        }
    }
}

impl AsyncRead for ConnectionIo {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let mut state = this.state.lock().expect("HTTP state lock");
        let deadline = state.reading.deadline();
        if Timer::expired(deadline) {
            return timed_out();
        }
        let before = buf.filled().len();
        let result = Pin::new(&mut this.stream).poll_read(cx, buf);
        state.read_blocked = result.is_pending();
        if matches!(result, Poll::Ready(Ok(()))) && buf.filled().len() > before {
            match state.reading {
                ReadPhase::Idle(_) => {
                    state.reading = ReadPhase::Head(Instant::now() + READ_TIMEOUT)
                }
                ReadPhase::NextHead { ref mut buffered } => *buffered = true,
                _ => {}
            }
        }
        // Hyper polls the header timer itself; only body reads need a separate poll here.
        if result.is_pending() && matches!(state.reading, ReadPhase::Body(_)) {
            return state.read_timer.pending(cx, deadline);
        }
        result
    }
}

impl AsyncWrite for ConnectionIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let deadline = self.state.lock().expect("HTTP state lock").write_until;
        if Timer::expired(deadline) {
            return timed_out();
        }
        let result = Pin::new(&mut self.stream).poll_write(cx, buf);
        if result.is_pending() {
            return self.write_timer.pending(cx, deadline);
        }
        self.written(&result);
        result
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let deadline = self.state.lock().expect("HTTP state lock").write_until;
        if Timer::expired(deadline) {
            return timed_out();
        }
        let result = Pin::new(&mut self.stream).poll_write_vectored(cx, bufs);
        if result.is_pending() {
            return self.write_timer.pending(cx, deadline);
        }
        self.written(&result);
        result
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match Pin::new(&mut self.stream).poll_flush(cx) {
            Poll::Ready(Ok(())) => {
                let log = {
                    let mut state = self.state.lock().expect("HTTP state lock");
                    if !state.wrote_response {
                        return Poll::Ready(Ok(()));
                    }
                    state.wrote_response = false;
                    state.write_until = None;
                    let now = Instant::now();
                    let next_head = matches!(state.reading, ReadPhase::NextHead { .. });
                    state.reading = match state.reading {
                        ReadPhase::NextHead { buffered: true } => {
                            ReadPhase::Head(now + READ_TIMEOUT)
                        }
                        _ => ReadPhase::Idle(now),
                    };
                    if next_head {
                        // The parser was already waiting while the previous write was pending.
                        cx.waker().wake_by_ref();
                    }
                    state.response.take()
                };
                if let Some(log) = log {
                    log.emit(None);
                }
                Poll::Ready(Ok(()))
            }
            result => result,
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[derive(Default)]
struct Timer(Option<Pin<Box<Sleep>>>);

impl Timer {
    fn expired(deadline: Option<Instant>) -> bool {
        deadline.is_some_and(|deadline| deadline <= Instant::now())
    }

    fn pending<T>(
        &mut self,
        cx: &mut Context<'_>,
        deadline: Option<Instant>,
    ) -> Poll<io::Result<T>> {
        self.poll(cx, deadline)
            .map(|()| Err(io::ErrorKind::TimedOut.into()))
    }

    fn poll(&mut self, cx: &mut Context<'_>, deadline: Option<Instant>) -> Poll<()> {
        let Some(deadline) = deadline else {
            return Poll::Pending;
        };
        let sleep = self
            .0
            .get_or_insert_with(|| Box::pin(time::sleep_until(deadline)));
        if sleep.deadline() != deadline {
            sleep.as_mut().reset(deadline);
        }
        sleep.as_mut().poll(cx)
    }
}

fn timed_out<T>() -> Poll<io::Result<T>> {
    Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
}
