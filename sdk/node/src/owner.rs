use super::{
  protocol::*,
  scheduler::{self, CleanupPriority, Permit, Reservation, Taken, Waiter},
};
use grimoire_css_lib::{
  BuildSession, Cancellation, Change, ChangeSet, SessionOptions,
  config::{ConfigInMemory, ConfigInMemoryEntry},
};
use napi::{Env, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use std::{
  cell::RefCell,
  collections::HashMap,
  panic::{AssertUnwindSafe, catch_unwind},
  sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
  },
};
const INITIAL: u8 = 0;
const IDLE: u8 = 1;
const BUSY: u8 = 2;
const CLOSING: u8 = 3;
const CLOSED: u8 = 4;
const FAILED: u8 = 5;
static RESOURCES: AtomicUsize = AtomicUsize::new(0);
static ENVIRONMENTS: AtomicUsize = AtomicUsize::new(0);
static FAULTS: AtomicUsize = AtomicUsize::new(0);
struct ResourceCount;
impl ResourceCount {
  fn new() -> Self {
    RESOURCES.fetch_add(1, Ordering::AcqRel);
    Self
  }
}
impl Drop for ResourceCount {
  fn drop(&mut self) {
    RESOURCES.fetch_sub(1, Ordering::AcqRel);
  }
}
// NAPI strings have len+1 capacity. Avoid the shrink realloc in SourceText's
// into_boxed_str: on macOS it accumulates freed large pages in libmalloc.
// Keep the extra copy on this worker, and move exact-capacity inputs unchanged.
fn source_for_core(text: String) -> String {
  if text.capacity() == text.len() {
    text
  } else {
    text.as_str().to_owned()
  }
}

