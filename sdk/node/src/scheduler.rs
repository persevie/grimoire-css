use super::protocol::Failure;
use std::{
  collections::VecDeque,
  sync::{Arc, LazyLock, Mutex},
  thread::JoinHandle,
};

/// Reserve four slots for sessions and four for creation requests, matching the root limit.
const QUEUE_LIMIT: usize = 8;

/// Process admission: a bounded FIFO queue that waits for a task slot and for every cleanup
/// started before the entry was queued. Later cleanups do not delay it.
struct Admission<T> {
  used: usize,
  limit: usize,
  cleanups: Vec<u64>,
  next_cleanup: u64,
  queue: VecDeque<(u64, T)>,
}
enum Admit<T> {
  Ready,
  Queued,
  Full(T),
}
impl<T> Admission<T> {
  const fn new(limit: usize) -> Self {
    Self {
      used: 0,
      limit,
      cleanups: Vec::new(),
      next_cleanup: 0,
      queue: VecDeque::new(),
    }
  }
  fn admissible(&self, barrier: u64) -> bool {
    self.used < self.limit && self.cleanups.iter().all(|&started| started >= barrier)
  }
  fn reserve(&mut self, entry: T) -> Admit<T> {
    if self.queue.is_empty() && self.admissible(self.next_cleanup) {
      self.used += 1;
      return Admit::Ready;
    }
    if self.queue.len() == QUEUE_LIMIT {
      return Admit::Full(entry);
    }
    self.queue.push_back((self.next_cleanup, entry));
    Admit::Queued
  }
  /// Grants the head while it is admissible; strict FIFO, so a blocked head blocks the rest.
  fn pump(&mut self) -> Vec<T> {
    let mut granted = Vec::new();
    while self
      .queue
      .front()
      .is_some_and(|&(barrier, _)| self.admissible(barrier))
    {
      self.used += 1;
      granted.push(self.queue.pop_front().unwrap().1);
    }
    granted
  }
  fn release(&mut self) -> Vec<T> {
    self.used = self.used.checked_sub(1).expect("balanced SDK task permit");
    self.pump()
  }
  fn start_cleanup(&mut self) -> u64 {
    let id = self.next_cleanup;
    self.next_cleanup += 1;
    self.cleanups.push(id);
    id
  }
  fn finish_cleanup(&mut self, id: u64) -> Vec<T> {
    let index = self
      .cleanups
      .iter()
      .position(|&started| started == id)
      .expect("balanced SDK cleanup priority");
    self.cleanups.swap_remove(index);
    self.pump()
  }
  fn remove(&mut self, matches: impl Fn(&T) -> bool) -> bool {
    let before = self.queue.len();
    self.queue.retain(|(_, entry)| !matches(entry));
    self.queue.len() != before
  }
}

type Wake = napi::JsDeferred<(), fn(napi::Env) -> napi::Result<()>>;
enum WaitState {
  Queued(Option<Wake>),
  Granted,
  Taken,
  Cancelled,
}
/// A queued request. Its state changes only under the pool lock.
pub struct Waiter {
  state: Mutex<WaitState>,
  #[cfg(feature = "sdk-controls")]
  tag: u32,
}
pub enum Taken {
  Permit(Permit),
  Queued,
  Cancelled,
}

static POOL: LazyLock<Mutex<Admission<Arc<Waiter>>>> = LazyLock::new(|| {
  Mutex::new(Admission::new(
    std::thread::available_parallelism()
      .map_or(1, usize::from)
      .min(4),
  ))
});

fn resolved(_: napi::Env) -> napi::Result<()> {
  Ok(())
}
/// Marks granted waiters under the pool lock; the caller wakes them after unlocking.
fn grant(waiters: Vec<Arc<Waiter>>) -> Vec<Wake> {
  waiters
    .into_iter()
    .filter_map(|waiter| {
      #[cfg(feature = "sdk-controls")]
      super::controls::admitted(waiter.tag);
      let mut state = waiter.state.lock().unwrap();
      match std::mem::replace(&mut *state, WaitState::Granted) {
        WaitState::Queued(wake) => wake,
        _ => unreachable!("only queued waiters are in the admission queue"),
      }
    })
    .collect()
}
fn wake(wakes: Vec<Wake>) {
  // A threadsafe-function call: never waits for JS, safe on the cleanup thread and after Env teardown.
  for wake in wakes {
    wake.resolve(resolved);
  }
}

