//! Explicit process-wide build slots; no-op paths never acquire one.
use super::{GrimoireCssError, cancellation::BuildCancellation};
use std::sync::{
    Condvar, LazyLock, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

/// The most build threads of the process. Each thread may hold one more project text than the
/// look-ahead, so the limit bounds peak memory on projects of large pages: with 8 threads a
/// project of forty 8 MiB pages peaked 32.6 MiB above 4 threads, with 7 threads 24.4 MiB. The
/// eighth thread made 5,000 small pages 2 % faster. Measured on macOS arm64 (8 performance and 4
/// efficiency cores).
const MAX_WORKERS: usize = 7;

struct Pool {
    used: Mutex<usize>,
    wake: Condvar,
    limit: usize,
}
static POOL: LazyLock<Pool> = LazyLock::new(|| Pool {
    used: Mutex::new(0),
    wake: Condvar::new(),
    limit: std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_WORKERS),
});
fn poisoned() -> GrimoireCssError {
    GrimoireCssError::RuntimeError("build worker budget is poisoned".into())
}

pub(crate) struct WorkerPermit {
    _private: (),
}
impl WorkerPermit {
    pub(crate) fn limit() -> usize {
        POOL.limit
    }
    pub(crate) fn acquire(cancel: Option<&BuildCancellation>) -> Result<Self, GrimoireCssError> {
        if let Some(cancel) = cancel {
            cancel.check()?;
        }
        let mut used = POOL.used.lock().map_err(|_| poisoned())?;
        while *used >= POOL.limit {
            if let Some(cancel) = cancel {
                cancel.check()?;
            }
            used = POOL
                .wake
                .wait_timeout(used, Duration::from_millis(5))
                .map_err(|_| poisoned())?
                .0;
        }
        if let Some(cancel) = cancel {
            cancel.check()?;
        }
        *used += 1;
        Ok(Self { _private: () })
    }
    pub(crate) fn try_acquire() -> Result<Option<Self>, GrimoireCssError> {
        let mut used = POOL.used.lock().map_err(|_| poisoned())?;
        if *used >= POOL.limit {
            return Ok(None);
        }
        *used += 1;
        Ok(Some(Self { _private: () }))
    }
}
impl Drop for WorkerPermit {
    fn drop(&mut self) {
        let mut used = POOL
            .used
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *used = used.checked_sub(1).expect("balanced worker permit");
        drop(used);
        POOL.wake.notify_one();
    }
}
/// One result per item, in item order. An item above the first failed item is `None`: no
/// thread takes it once a lower item has failed.
pub(crate) type OrderedResults<R> = Vec<Option<Result<R, GrimoireCssError>>>;

/// Runs `job` for each item on the calling thread and on up to `jobs - 1` extra threads, at most
/// `WorkerPermit::limit()` threads with the calling thread. Each extra thread holds a
/// `WorkerPermit` from `try_acquire` and releases it when the run ends. Returns `None` without
/// calling `job` when it would start no thread: one job, one item, or no free permit. The caller
/// then does the work on its own thread.
///
/// The first item is always taken. Before a thread takes any later item it evaluates `proceed`;
/// when that is false, the thread takes no further item. Every taken item runs unless a lower
/// item has failed, so the items that run are the first items of `items`, up to the first
/// failure. A thread may take one item after another thread's `job` made `proceed` false.
pub(crate) fn run_ordered<T: Sync, R: Send>(
    items: &[T],
    jobs: usize,
    proceed: impl Fn() -> bool + Sync,
    job: impl Fn(&T) -> Result<R, GrimoireCssError> + Sync,
) -> Result<Option<OrderedResults<R>>, GrimoireCssError> {
    let mut extra = Vec::new();
    for _ in 1..jobs.min(POOL.limit).min(items.len()) {
        match WorkerPermit::try_acquire()? {
            Some(permit) => extra.push(permit),
            None => break,
        }
    }
    if extra.is_empty() {
        return Ok(None);
    }
    #[cfg(test)]
    let observer = tests::OBSERVER.with(|observer| observer.borrow().clone());
    let next = AtomicUsize::new(0);
    // The lowest failed item. Items above it are not taken.
    let first_failure = AtomicUsize::new(usize::MAX);
    let work = || {
        let mut done = Vec::new();
        loop {
            // The test and the claim are one step, so a false test leaves no claimed item behind.
            let claimed = next.try_update(Ordering::AcqRel, Ordering::Acquire, |item| {
                (item < items.len() && (item == 0 || proceed())).then_some(item + 1)
            });
            let Ok(item) = claimed else {
                return done;
            };
            if item > first_failure.load(Ordering::Acquire) {
                return done;
            }
            #[cfg(test)]
            if let Some(observer) = &observer {
                observer.lock().unwrap().insert(std::thread::current().id());
            }
            let result = job(&items[item]);
            if result.is_err() {
                first_failure.fetch_min(item, Ordering::AcqRel);
            }
            done.push((item, result));
        }
    };
    let mut results: OrderedResults<R> = items.iter().map(|_| None).collect();
    std::thread::scope(|scope| {
        let work = &work;
        let workers: Vec<_> = extra
            .into_iter()
            .map(|permit| {
                scope.spawn(move || {
                    let _permit = permit;
                    work()
                })
            })
            .collect();
        let mut done = vec![work()];
        // Join every worker before reporting a panic, so `scope` does not panic itself.
        let joined: Vec<_> = workers.into_iter().map(|worker| worker.join()).collect();
        for worker in joined {
            done.push(worker.map_err(|_| {
                GrimoireCssError::RuntimeError("Build worker thread panicked".into())
            })?);
        }
        for (item, result) in done.into_iter().flatten() {
            results[item] = Some(result);
        }
        Ok::<_, GrimoireCssError>(())
    })?;
    Ok(Some(results))
}