struct Entry {
  slot: Option<usize>,
  version: u64,
}
struct Resources {
  ledger: HashMap<String, Entry>,
  session: BuildSession,
  _count: ResourceCount,
}
impl Resources {
  fn source_id(&self, error: &grimoire_css_lib::GrimoireCssError) -> Option<String> {
    let slot = error
      .source()?
      .name()
      .strip_prefix("memory:0/")?
      .parse::<usize>()
      .ok()?;
    self
      .ledger
      .iter()
      .find(|(_, entry)| entry.slot == Some(slot))
      .map(|(id, _)| id.clone())
  }
  fn apply(
    &mut self,
    mut input: NativeInput,
    signal: &Signal,
    off_thread: bool,
  ) -> Result<NativeOutput, Box<Failure>> {
    if input.kind == "build" {
      return self
        .session
        .build(&signal.core)
        .map(|r| NativeOutput::report(r, off_thread))
        .map_err(|e| {
          let id = self.source_id(&e);
          Failure::core(e, false, "may-be-dirty", id)
        });
    }
    if input.kind == "settings" {
      let settings = input
        .settings
        .take()
        .ok_or_else(|| Failure::argument("settings", "missing full settings"))?
        .core()
        .map_err(|e| Failure::core(e, true, "unchanged", None))?;
      return self
        .session
        .apply(
          ChangeSet {
            changes: vec![Change::ConfigChanged(Some(settings))],
          },
          &signal.core,
        )
        .map(|r| NativeOutput::report(r, off_thread))
        .map_err(|e| {
          let id = self.source_id(&e);
          Failure::core(e, true, "may-be-dirty", id)
        });
    }
    if input.kind != "update" && input.kind != "remove" {
      return Err(Failure::argument("kind", "unknown native operation"));
    }
    let id = input
      .id
      .take()
      .filter(|id| !id.is_empty())
      .ok_or_else(|| Failure::argument("id", "missing source ID"))?;
    let raw = input
      .version
      .ok_or_else(|| Failure::argument("version", "missing version"))?;
    if !raw.is_finite() || raw < 0.0 || raw.fract() != 0.0 || raw > 9_007_199_254_740_991.0 {
      return Err(Failure::argument(
        "version",
        "version must be a nonnegative safe integer",
      ));
    }
    let version = raw as u64;
    if self
      .ledger
      .get(&id)
      .is_some_and(|entry| version <= entry.version)
    {
      let mut output = self
        .session
        .build(&signal.core)
        .map(|r| NativeOutput::report(r, off_thread))
        .map_err(|e| {
          let id = self.source_id(&e);
          Failure::core(e, false, "may-be-dirty", id)
        })?;
      output.diagnostics.push(NativeDiagnostic {
        code: "stale_documents".into(),
        count: Some(1),
        message: None,
      });
      return Ok(output);
    }
    if input.kind == "remove" && !self.ledger.contains_key(&id) {
      return Err(Failure::argument("id", "cannot remove an unknown source"));
    }
    if input.kind == "update" && input.text.is_none() {
      return Err(Failure::argument("text", "missing source text"));
    }
    if !self.ledger.contains_key(&id) && self.ledger.len() == 10_000 {
      let mut error = Failure::new(
        "RESOURCE_LIMIT",
        "memory document slots exceed10000",
        "unchanged",
      );
      error.resource = Some("memory document slots".into());
      error.limit = Some(10_000.0);
      return Err(error);
    }
    let before = self
      .session
      .memory_document_slots(0)
      .map_err(|e| Failure::new("INTERNAL_ERROR", e.to_string(), "closed"))?;
    let entry = self.ledger.entry(id.clone()).or_insert(Entry {
      slot: None,
      version,
    });
    entry.version = version;
    #[cfg(feature = "sdk-controls")]
    signal.checkpoint(1);
    let new_slot = entry.slot.is_none() && input.kind == "update";
    let changes = if input.kind == "update" {
      vec![Change::DocumentChanged {
        uri: format!("memory:0/{}", entry.slot.unwrap_or(before)),
        version,
        text: source_for_core(input.text.take().unwrap()),
      }]
    } else if let Some(slot) = entry.slot {
      vec![Change::DocumentClosed {
        uri: format!("memory:0/{slot}"),
      }]
    } else {
      Vec::new()
    };
    let result = self.session.apply(ChangeSet { changes }, &signal.core);
    let after = self
      .session
      .memory_document_slots(0)
      .map_err(|e| Failure::new("INTERNAL_ERROR", e.to_string(), "closed"))?;
    if after == before + 1 && new_slot {
      self.ledger.get_mut(&id).unwrap().slot = Some(before);
    } else if after != before {
      return Err(Failure::new(
        "INTERNAL_ERROR",
        "unexpected slot materialization",
        "closed",
      ));
    }
    result
      .map(|r| NativeOutput::report(r, off_thread))
      .map_err(|e| {
        let source = self.source_id(&e);
        Failure::core(e, false, "may-be-dirty", source)
      })
  }
}
struct Signal {
  core: Cancellation,
  waiter: Option<Arc<Waiter>>,
  aborted: AtomicBool,
  completed: AtomicBool,
  #[cfg(feature = "sdk-controls")]
  gate: Option<Arc<super::controls::Gate>>,
}
impl Signal {
  fn new(waiter: Option<Arc<Waiter>>) -> Self {
    Self {
      core: Cancellation::default(),
      waiter,
      aborted: AtomicBool::new(false),
      completed: AtomicBool::new(false),
      #[cfg(feature = "sdk-controls")]
      gate: super::controls::take(),
    }
  }
  #[cfg(feature = "sdk-controls")]
  fn checkpoint(&self, phase: u32) {
    if let Some(g) = &self.gate {
      g.checkpoint(phase);
    }
  }
  fn cancel(&self) {
    self.aborted.store(true, Ordering::Release);
    self.core.cancel();
    // A queued request leaves the admission queue; it never consumed a version.
    if let Some(waiter) = &self.waiter {
      waiter.cancel();
    }
  }
}
struct Registry {
  alive: Arc<AtomicBool>,
  owners: Mutex<Vec<Weak<Owner>>>,
}
thread_local! {static REGISTRIES:RefCell<HashMap<usize,Arc<Registry>>>=RefCell::new(HashMap::new());}
fn registry(env: Env) -> napi::Result<Arc<Registry>> {
  let key = env.raw() as usize;
  REGISTRIES.with(|registries| {
    if let Some(registry) = registries.borrow().get(&key) {
      return Ok(registry.clone());
    }
    let registry = Arc::new(Registry {
      alive: Arc::new(AtomicBool::new(true)),
      owners: Mutex::new(Vec::new()),
    });
    let cleanup = registry.clone();
    ENVIRONMENTS.fetch_add(1, Ordering::AcqRel);
    env.add_env_cleanup_hook(key, move |key| {
      cleanup.alive.store(false, Ordering::Release);
      let owners = std::mem::take(&mut *cleanup.owners.lock().unwrap());
      for owner in owners.into_iter().filter_map(|owner| owner.upgrade()) {
        owner.request_close();
        #[cfg(feature = "sdk-controls")]
        if let Some(signal) = owner.active.lock().unwrap().as_ref()
          && let Some(g) = &signal.gate
        {
          g.release();
        }
        // The Env cannot run another request; move any not-in-compute resources now.
        owner.queue_close();
      }
      if ENVIRONMENTS.fetch_sub(1, Ordering::AcqRel) == 1 {
        scheduler::drain();
      }
      REGISTRIES.with(|registries| {
        registries.borrow_mut().remove(&key);
      });
    })?;
    registries.borrow_mut().insert(key, registry.clone());
    Ok(registry)
  })
}
struct Owner {
  state: AtomicU8,
  resources: Mutex<Option<Resources>>,
  active: Mutex<Option<Arc<Signal>>>,
  priority: Mutex<Option<CleanupPriority>>,
  cleanup_queued: AtomicBool,
  alive: Arc<AtomicBool>,
}
impl Owner {
  fn request_close(self: &Arc<Self>) {
    // Serialize installing cleanup priority with worker-side final completion.
    let mut priority = self.priority.lock().unwrap();
    let previous = loop {
      let state = self.state.load(Ordering::Acquire);
      if state >= CLOSING {
        return;
      }
      if self
        .state
        .compare_exchange(state, CLOSING, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
      {
        break state;
      }
    };
    if previous == INITIAL {
      self.state.store(CLOSED, Ordering::Release);
      return;
    }
    *priority = Some(CleanupPriority::new());
    drop(priority);
    if let Some(signal) = self.active.lock().unwrap().as_ref() {
      signal.cancel();
    }
    if previous == IDLE {
      self.queue_close();
    }
  }
  fn finish_close(&self) {
    let mut priority = self.priority.lock().unwrap();
    drop(priority.take());
    self.state.store(CLOSED, Ordering::Release);
  }
  fn queue_close(self: &Arc<Self>) {
    let mut slot = self.resources.lock().unwrap();
    if self.cleanup_queued.load(Ordering::Acquire) {
      return;
    }
    if let Some(resources) = slot.take() {
      self.cleanup_queued.store(true, Ordering::Release);
      drop(slot);
      let owner = self.clone();
      let job = Box::new(move || {
        #[cfg(feature = "sdk-controls")]
        if let Some(gate) = super::controls::take_cleanup() {
          gate.checkpoint(3);
        }
        drop(resources);
        owner.finish_close();
      });
      if let Err(job) = scheduler::enqueue(job) {
        self.state.store(FAILED, Ordering::Release);
        FAULTS.fetch_add(1, Ordering::AcqRel);
        std::mem::forget(job);
      }
    } else {
      drop(slot);
      // An in-compute owner closes itself; None does not mean its work is done.
      let complete = self
        .active
        .lock()
        .unwrap()
        .as_ref()
        .is_none_or(|signal| signal.completed.load(Ordering::Acquire));
      if complete {
        self.finish_close();
      }
    }
  }
  fn restore(self: &Arc<Self>, resources: Resources, terminal: bool) {
    if terminal || self.state.load(Ordering::Acquire) >= CLOSING {
      drop(resources);
      self.finish_close();
    } else {
      *self.resources.lock().unwrap() = Some(resources);
    }
  }
}
impl Drop for Owner {
  fn drop(&mut self) {
    if let Some(resources) = self.resources.get_mut().unwrap().take() {
      let priority = self
        .priority
        .get_mut()
        .unwrap()
        .take()
        .unwrap_or_else(CleanupPriority::new);
      let job = Box::new(move || {
        drop(resources);
        drop(priority);
      });
      if let Err(job) = scheduler::enqueue(job) {
        FAULTS.fetch_add(1, Ordering::AcqRel);
        std::mem::forget(job);
      }
    }
  }
}
struct Operation {
  owner: Arc<Owner>,
  signal: Arc<Signal>,
  permit: Mutex<Option<Permit>>,
  creating: bool,
  submitted: AtomicBool,
  completed: AtomicBool,
  released: AtomicBool,
  caller: std::thread::ThreadId,
}
impl Operation {
  fn release(&self) -> Result<(), Box<Failure>> {
    if self.submitted.load(Ordering::Acquire) && !self.completed.load(Ordering::Acquire) {
      return Err(Failure::new(
        "INTERNAL_ERROR",
        "request is still running",
        "may-be-dirty",
      ));
    }
    if self.released.swap(true, Ordering::AcqRel) {
      return Ok(());
    }
    self.owner.active.lock().unwrap().take();
    if self.owner.state.load(Ordering::Acquire) == BUSY {
      let next = if self.owner.resources.lock().unwrap().is_some() {
        IDLE
      } else {
        INITIAL
      };
      let _ = self
        .owner
        .state
        .compare_exchange(BUSY, next, Ordering::AcqRel, Ordering::Acquire);
    }
    if let Some(waiter) = &self.signal.waiter {
      waiter.cancel();
    }
    drop(self.permit.lock().unwrap().take());
    if self.owner.state.load(Ordering::Acquire) == CLOSING {
      self.owner.queue_close();
    }
    Ok(())
  }
}
impl Drop for Operation {
  fn drop(&mut self) {
    let _ = self.release();
  }
}
#[napi]
pub struct NativeSession {
  owner: Arc<Owner>,
}
#[napi]
impl NativeSession {
  #[napi(constructor)]
  pub fn new(env: Env) -> napi::Result<Self> {
    let registry = registry(env)?;
    let owner = Arc::new(Owner {
      state: AtomicU8::new(INITIAL),
      resources: Mutex::new(None),
      active: Mutex::new(None),
      priority: Mutex::new(None),
      cleanup_queued: AtomicBool::new(false),
      alive: registry.alive.clone(),
    });
    let mut owners = registry.owners.lock().unwrap();
    owners.retain(|owner| {
      owner
        .upgrade()
        .is_some_and(|owner| owner.state.load(Ordering::Acquire) < CLOSED)
    });
    owners.push(Arc::downgrade(&owner));
    Ok(Self { owner })
  }
  #[napi]
  pub fn reserve(&self, creating: bool) -> napi::Result<NativeTicket> {
    let expected = if creating { INITIAL } else { IDLE };
    let state = self.owner.state.load(Ordering::Acquire);
    if !self.owner.alive.load(Ordering::Acquire) || state >= CLOSING {
      return Err(Failure::closed().napi());
    }
    if self
      .owner
      .state
      .compare_exchange(expected, BUSY, Ordering::AcqRel, Ordering::Acquire)
      .is_err()
    {
      return Err(Failure::busy("session").napi());
    }
    let (permit, waiter) = match scheduler::reserve() {
      Ok(Reservation::Ready(permit)) => (Some(permit), None),
      Ok(Reservation::Queued(waiter)) => (None, Some(waiter)),
      Err(error) => {
        let _ =
          self
            .owner
            .state
            .compare_exchange(BUSY, expected, Ordering::AcqRel, Ordering::Acquire);
        return Err(error.napi());
      }
    };
    let signal = Arc::new(Signal::new(waiter));
    *self.owner.active.lock().unwrap() = Some(signal.clone());
    Ok(NativeTicket {
      operation: Arc::new(Operation {
        owner: self.owner.clone(),
        signal,
        permit: Mutex::new(permit),
        creating,
        submitted: AtomicBool::new(false),
        completed: AtomicBool::new(false),
        released: AtomicBool::new(false),
        caller: std::thread::current().id(),
      }),
    })
  }
  #[napi]
  pub fn request_close(&self) {
    self.owner.request_close();
  }
  #[napi]
  pub fn close_status(&self) -> u32 {
    match self.owner.state.load(Ordering::Acquire) {
      CLOSED => 1,
      FAILED => 2,
      _ => 0,
    }
  }
}
#[napi]
pub struct NativeTicket {
  operation: Arc<Operation>,
}
#[napi]
impl NativeTicket {
  #[napi]
  pub fn cancel(&self) {
    self.operation.signal.cancel();
  }
  #[napi]
  pub fn release(&self) -> napi::Result<()> {
    self.operation.release().map_err(Failure::napi)
  }
  /// True when admission queued the request. The facade then waits once.
  #[napi]
  pub fn waiting(&self) -> bool {
    self.operation.signal.waiter.is_some()
  }
  /// Settles when the queued request is granted a task slot or leaves the queue.
  #[napi]
  pub fn admission<'env>(
    &self,
    env: &'env Env,
  ) -> napi::Result<napi::bindgen_prelude::Object<'env>> {
    let (deferred, promise) = env.create_deferred()?;
    match &self.operation.signal.waiter {
      Some(waiter) => waiter.wait(deferred),
      None => deferred.resolve(|_| Ok(())),
    }
    Ok(promise)
  }
  #[napi]
  pub fn execute(&self, input: NativeInput) -> napi::Result<AsyncTask<Work>> {
    if let Some(waiter) = &self.operation.signal.waiter
      && self.operation.permit.lock().unwrap().is_none()
    {
      match waiter.take() {
        Taken::Permit(permit) => *self.operation.permit.lock().unwrap() = Some(permit),
        Taken::Queued => {
          return Err(
            Failure::new(
              "INVALID_SESSION_OPERATION",
              "request is not admitted yet",
              "unchanged",
            )
            .napi(),
          );
        }
        Taken::Cancelled => {
          return Err(
            Failure::new(
              "CANCELLED",
              "request cancelled before admission",
              "unchanged",
            )
            .napi(),
          );
        }
      }
    }
    if self.operation.released.load(Ordering::Acquire)
      || self.operation.submitted.swap(true, Ordering::AcqRel)
    {
      return Err(
        Failure::new(
          "INVALID_SESSION_OPERATION",
          "request ticket already used",
          "unchanged",
        )
        .napi(),
      );
    }
    Ok(AsyncTask::new(Work {
      operation: self.operation.clone(),
      input: Some(input),
    }))
  }
}
pub struct Work {
  operation: Arc<Operation>,
  input: Option<NativeInput>,
}
impl Work {
  fn initialize(
    &self,
    mut input: NativeInput,
    off_thread: bool,
  ) -> Result<NativeOutput, Box<Failure>> {
    if input.kind != "init" {
      return Err(Failure::argument("kind", "initial request must initialize"));
    }
    let sources = input
      .sources
      .take()
      .ok_or_else(|| Failure::argument("sources", "missing sources"))?;
    let name = input
      .name
      .take()
      .filter(|s| !s.is_empty())
      .ok_or_else(|| Failure::argument("name", "missing project name"))?;
    if sources.len() > 10_000 {
      let mut f = Failure::new(
        "RESOURCE_LIMIT",
        "memory document slots exceed10000",
        "unchanged",
      );
      f.resource = Some("memory document slots".into());
      f.limit = Some(10_000.0);
      return Err(f);
    }
    let mut ledger = HashMap::new();
    let mut content = Vec::with_capacity(sources.len());
    for (slot, source) in sources.into_iter().enumerate() {
      if source.id.is_empty()
        || ledger
          .insert(
            source.id,
            Entry {
              slot: Some(slot),
              version: 0,
            },
          )
          .is_some()
      {
        return Err(Failure::argument("sources", "duplicate or empty source ID"));
      }
      content.push(source_for_core(source.text));
    }
    let settings = input
      .settings
      .take()
      .ok_or_else(|| Failure::argument("settings", "missing full settings"))?
      .core()
      .map_err(|e| Failure::core(e, true, "unchanged", None))?;
    let config = ConfigInMemory {
      projects: vec![ConfigInMemoryEntry { name, content }],
      variables: settings.variables,
      scrolls: settings.scrolls,
      custom_animations: settings.custom_animations,
      browserslist_content: settings.browserslist_content,
      names: settings.names,
      tokens: settings.tokens,
      css_tokens: settings.css_tokens,
    };
    let session = BuildSession::open_in_memory(config, SessionOptions::default())
      .map_err(|e| Failure::core(e, true, "unchanged", None))?;
    let mut resources = Resources {
      ledger,
      session,
      _count: ResourceCount::new(),
    };
    let report = resources
      .session
      .build(&self.operation.signal.core)
      .map_err(|e| {
        let source = resources.source_id(&e);
        Failure::core(e, true, "unchanged", source)
      })?;
    let result = NativeOutput::report(report, off_thread);
    self.operation.owner.restore(resources, false);
    Ok(result)
  }
  fn run(&mut self) -> Result<NativeOutput, Box<Failure>> {
    let op = &self.operation;
    #[cfg(feature = "sdk-controls")]
    super::controls::RUNS.fetch_add(1, Ordering::AcqRel);
    #[cfg(feature = "sdk-controls")]
    op.signal.checkpoint(0);
    if op.signal.aborted.load(Ordering::Acquire)
      || !op.owner.alive.load(Ordering::Acquire)
      || op.owner.state.load(Ordering::Acquire) >= CLOSING
    {
      return Err(Failure::new(
        "CANCELLED",
        "request cancelled before execution",
        "unchanged",
      ));
    }
    let off_thread = op.caller != std::thread::current().id();
    let input = self.input.take().expect("one execution per native task");
    if op.creating {
      return self.initialize(input, off_thread);
    }
    let mut resources = op.owner.resources.lock().unwrap().take().ok_or_else(|| {
      if !op.owner.alive.load(Ordering::Acquire) {
        Failure::new("CANCELLED", "environment is closing", "closed")
      } else {
        Failure::new("INTERNAL_ERROR", "missing session owner", "closed")
      }
    })?;
    let result = resources.apply(input, &op.signal, off_thread);
    #[cfg(feature = "sdk-controls")]
    op.signal.checkpoint(2);
    let terminal = result
      .as_ref()
      .err()
      .is_some_and(|error| error.input_state == "closed");
    op.owner.restore(resources, terminal);
    result
  }
}
impl Task for Work {
  type Output = NativeReply;
  type JsValue = NativeReply;
  fn compute(&mut self) -> napi::Result<NativeReply> {
    let outcome = catch_unwind(AssertUnwindSafe(|| self.run()));
    let reply = match outcome {
      Ok(Ok(output)) => NativeReply::ok(output),
      Ok(Err(error)) => NativeReply::err(error),
      Err(_) => {
        let resources = self
          .operation
          .owner
          .resources
          .lock()
          .unwrap_or_else(std::sync::PoisonError::into_inner)
          .take();
        drop(resources);
        self.operation.owner.finish_close();
        NativeReply::err(Failure::new(
          "INTERNAL_ERROR",
          "native operation panicked",
          "closed",
        ))
      }
    };
    self
      .operation
      .signal
      .completed
      .store(true, Ordering::Release);
    self.operation.completed.store(true, Ordering::Release);
    Ok(reply)
  }
  fn resolve(&mut self, _env: Env, output: NativeReply) -> napi::Result<NativeReply> {
    Ok(output)
  }
}
impl Drop for Work {
  fn drop(&mut self) {
    self
      .operation
      .signal
      .completed
      .store(true, Ordering::Release);
    self.operation.completed.store(true, Ordering::Release);
    let _ = self.operation.release();
  }
}
#[napi(object)]
pub struct NativeStats {
  pub resources: u32,
  pub tasks: u32,
  pub cleanups: u32,
  pub task_limit: u32,
  pub waiting: u32,
  pub faults: u32,
}
#[napi]
pub fn native_stats() -> NativeStats {
  let (tasks, cleanups, task_limit, waiting) = scheduler::counts();
  NativeStats {
    resources: RESOURCES.load(Ordering::Acquire) as u32,
    tasks,
    cleanups,
    task_limit,
    waiting,
    faults: FAULTS.load(Ordering::Acquire) as u32,
  }
}

/// Run the compiler on the calling thread to verify that the heartbeat test detects blocking.
#[cfg(feature = "sdk-controls")]
#[napi]
pub fn control_sync_compile(env: Env, input: NativeInput) -> napi::Result<NativeReply> {
  let session = NativeSession::new(env)?;
  let ticket = session.reserve(true)?;
  let mut work = Work {
    operation: ticket.operation.clone(),
    input: Some(input),
  };
  let reply = work.compute();
  ticket.release()?;
  let resources = session.owner.resources.lock().unwrap().take();
  drop(resources);
  session.owner.finish_close();
  reply
}

#[cfg(test)]
mod tests {
  use super::source_for_core;

  #[test]
  fn source_adoption_preserves_bytes_without_spare_capacity() {
    for original in ["", "w=2px", "é\0😀終"] {
      let mut input = String::with_capacity(original.len() + 1);
      input.push_str(original);
      let output = source_for_core(input);
      assert_eq!(output, original);
      assert_eq!(output.capacity(), output.len());
      let ptr = output.as_ptr();
      let output = source_for_core(output);
      assert_eq!(output.as_ptr(), ptr, "exact-capacity input must be moved");
    }
  }
}
