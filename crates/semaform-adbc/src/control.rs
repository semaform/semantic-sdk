//! Time limits and cancelling.
//!
//! There are two parts that do not know each other. [`Stop`] decides, in the thread that calls
//! the driver. [`Helper`] is a thread that only wakes a driver that is busy.
#![forbid(unsafe_code)]

use std::fmt;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use adbc_core::CancelHandle;

/// How long the helper waits before it asks the driver to cancel once more.
const AGAIN: Duration = Duration::from_secs(1);

/// When a call to a driver has to stop. By default it never has to, because the right time
/// limit depends on the statement.
///
/// To stop, the driver is asked to cancel, and once more every second. **A driver that ignores
/// this makes the call last longer than the limit.** Whatever it returns in the end, the call
/// is then a failure.
#[derive(Clone, Debug, Default)]
pub struct Control {
    /// How long the call may take, from its start to the end of its result. That includes the
    /// time that the caller spends between two batches. One that is too large for the clock is
    /// no limit.
    pub timeout: Option<Duration>,
    /// Stops the call when it is used.
    pub cancel: Option<Cancel>,
}

/// Stops calls from another thread. Clones belong together: using one uses all.
///
/// It can be given to several calls, one after the other or at the same time, and stays
/// cancelled. A call that starts with it afterwards sends nothing. So a program can have one for
/// Ctrl-C and need not know what is running.
#[derive(Clone, Default)]
pub struct Cancel(Arc<Shared>);

#[derive(Default)]
struct Shared {
    /// Set while `lock` is held, and read without it.
    cancelled: AtomicBool,
    lock: Mutex<()>,
    changed: Condvar,
    /// Whether a helper is about to end. A test holds `lock` until then.
    #[cfg(test)]
    ending: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, ()> {
        // The lock guards no data that a panic could leave half changed.
        self.lock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets a flag that helpers wait for.
    fn set(&self, flag: &AtomicBool) {
        let guard = self.lock();
        flag.store(true, Ordering::SeqCst);
        drop(guard);
        self.changed.notify_all();
    }
}

impl Cancel {
    /// One that is not cancelled yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Stops everything that has this `Cancel`. It returns at once and does not wait for that.
    ///
    /// It takes a lock, so do not call it in a signal handler itself, but in a thread that the
    /// handler wakes.
    pub fn cancel(&self) {
        self.0.set(&self.0.cancelled);
    }

    /// Whether it was used.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
impl Cancel {
    /// Keeps helpers from noticing anything.
    pub(crate) fn hold(&self) -> MutexGuard<'_, ()> {
        self.0.lock()
    }

    /// Whether a call has come to its end and is waiting for its helper.
    pub(crate) fn is_ending(&self) -> bool {
        self.0.ending.load(Ordering::SeqCst)
    }
}

impl fmt::Debug for Cancel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cancel")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

/// Why a call has to stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    TimeLimit(Duration),
    Cancelled,
}

/// Decides whether a call that has started has to stop.
#[derive(Debug)]
pub(crate) struct Stop {
    /// The limit as it was given, and when it is reached.
    limit: Option<(Duration, Instant)>,
    cancel: Option<Cancel>,
}

impl Control {
    /// The time starts now.
    pub(crate) fn start(&self) -> Stop {
        let deadline = |timeout| Some((timeout, Instant::now().checked_add(timeout)?));
        Stop {
            limit: self.timeout.and_then(deadline),
            cancel: self.cancel.clone(),
        }
    }
}

impl Stop {
    /// It looks at the clock itself and never waits for a helper.
    pub(crate) fn check(&self) -> Result<(), Stopped> {
        if self.cancel.as_ref().is_some_and(Cancel::is_cancelled) {
            return Err(Stopped::Cancelled);
        }
        match self.limit {
            Some((timeout, deadline)) if Instant::now() >= deadline => {
                Err(Stopped::TimeLimit(timeout))
            }
            _ => Ok(()),
        }
    }

    /// Starts a helper that wakes the driver when it is time to stop. `None` if that can never
    /// be.
    pub(crate) fn watch(&self, handle: Box<dyn CancelHandle>) -> io::Result<Option<Helper>> {
        if self.limit.is_none() && self.cancel.is_none() {
            return Ok(None);
        }
        let shared = self.cancel.clone().unwrap_or_default().0;
        let ended = Arc::new(AtomicBool::new(false));
        let deadline = self.limit.map(|(_, deadline)| deadline);
        let (waits_for, until) = (Arc::clone(&shared), Arc::clone(&ended));
        let thread = thread::Builder::new()
            .name("semaform-adbc-cancel".to_owned())
            .spawn(move || help(&waits_for, &until, deadline, &*handle))?;
        Ok(Some(Helper {
            shared,
            ended,
            thread: Some(thread),
        }))
    }
}

