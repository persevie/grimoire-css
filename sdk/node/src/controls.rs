//! Test-only orchestration of actual owner/core boundaries. Absent from normal builds.
use napi_derive::napi;
use std::{
  cell::RefCell,
  collections::{HashMap, VecDeque},
  sync::{
    Arc, Condvar, LazyLock, Mutex,
    atomic::{AtomicU32, Ordering},
  },
};
pub struct Gate {
  phase: u32,
  state: Mutex<(bool, bool)>,
  ready: Condvar,
}
impl Gate {
  pub fn checkpoint(&self, phase: u32) {
    if self.phase != phase {
      return;
    }
    let mut s = self.state.lock().unwrap();
    s.0 = true;
    while !s.1 {
      s = self.ready.wait(s).unwrap();
    }
  }
  pub fn release(&self) {
    self.state.lock().unwrap().1 = true;
    self.ready.notify_all();
  }
}
static NEXT: AtomicU32 = AtomicU32::new(1);
static GATES: LazyLock<Mutex<HashMap<u32, Arc<Gate>>>> =
  LazyLock::new(|| Mutex::new(HashMap::new()));
thread_local! {static ARMED:RefCell<Option<Arc<Gate>>>=const {RefCell::new(None)};}
// Phase 3 gates hold the next explicit cleanup job on the process cleanup thread, in arm order.
static CLEANUPS: LazyLock<Mutex<VecDeque<Arc<Gate>>>> =
  LazyLock::new(|| Mutex::new(VecDeque::new()));
pub static RUNS: AtomicU32 = AtomicU32::new(0);
thread_local! {static TAG:RefCell<u32>=const {RefCell::new(0)};}
// Tags of queued requests in the order the pool granted them.
static ADMITTED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
pub fn take_tag() -> u32 {
  TAG.with(|t| std::mem::take(&mut *t.borrow_mut()))
}
pub fn admitted(tag: u32) {
  if tag != 0 {
    ADMITTED.lock().unwrap().push(tag);
  }
}
/// Tags the next request reserved by this Env caller.
#[napi]
pub fn control_tag(tag: u32) {
  TAG.with(|t| *t.borrow_mut() = tag);
}
/// Returns and clears the grant order of tagged queued requests.
#[napi]
pub fn control_admitted() -> Vec<u32> {
  std::mem::take(&mut *ADMITTED.lock().unwrap())
}
pub fn take() -> Option<Arc<Gate>> {
  ARMED.with(|a| a.borrow_mut().take())
}
pub fn take_cleanup() -> Option<Arc<Gate>> {
  CLEANUPS.lock().unwrap().pop_front()
}
#[napi]
pub fn control_arm(phase: u32) -> napi::Result<u32> {
  if phase > 3 {
    return Err(napi::Error::from_reason("unknown gate phase"));
  }
  let mut gates = GATES.lock().unwrap();
  if gates.len() == 4 {
    return Err(napi::Error::from_reason("four control gates already armed"));
  }
  let id = NEXT.fetch_add(1, Ordering::Relaxed);
  let gate = Arc::new(Gate {
    phase,
    state: Mutex::new((false, false)),
    ready: Condvar::new(),
  });
  if phase == 3 {
    CLEANUPS.lock().unwrap().push_back(gate.clone());
  } else {
    ARMED.with(|a| {
      assert!(a.borrow().is_none(), "one armed gate per Env caller");
      *a.borrow_mut() = Some(gate.clone());
    });
  }
  gates.insert(id, gate);
  Ok(id)
}
#[napi]
pub fn control_reached(id: u32) -> bool {
  GATES
    .lock()
    .unwrap()
    .get(&id)
    .is_some_and(|g| g.state.lock().unwrap().0)
}
#[napi]
pub fn control_release(id: u32) {
  if let Some(g) = GATES.lock().unwrap().remove(&id) {
    g.release();
  }
}
#[napi]
pub fn control_runs() -> u32 {
  RUNS.load(Ordering::Acquire)
}
#[napi]
pub fn control_decimal() -> String {
  super::protocol::decimal_id(9_007_199_254_740_993)
}