#[cfg(test)]
pub(crate) static TEST_ALL_SLOTS: Mutex<()> = Mutex::new(());

/// Runs `work` and returns the threads that ran an item of a `run_ordered` that `work` started
/// on this thread with extra threads. Empty when no such run started a thread.
#[cfg(test)]
pub(crate) fn observe_threads<R>(
    work: impl FnOnce() -> R,
) -> (R, std::collections::HashSet<std::thread::ThreadId>) {
    let threads = std::sync::Arc::new(Mutex::new(std::collections::HashSet::new()));
    tests::OBSERVER.with(|observer| *observer.borrow_mut() = Some(threads.clone()));
    let result = work();
    tests::OBSERVER.with(|observer| *observer.borrow_mut() = None);
    let threads = std::mem::take(&mut *threads.lock().unwrap());
    (result, threads)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    type Observed = Arc<Mutex<std::collections::HashSet<std::thread::ThreadId>>>;

    thread_local! {
        /// Where `run_ordered` on this thread records the threads that run its items.
        pub(super) static OBSERVER: std::cell::RefCell<Option<Observed>> =
            const { std::cell::RefCell::new(None) };
    }
    #[test]
    fn cancelled_wait_finishes_while_all_worker_slots_remain_held() {
        let _serial = TEST_ALL_SLOTS.lock().unwrap();
        let held: Vec<_> = (0..WorkerPermit::limit())
            .map(|_| WorkerPermit::acquire(None).unwrap())
            .collect();
        let cancel = BuildCancellation::default();
        let child_cancel = cancel.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let child = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let result = WorkerPermit::acquire(Some(&child_cancel));
            done_tx
                .send(matches!(result, Err(GrimoireCssError::Cancelled)))
                .unwrap();
        });
        ready_rx.recv().unwrap();
        assert!(matches!(
            done_rx.recv_timeout(Duration::from_millis(10)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        cancel.cancel();
        let cancelled = done_rx.recv_timeout(Duration::from_secs(1));
        drop(held);
        child.join().unwrap();
        assert!(cancelled.unwrap());
    }

    /// Runs `run_ordered` until it starts threads; other tests may hold every permit for a while.
    fn run_in_parallel<R: Send>(
        items: &[usize],
        jobs: usize,
        proceed: impl Fn() -> bool + Sync,
        job: impl Fn(&usize) -> Result<R, GrimoireCssError> + Sync,
    ) -> OrderedResults<R> {
        for _ in 0..2000 {
            if let Some(results) = run_ordered(items, jobs, &proceed, &job).unwrap() {
                return results;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no free worker permit");
    }

    // Results come back by item, not by the thread or the moment that produced them; the first
    // failed item is the lowest one, and nothing below it is missing.
    #[test]
    fn ordered_results_follow_item_order_up_to_the_first_failure() {
        if WorkerPermit::limit() < 2 {
            return;
        }
        let items: Vec<usize> = (0..96).collect();
        let results = run_in_parallel(
            &items,
            WorkerPermit::limit(),
            || true,
            |&item| {
                // Later items finish first, so completion order differs from item order.
                std::thread::sleep(Duration::from_micros(((96 - item) % 7 * 150) as u64));
                if item == 41 || item == 77 {
                    Err(GrimoireCssError::InvalidInput(item.to_string()))
                } else {
                    Ok(item * 3)
                }
            },
        );
        assert_eq!(results.len(), items.len());
        for (item, result) in results.iter().enumerate().take(41) {
            assert!(
                matches!(result, Some(Ok(value)) if *value == item * 3),
                "{item}"
            );
        }
        assert!(
            matches!(&results[41], Some(Err(GrimoireCssError::InvalidInput(item))) if item == "41")
        );
        for (item, result) in results.iter().enumerate().skip(42) {
            assert!(
                matches!(result, None | Some(Ok(_)))
                    || matches!(result, Some(Err(GrimoireCssError::InvalidInput(text))) if text == "77" && item == 77),
                "{item}"
            );
            if let Some(Ok(value)) = result {
                assert_eq!(*value, item * 3);
            }
        }
        assert_eq!(
            run_ordered(&items, 1, || true, |_| Ok(()))
                .unwrap()
                .map(|_| ()),
            None
        );
        assert_eq!(
            run_ordered(&items[..1], 4, || true, |_| Ok(()))
                .unwrap()
                .map(|_| ()),
            None
        );
    }

    // The items that run are always the first items: a thread that finds the continuation test
    // false stops without leaving a gap. The first item runs even when the test is false from
    // the start, and a test that turns false lets each thread take at most one more item.
    #[test]
    fn ordered_run_takes_the_first_items_while_the_continuation_test_holds() {
        let limit = WorkerPermit::limit();
        if limit < 2 {
            return;
        }
        let items: Vec<usize> = (0..96).collect();
        let pause = |&item: &usize| {
            std::thread::sleep(Duration::from_micros((item % 5 * 100) as u64));
            Ok(item)
        };
        let taken = |results: &OrderedResults<usize>| {
            let count = results.iter().take_while(|result| result.is_some()).count();
            assert!(
                results[count..].iter().all(Option::is_none),
                "items after a gap ran: {:?}",
                results.iter().map(Option::is_some).collect::<Vec<_>>()
            );
            for (item, result) in results.iter().take(count).enumerate() {
                assert!(matches!(result, Some(Ok(value)) if *value == item));
            }
            count
        };
        for _ in 0..10 {
            assert_eq!(taken(&run_in_parallel(&items, limit, || false, pause)), 1);
            // False exactly once: the thread that sees it stops, the others take the rest.
            let tests = AtomicUsize::new(0);
            let results = run_in_parallel(
                &items,
                limit,
                || tests.fetch_add(1, Ordering::AcqRel) != 10,
                pause,
            );
            assert_eq!(taken(&results), items.len());
            // False once 20 items have finished.
            let finished = AtomicUsize::new(0);
            let results = run_in_parallel(
                &items,
                limit,
                || finished.load(Ordering::Acquire) < 20,
                |item| {
                    let value = pause(item);
                    finished.fetch_add(1, Ordering::AcqRel);
                    value
                },
            );
            let count = taken(&results);
            assert!((20..=20 + limit).contains(&count), "{count} items ran");
        }
    }

    // A run asked for more jobs than the pool holds still runs at most `limit()` threads at once,
    // and every permit returns to the pool when the run ends.
    #[test]
    fn ordered_run_stays_within_the_worker_budget_and_returns_its_permits() {
        let limit = WorkerPermit::limit();
        if limit < 2 {
            return;
        }
        let items: Vec<usize> = (0..64).collect();
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        for _ in 0..50 {
            run_in_parallel(
                &items,
                limit + 3,
                || true,
                |_| {
                    let now = active.fetch_add(1, Ordering::AcqRel) + 1;
                    peak.fetch_max(now, Ordering::AcqRel);
                    std::thread::sleep(Duration::from_millis(1));
                    active.fetch_sub(1, Ordering::AcqRel);
                    Ok(())
                },
            );
            if peak.load(Ordering::Acquire) >= 2 {
                break;
            }
        }
        let peak = peak.load(Ordering::Acquire);
        assert!(peak >= 2, "no run used several threads");
        assert!(peak <= limit, "{peak} threads, limit {limit}");
        let _serial = TEST_ALL_SLOTS.lock().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut held = Vec::new();
        while held.len() < limit && std::time::Instant::now() < deadline {
            match WorkerPermit::try_acquire().unwrap() {
                Some(permit) => held.push(permit),
                None => std::thread::yield_now(),
            }
        }
        assert_eq!(held.len(), limit);
    }

    #[test]
    fn actual_caller_threads_share_one_bounded_worker_budget() {
        let start = Arc::new(Barrier::new(17));
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..16 {
                let (start, active, peak) = (start.clone(), &active, &peak);
                scope.spawn(move || {
                    start.wait();
                    let _permit = WorkerPermit::acquire(None).unwrap();
                    let n = active.fetch_add(1, Ordering::AcqRel) + 1;
                    peak.fetch_max(n, Ordering::AcqRel);
                    std::thread::sleep(Duration::from_millis(10));
                    active.fetch_sub(1, Ordering::AcqRel);
                });
            }
            start.wait();
        });
        assert!(peak.load(Ordering::Acquire) > 0);
        assert!(peak.load(Ordering::Acquire) <= WorkerPermit::limit());
        assert_eq!(active.load(Ordering::Acquire), 0);
        let cancel = BuildCancellation::default();
        cancel.cancel();
        assert!(matches!(
            WorkerPermit::acquire(Some(&cancel)),
            Err(GrimoireCssError::Cancelled)
        ));
    }
}