/// A thread that asks a driver to cancel when it is time to stop. It ends when this is dropped,
/// which waits for it, so that it cannot hit what runs next.
pub(crate) struct Helper {
    shared: Arc<Shared>,
    ended: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Helper {
    fn drop(&mut self) {
        #[cfg(test)]
        self.shared.ending.store(true, Ordering::SeqCst);
        self.shared.set(&self.ended);
        if let Some(thread) = self.thread.take() {
            // It only fails if the thread has panicked. Then it has ended too.
            let _ = thread.join();
        }
    }
}

fn help(shared: &Shared, ended: &AtomicBool, deadline: Option<Instant>, handle: &dyn CancelHandle) {
    let is_ended = || ended.load(Ordering::SeqCst);
    let mut guard = shared.lock();
    while !is_ended() {
        let left = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
        if shared.cancelled.load(Ordering::SeqCst) || left == Some(Duration::ZERO) {
            drop(guard);
            // Some drivers say that there is nothing to cancel yet. The next time can help.
            let _ = handle.try_cancel();
            // The end of other calls with the same `Cancel` wakes this one too, but is no reason
            // to repeat.
            let waited = shared
                .changed
                .wait_timeout_while(shared.lock(), AGAIN, |()| !is_ended());
            guard = waited.unwrap_or_else(PoisonError::into_inner).0;
        } else if let Some(left) = left {
            let waited = shared.changed.wait_timeout(guard, left);
            guard = waited.unwrap_or_else(PoisonError::into_inner).0;
        } else {
            let waited = shared.changed.wait(guard);
            guard = waited.unwrap_or_else(PoisonError::into_inner);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::thread;
    use std::time::{Duration, Instant};

    use adbc_core::CancelHandle;

    use super::*;

    const SOON: Duration = Duration::from_secs(5);

    #[derive(Clone, Default)]
    struct Calls(Arc<AtomicUsize>);

    impl Calls {
        fn count(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }

        fn handle(&self) -> Box<dyn CancelHandle> {
            Box::new(self.clone())
        }

        fn wait_for(&self, count: usize) {
            let start = Instant::now();
            while self.count() < count {
                assert!(start.elapsed() < SOON, "{} of {count} calls", self.count());
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    impl CancelHandle for Calls {
        fn try_cancel(&self) -> adbc_core::error::Result<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            // The helper has to go on after an error.
            let status = adbc_core::error::Status::InvalidState;
            Err(adbc_core::error::Error::with_message_and_status("", status))
        }
    }

    fn limit(timeout: Duration) -> Control {
        Control {
            timeout: Some(timeout),
            ..Control::default()
        }
    }

    fn by(cancel: &Cancel) -> Control {
        Control {
            cancel: Some(cancel.clone()),
            ..Control::default()
        }
    }

    #[test]
    fn no_control_never_stops() {
        let stop = Control::default().start();
        assert_eq!(stop.check(), Ok(()));
        assert!(stop.watch(Calls::default().handle()).unwrap().is_none());
    }

    #[test]
    fn zero_is_over_at_once() {
        let stop = limit(Duration::ZERO).start();
        assert_eq!(stop.check(), Err(Stopped::TimeLimit(Duration::ZERO)));
    }

    #[test]
    fn a_limit_too_large_is_none() {
        let calls = Calls::default();
        let stop = limit(Duration::MAX).start();
        assert_eq!(stop.check(), Ok(()));
        drop(stop.watch(calls.handle()).unwrap());
        assert_eq!(calls.count(), 0);
    }

    #[test]
    fn cancel_counts_before_the_limit() {
        let cancel = Cancel::new();
        cancel.cancel();
        let control = Control {
            timeout: Some(Duration::ZERO),
            cancel: Some(cancel),
        };
        assert_eq!(control.start().check(), Err(Stopped::Cancelled));
    }

    #[test]
    fn a_clone_cancels_too() {
        let cancel = Cancel::new();
        let stop = by(&cancel).start();
        assert!(!cancel.is_cancelled());
        assert_eq!(stop.check(), Ok(()));
        cancel.clone().cancel();
        assert!(cancel.is_cancelled());
        assert_eq!(stop.check(), Err(Stopped::Cancelled));
        assert_eq!(format!("{cancel:?}"), "Cancel { cancelled: true }");
    }

    #[test]
    fn stays_cancelled() {
        let cancel = Cancel::new();
        cancel.cancel();
        cancel.cancel();
        for _ in 0..2 {
            assert_eq!(by(&cancel).start().check(), Err(Stopped::Cancelled));
        }
    }

    #[test]
    fn the_helper_repeats() {
        let calls = Calls::default();
        let stop = limit(Duration::from_millis(10)).start();
        let _helper = stop.watch(calls.handle()).unwrap().unwrap();
        calls.wait_for(2);
    }

    #[test]
    fn the_helper_wakes_for_a_cancel() {
        let (calls, cancel) = (Calls::default(), Cancel::new());
        let _helper = by(&cancel).start().watch(calls.handle()).unwrap().unwrap();
        assert_eq!(calls.count(), 0);
        thread::spawn(move || cancel.cancel());
        calls.wait_for(1);
    }

    #[test]
    fn ending_joins() {
        let (calls, cancel) = (Calls::default(), Cancel::new());
        let helper = by(&cancel).start().watch(calls.handle()).unwrap();
        drop(helper);
        assert_eq!(Arc::strong_count(&calls.0), 1);
        cancel.cancel();
        assert_eq!(calls.count(), 0);
    }

    struct Blocks(Sender<()>, std::sync::Mutex<Receiver<()>>);

    impl CancelHandle for Blocks {
        fn try_cancel(&self) -> adbc_core::error::Result<()> {
            self.0.send(()).unwrap();
            self.1.lock().unwrap().recv().unwrap();
            Ok(())
        }
    }

    #[test]
    fn ending_waits_for_a_running_cancel() {
        let (began, begins) = channel();
        let (go, goes) = channel();
        let handle = Box::new(Blocks(began, goes.into()));
        let helper = limit(Duration::ZERO).start().watch(handle).unwrap();
        begins.recv_timeout(SOON).unwrap();
        let (ended, ends) = channel();
        thread::spawn(move || {
            drop(helper);
            ended.send(()).unwrap();
        });
        assert!(ends.recv_timeout(Duration::from_millis(100)).is_err());
        go.send(()).unwrap();
        ends.recv_timeout(SOON).unwrap();
    }

    #[test]
    fn checks_do_not_wait_for_the_helper() {
        let (calls, cancel) = (Calls::default(), Cancel::new());
        let held = cancel.hold();
        let control = Control {
            timeout: Some(Duration::from_millis(10)),
            cancel: Some(cancel.clone()),
        };
        let stop = control.start();
        let helper = stop.watch(calls.handle()).unwrap();
        thread::sleep(Duration::from_millis(20));
        let seen = (stop.check(), calls.count(), cancel.is_ending());
        // A failed assertion would otherwise wait for the helper, which waits for this.
        drop(held);
        let limit = Stopped::TimeLimit(Duration::from_millis(10));
        assert_eq!(seen, (Err(limit), 0, false));
        drop(helper);
        assert!(cancel.is_ending());
    }

    #[test]
    fn the_end_of_another_call_is_no_reason_to_repeat() {
        let cancel = Cancel::new();
        let calls = Calls::default();
        let watch = |calls: &Calls| by(&cancel).start().watch(calls.handle()).unwrap();
        let _helper = watch(&calls);
        let others: Vec<_> = (0..20).map(|_| watch(&Calls::default())).collect();
        let start = Instant::now();
        cancel.cancel();
        calls.wait_for(1);
        for other in others {
            drop(other);
            thread::sleep(Duration::from_millis(5));
        }
        let count = calls.count();
        let at_most = 1 + start.elapsed().as_secs();
        assert!(count as u64 <= at_most, "{count} calls");
    }

    #[test]
    fn one_cancel_wakes_several_helpers() {
        let cancel = Cancel::new();
        let calls: [Calls; 3] = std::array::from_fn(|_| Calls::default());
        let watch = |calls: &Calls| by(&cancel).start().watch(calls.handle()).unwrap();
        let _helpers = calls.each_ref().map(watch);
        cancel.cancel();
        calls.iter().for_each(|calls| calls.wait_for(1));
    }
}