pub struct Permit;
impl Drop for Permit {
  fn drop(&mut self) {
    let wakes = {
      let mut pool = POOL.lock().unwrap();
      let granted = pool.release();
      grant(granted)
    };
    wake(wakes);
  }
}
pub struct CleanupPriority(u64);
impl CleanupPriority {
  pub fn new() -> Self {
    Self(POOL.lock().unwrap().start_cleanup())
  }
}
impl Drop for CleanupPriority {
  fn drop(&mut self) {
    let wakes = {
      let mut pool = POOL.lock().unwrap();
      let granted = pool.finish_cleanup(self.0);
      grant(granted)
    };
    wake(wakes);
  }
}
pub enum Reservation {
  Ready(Permit),
  Queued(Arc<Waiter>),
}
pub fn reserve() -> Result<Reservation, Box<Failure>> {
  let waiter = Arc::new(Waiter {
    state: Mutex::new(WaitState::Queued(None)),
    #[cfg(feature = "sdk-controls")]
    tag: super::controls::take_tag(),
  });
  match POOL.lock().unwrap().reserve(waiter.clone()) {
    Admit::Ready => Ok(Reservation::Ready(Permit)),
    Admit::Queued => Ok(Reservation::Queued(waiter)),
    Admit::Full(_) => Err(Failure::busy("process")),
  }
}
impl Waiter {
  /// Registers the wake-up for a queued waiter, or wakes at once if it already left the queue.
  pub fn wait(&self, deferred: Wake) {
    {
      let _pool = POOL.lock().unwrap();
      let mut state = self.state.lock().unwrap();
      if let WaitState::Queued(slot @ None) = &mut *state {
        *slot = Some(deferred);
        return;
      }
    }
    deferred.resolve(resolved);
  }
  pub fn take(&self) -> Taken {
    let _pool = POOL.lock().unwrap();
    let mut state = self.state.lock().unwrap();
    match &*state {
      WaitState::Granted => {
        *state = WaitState::Taken;
        Taken::Permit(Permit)
      }
      WaitState::Queued(_) => Taken::Queued,
      WaitState::Taken | WaitState::Cancelled => Taken::Cancelled,
    }
  }
  /// Leaves the queue, or returns a granted but untaken slot. A taken permit is unaffected.
  pub fn cancel(self: &Arc<Self>) {
    let mut wakes = Vec::new();
    {
      let mut pool = POOL.lock().unwrap();
      let mut state = self.state.lock().unwrap();
      match std::mem::replace(&mut *state, WaitState::Cancelled) {
        WaitState::Queued(wake) => {
          drop(state);
          assert!(pool.remove(|entry| Arc::ptr_eq(entry, self)));
          wakes.extend(wake);
          let granted = pool.pump();
          wakes.extend(grant(granted));
        }
        WaitState::Granted => {
          drop(state);
          let granted = pool.release();
          wakes.extend(grant(granted));
        }
        other => *state = other,
      }
    }
    wake(wakes);
  }
}

type Cleanup = Box<dyn FnOnce() + Send>;
struct Cleaner {
  queue: VecDeque<Cleanup>,
  running: bool,
  thread: Option<JoinHandle<()>>,
}
static CLEANER: LazyLock<Mutex<Cleaner>> = LazyLock::new(|| {
  Mutex::new(Cleaner {
    queue: VecDeque::new(),
    running: false,
    thread: None,
  })
});
pub fn enqueue(job: Cleanup) -> Result<(), Cleanup> {
  let mut cleaner = CLEANER.lock().unwrap();
  if cleaner.queue.len() == 4 {
    return Err(job);
  }
  cleaner.queue.push_back(job);
  if !cleaner.running {
    // A previous worker set running=false only after its last queue access.
    if let Some(thread) = cleaner.thread.take() {
      thread.join().expect("SDK cleanup worker panicked");
    }
    cleaner.running = true;
    cleaner.thread = Some(
      std::thread::Builder::new()
        .name("grimoire-sdk-cleanup".into())
        .spawn(|| {
          loop {
            let job = {
              let mut cleaner = CLEANER.lock().unwrap();
              match cleaner.queue.pop_front() {
                Some(job) => job,
                None => {
                  cleaner.running = false;
                  return;
                }
              }
            };
            job();
          }
        })
        .expect("create SDK cleanup worker"),
    );
  }
  Ok(())
}
pub fn drain() {
  // Called only during final Env teardown, never for normal close/GC on the event loop.
  let thread = CLEANER.lock().unwrap().thread.take();
  if let Some(thread) = thread {
    thread.join().expect("SDK cleanup worker panicked");
  }
}
pub fn counts() -> (u32, u32, u32, u32) {
  let pool = POOL.lock().unwrap();
  (
    pool.used as u32,
    pool.cleanups.len() as u32,
    pool.limit as u32,
    pool.queue.len() as u32,
  )
}

#[cfg(test)]
mod tests {
  use super::{Admission, Admit, QUEUE_LIMIT};

  fn queued(admission: &mut Admission<u32>, entry: u32) {
    assert!(matches!(admission.reserve(entry), Admit::Queued));
  }

  #[test]
  fn full_pool_queues_in_fifo_order_and_never_lets_a_newcomer_pass() {
    let mut a = Admission::new(1);
    assert!(matches!(a.reserve(0), Admit::Ready));
    queued(&mut a, 1);
    queued(&mut a, 2);
    assert_eq!(a.release(), vec![1]);
    assert_eq!(a.release(), vec![2]);
    assert!(a.release().is_empty());
    assert!(matches!(a.reserve(3), Admit::Ready));
  }

  #[test]
  fn waits_only_for_cleanups_started_before_it_was_queued() {
    let mut a = Admission::new(4);
    let earlier = a.start_cleanup();
    queued(&mut a, 1);
    let later = a.start_cleanup();
    queued(&mut a, 2);
    assert_eq!(a.finish_cleanup(earlier), vec![1]);
    assert_eq!(a.finish_cleanup(later), vec![2]);
  }

  #[test]
  fn queue_is_bounded_and_removal_keeps_order() {
    let mut a = Admission::new(4);
    let cleanup = a.start_cleanup();
    for entry in 0..QUEUE_LIMIT as u32 {
      queued(&mut a, entry);
    }
    assert!(matches!(a.reserve(99), Admit::Full(99)));
    assert!(a.remove(|&entry| entry == 0));
    assert!(!a.remove(|&entry| entry == 0));
    assert_eq!(a.finish_cleanup(cleanup), vec![1, 2, 3, 4]);
  }
}
