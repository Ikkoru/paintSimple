//! Work that can take longer than a frame (decoding, encoding, reading and
//! writing files) runs on a worker thread, so the UI thread never waits on
//! it (PLAN.md, Architecture: Threads). A job's result comes back to the
//! UI thread, which runs the job's completion with it.
//!
//! A worker puts its result in a queue and posts [`WM_APP_JOB_DONE`] to the
//! main window; the window procedure calls [`run_finished`]. A job that
//! finishes before the window exists (the file named on the command line,
//! decoded while the window is created) waits in the queue until
//! [`set_main_window`] posts for it.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// To the main window: a job's result is queued.
pub const WM_APP_JOB_DONE: u32 = WM_APP + 0x40;

type Done = Box<dyn FnOnce(Box<dyn Any + Send>)>;

/// The main window, once it exists, as a raw handle value: HWND is not
/// `Send`.
static MAIN: AtomicIsize = AtomicIsize::new(0);
/// Finished jobs' results, waiting for the UI thread.
static FINISHED: Mutex<Vec<(u64, Box<dyn Any + Send>)>> = Mutex::new(Vec::new());

thread_local! {
    /// The UI thread's completions, by job.
    static WAITING: RefCell<HashMap<u64, Done>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u64> = const { Cell::new(1) };
}

/// Whether a job's worker initialises COM (multithreaded) first: anything
/// that calls `codec` does, which WIC needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Com {
    Yes,
    No,
}

/// Runs `work` on a new worker thread, then `done` with its result on the
/// UI thread. Call from the UI thread.
pub fn spawn<T: Send + 'static>(com: Com, work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    let id = NEXT.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    WAITING.with(|w| {
        w.borrow_mut().insert(
            id,
            Box::new(move |any: Box<dyn Any + Send>| {
                if let Ok(t) = any.downcast::<T>() {
                    done(*t);
                }
            }),
        )
    });
    std::thread::spawn(move || {
        // SAFETY: initialises COM for this thread, which no one else has
        // touched; paired below.
        let com_ok = com == Com::Yes && unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let result = work();
        if com_ok {
            // SAFETY: pairs the successful CoInitializeEx above, on the
            // same thread, after the last COM call.
            unsafe { CoUninitialize() };
        }
        FINISHED.lock().unwrap_or_else(|e| e.into_inner()).push((id, Box::new(result)));
        post();
    });
}

fn post() {
    let main = MAIN.load(Ordering::Acquire);
    if main != 0 {
        // SAFETY: posting to a window handle value; a destroyed window
        // makes the call fail harmlessly.
        let _ = unsafe { PostMessageW(Some(HWND(main as *mut _)), WM_APP_JOB_DONE, WPARAM(0), LPARAM(0)) };
    }
}

/// The main window exists: results from now on are posted to it, and any
/// already queued are run.
pub fn set_main_window(main: HWND) {
    MAIN.store(main.0 as isize, Ordering::Release);
    post();
}

/// On [`WM_APP_JOB_DONE`]: runs the completions of the jobs that have
/// finished. A completion may open a modal loop (a message box), in which
/// this runs again for other jobs.
pub fn run_finished() {
    loop {
        let next = {
            let mut q = FINISHED.lock().unwrap_or_else(|e| e.into_inner());
            (!q.is_empty()).then(|| q.remove(0))
        };
        let Some((id, result)) = next else { break };
        if let Some(done) = WAITING.with(|w| w.borrow_mut().remove(&id)) {
            done(result);
        }
    }
}
