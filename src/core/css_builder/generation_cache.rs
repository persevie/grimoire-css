//! Optional generation reuse. Cache ownership never retains source/output leases.
use super::css_builder_base::DetachedRules;
use once_cell::sync::Lazy;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
// Rust 1.100.1 alloc/collections/btree/node.rs: B=6, CAPACITY=11.
// Charge one full internal node per entry (every nonempty node owns a key).
// Context also reserves one node per tree: deletion can retain an empty root.
// This includes unused slots and all edges, rather than just live key/value bytes.
const fn node_bytes<K, V>() -> usize {
    2 * size_of::<usize>() + 11 * (size_of::<K>() + size_of::<V>()) + 12 * size_of::<usize>()
}
const TREE_NODES_BYTES: usize =
    node_bytes::<Arc<str>, (u64, Arc<CachedRules>)>() + node_bytes::<u64, Arc<str>>();
const ENTRY_METADATA: usize = TREE_NODES_BYTES + size_of::<CachedRules>() + 4 * size_of::<usize>();

pub(super) struct CacheBudget {
    used: AtomicUsize,
    limit: usize,
}
impl CacheBudget {
    fn new(limit: usize) -> Self {
        Self {
            used: AtomicUsize::new(0),
            limit,
        }
    }
    fn reserve(self: &Arc<Self>, bytes: usize) -> Option<Lease> {
        self.used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes).filter(|&next| next <= self.limit)
            })
            .ok()?;
        Some(Lease {
            budget: self.clone(),
            bytes,
        })
    }
}
struct Lease {
    budget: Arc<CacheBudget>,
    bytes: usize,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.budget.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}
static PROCESS_CACHE_BUDGET: Lazy<Arc<CacheBudget>> =
    Lazy::new(|| Arc::new(CacheBudget::new(MAX_CACHE_BYTES)));
pub(crate) type SharedCache = Arc<Mutex<GenerationCache>>;

pub(super) struct CachedRules {
    pub rules: Option<DetachedRules>,
    pub expansion_cost: usize,
    _lease: Lease,
}
struct Context {
    generation: Arc<()>,
    optimizer: Box<str>,
    _lease: Lease,
}
pub(crate) struct GenerationCache {
    budget: Arc<CacheBudget>,
    context: Option<Context>,
    tokens: BTreeMap<Arc<str>, (u64, Arc<CachedRules>)>,
    ages: BTreeMap<u64, Arc<str>>,
    clock: u64,
}
impl GenerationCache {
    pub fn shared() -> SharedCache {
        Self::with_budget(PROCESS_CACHE_BUDGET.clone())
    }
    #[cfg(test)]
    pub(super) fn reduced(limit: usize) -> SharedCache {
        Self::with_budget(Arc::new(CacheBudget::new(limit)))
    }
    #[cfg(test)]
    pub(super) fn entries(&self) -> usize {
        self.tokens.len()
    }
    fn with_budget(budget: Arc<CacheBudget>) -> SharedCache {
        Arc::new(Mutex::new(Self {
            budget,
            context: None,
            tokens: BTreeMap::new(),
            ages: BTreeMap::new(),
            clock: 0,
        }))
    }
    fn reset(&mut self) {
        self.tokens = BTreeMap::new();
        self.ages = BTreeMap::new();
        self.context = None;
        self.clock = 0;
    }
    fn context(&mut self, generation: &Arc<()>, optimizer: Option<&str>) -> bool {
        let Some(optimizer) = optimizer else {
            self.reset();
            return false;
        };
        if self.context.as_ref().is_some_and(|c| {
            Arc::ptr_eq(&c.generation, generation) && c.optimizer.as_ref() == optimizer
        }) {
            return true;
        }
        self.reset();
        let Some(bytes) = optimizer.len().checked_add(
            size_of::<Self>()
                + size_of::<Mutex<Self>>()
                + 4 * size_of::<usize>()
                + TREE_NODES_BYTES,
        ) else {
            return false;
        };
        let Some(lease) = self.budget.reserve(bytes) else {
            return false;
        };
        self.context = Some(Context {
            generation: generation.clone(),
            optimizer: optimizer.into(),
            _lease: lease,
        });
        true
    }
    fn tick(&mut self) -> Option<u64> {
        self.clock = match self.clock.checked_add(1) {
            Some(next) => next,
            None => {
                self.reset();
                return None;
            }
        };
        Some(self.clock)
    }
    fn get(&mut self, token: &str) -> Option<Arc<CachedRules>> {
        let (old, record) = self.tokens.get(token).cloned()?;
        let age = self.tick()?;
        self.ages.remove(&old);
        // Reuse the admitted key allocation on touch.
        let key = self.tokens.get_key_value(token)?.0.clone();
        self.tokens.get_mut(token)?.0 = age;
        self.ages.insert(age, key);
        Some(record)
    }
    fn evict_oldest(&mut self) -> bool {
        let Some((_, key)) = self.ages.pop_first() else {
            return false;
        };
        self.tokens.remove(&key);
        true
    }
    fn insert(&mut self, token: &str, rules: Option<&super::PreparedRules>, expansion_cost: usize) {
        if self.tokens.contains_key(token) {
            return;
        }
        let Some(bytes) = token.len().checked_add(ENTRY_METADATA).and_then(|bytes| {
            bytes.checked_add(rules.map_or(0, super::PreparedRules::detached_bytes))
        }) else {
            return;
        };
        let lease = loop {
            if let Some(lease) = self.budget.reserve(bytes) {
                break lease;
            }
            if !self.evict_oldest() {
                return;
            }
        };
        let Some(age) = self.tick() else {
            return;
        };
        let key: Arc<str> = Arc::from(token);
        let record = Arc::new(CachedRules {
            rules: rules.map(super::PreparedRules::detach),
            expansion_cost,
            _lease: lease,
        });
        self.tokens.insert(key.clone(), (age, record));
        self.ages.insert(age, key);
    }
}

/// A fresh capability belongs to the builder's complete immutable config borrow.
/// It is never derived from selected fields, path, SourceId or a fast hash.
#[derive(Clone)]
pub(super) struct CacheScope {
    owner: Option<(SharedCache, Arc<()>)>,
}
impl CacheScope {
    pub fn new(owner: Option<SharedCache>) -> Self {
        Self {
            owner: owner.map(|cache| (cache, Arc::new(()))),
        }
    }
    pub fn enabled(&self) -> bool {
        self.owner.is_some()
    }
    fn with_context<T>(
        &self,
        optimizer: Option<&str>,
        f: impl FnOnce(&mut GenerationCache) -> T,
    ) -> Option<T> {
        let (owner, generation) = self.owner.as_ref()?;
        let mut cache = match owner.lock() {
            Ok(cache) => cache,
            Err(poison) => {
                let mut cache = poison.into_inner();
                cache.reset();
                owner.clear_poison();
                cache
            }
        };
        cache.context(generation, optimizer).then(|| f(&mut cache))
    }
    pub fn get(&self, optimizer: Option<&str>, token: &str) -> Option<Arc<CachedRules>> {
        self.with_context(optimizer, |cache| cache.get(token))
            .flatten()
    }
    pub fn insert(
        &self,
        optimizer: Option<&str>,
        token: &str,
        rules: Option<&super::PreparedRules>,
        cost: usize,
    ) {
        self.with_context(optimizer, |cache| cache.insert(token, rules, cost));
    }
}

pub(super) struct PreparedToken {
    pub token: String,
    pub span: (usize, usize),
    pub source: Option<Arc<crate::core::SourceFile>>,
    pub rules: Option<super::PreparedRules>,
    cost: usize,
    pending: bool,
}
pub(super) struct PreparedBatch {
    pub tokens: Vec<PreparedToken>,
    settings: Option<String>,
}
impl PreparedBatch {
    pub(super) fn expansion_cost(&self) -> usize {
        self.tokens.iter().map(|token| token.cost).sum()
    }

    pub fn retain(&self, builder: &super::CssBuilder<'_>, scope: &CacheScope) {
        // A mutable/custom optimizer cannot publish under a stale settings claim.
        if builder.optimizer_settings_identity() != self.settings {
            return;
        }
        for token in &self.tokens {
            if token.pending {
                scope.insert(
                    self.settings.as_deref(),
                    &token.token,
                    token.rules.as_ref(),
                    token.cost,
                );
            }
        }
    }
}
impl super::CssBuilder<'_> {
    pub(super) fn prepare_cached_classes(
        &self,
        scope: &CacheScope,
        classes: Vec<(String, (usize, usize))>,
        shared: &std::collections::HashSet<String>,
        scrolls: &Option<std::collections::HashMap<String, crate::core::ScrollDefinition>>,
        source: Option<Arc<crate::core::SourceFile>>,
        validate: bool,
    ) -> Result<PreparedBatch, crate::core::GrimoireCssError> {
        let settings = self.optimizer_settings_identity();
        let mut tokens = Vec::with_capacity(classes.len());
        let mut misses = Vec::new();
        let mut positions = Vec::new();
        let flush = |tokens: &mut Vec<PreparedToken>,
                     misses: &mut Vec<(String, (usize, usize))>,
                     positions: &mut Vec<usize>|
         -> Result<(), crate::core::GrimoireCssError> {
            if misses.is_empty() {
                return Ok(());
            }
            let (spells, costs) =
                self.expand_with_costs(std::mem::take(misses), shared, scrolls, source.clone())?;
            let rules = if validate {
                self.prepare_rules(&spells)?
            } else {
                self.prepare_unvalidated(&spells)?
            };
            let mut positions = std::mem::take(positions).into_iter();
            for ((spell, rules), cost) in spells.into_iter().zip(rules).zip(costs) {
                let position = positions
                    .find(|&position| tokens[position].token == spell.raw_spell)
                    .ok_or_else(|| {
                        crate::core::GrimoireCssError::RuntimeError(
                            "Generated spell changed its raw token".into(),
                        )
                    })?;
                tokens[position].rules = Some(rules);
                tokens[position].cost = cost;
            }
            Ok(())
        };
        for (token, span) in classes {
            let hit = scope.get(settings.as_deref(), &token);
            let (rules, cost, pending) = if let Some(hit) = hit {
                // Preserve first-error and admission order in mixed hit/miss batches.
                flush(&mut tokens, &mut misses, &mut positions)?;
                self.charge_cached(hit.expansion_cost, span, &source)?;
                let rules = hit
                    .rules
                    .as_ref()
                    .map(DetachedRules::prepare)
                    .transpose()
                    .map_err(|error| match &source {
                        Some(source) => error.with_source(source.clone()),
                        None => error,
                    })?;
                (rules, hit.expansion_cost, false)
            } else {
                positions.push(tokens.len());
                misses.push((token.clone(), span));
                (None, 0, true)
            };
            tokens.push(PreparedToken {
                token,
                span,
                source: source.clone(),
                rules,
                cost,
                pending,
            });
        }
        flush(&mut tokens, &mut misses, &mut positions)?;
        let batch = PreparedBatch { tokens, settings };
        if validate {
            batch.retain(self, scope);
        }
        Ok(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context_charge() -> usize {
        TREE_NODES_BYTES
            + 1
            + size_of::<GenerationCache>()
            + size_of::<Mutex<GenerationCache>>()
            + 4 * size_of::<usize>()
    }
    fn scope(limit: usize) -> (Arc<CacheBudget>, SharedCache, CacheScope) {
        let budget = Arc::new(CacheBudget::new(limit));
        let cache = GenerationCache::with_budget(budget.clone());
        let scope = CacheScope::new(Some(cache.clone()));
        (budget, cache, scope)
    }
    #[test]
    fn lru_touch_evicts_oldest_and_live_owner_keeps_process_charge_after_reset() {
        let unit = ENTRY_METADATA + 1;
        let (budget, cache, scope) = scope(context_charge() + 2 * unit);
        scope.insert(Some("s"), "a", None, 1);
        scope.insert(Some("s"), "b", None, 2);
        let retained = scope.get(Some("s"), "a").unwrap();
        scope.insert(Some("s"), "c", None, 3);
        assert!(scope.get(Some("s"), "b").is_none());
        assert!(scope.get(Some("s"), "a").is_some());
        assert_eq!(scope.get(Some("s"), "c").unwrap().expansion_cost, 3);
        cache.lock().unwrap().reset();
        assert_eq!(budget.used.load(Ordering::Acquire), unit);
        drop(retained);
        assert_eq!(budget.used.load(Ordering::Acquire), 0);
    }
    #[test]
    fn exact_admission_plus_one_oversize_and_pinned_entries_use_miss() {
        let unit = ENTRY_METADATA + 1;
        let (budget, cache, scope) = scope(context_charge() + unit);
        scope.insert(Some("s"), "a", None, 1);
        let owner = scope.get(Some("s"), "a").unwrap();
        assert_eq!(budget.used.load(Ordering::Acquire), budget.limit);
        scope.insert(Some("s"), "b", None, 1);
        assert!(scope.get(Some("s"), "b").is_none());
        assert_eq!(budget.used.load(Ordering::Acquire), budget.limit);
        drop(owner);
        scope.insert(Some("s"), "aa", None, 1);
        assert!(scope.get(Some("s"), "aa").is_none());
        assert!(cache.lock().unwrap().tokens.is_empty());
        scope.insert(Some("s"), "b", None, 1);
        assert!(scope.get(Some("s"), "b").is_some());
    }
    #[test]
    fn complete_generation_settings_unknown_identity_clock_and_poison_reset() {
        let (_, cache, scope) = scope(100_000);
        scope.insert(Some("s"), "a", None, 1);
        assert!(scope.get(Some("s"), "a").is_some());
        assert!(scope.get(Some("t"), "a").is_none());
        scope.insert(Some("t"), "a", None, 1);
        assert!(scope.get(None, "a").is_none());
        scope.insert(None, "a", None, 1);
        assert!(scope.get(Some("t"), "a").is_none());
        scope.insert(Some("t"), "a", None, 1);
        let changed = CacheScope::new(Some(cache.clone()));
        assert!(changed.get(Some("t"), "a").is_none());
        changed.insert(Some("t"), "a", None, 1);
        cache.lock().unwrap().clock = u64::MAX;
        assert!(changed.get(Some("t"), "a").is_none());
        changed.insert(Some("t"), "a", None, 1);
        let poisoned = cache.clone();
        assert!(
            std::thread::spawn(move || {
                let _guard = poisoned.lock().unwrap();
                panic!("test cache poison");
            })
            .join()
            .is_err()
        );
        assert!(changed.get(Some("t"), "a").is_none());
        assert!(!cache.is_poisoned());
    }
    #[test]
    fn concurrent_cache_instances_share_quota_until_the_last_record_owner() {
        let unit = ENTRY_METADATA + 1;
        let budget = Arc::new(CacheBudget::new(2 * context_charge() + unit));
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let budget = budget.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let cache = GenerationCache::with_budget(budget);
                    let scope = CacheScope::new(Some(cache));
                    // Both contexts are admitted before competing for the final entry.
                    assert!(scope.with_context(Some("s"), |_| ()).is_some());
                    barrier.wait();
                    scope.insert(Some("s"), "a", None, 1);
                    let owner = scope.get(Some("s"), "a");
                    barrier.wait();
                    owner
                })
            })
            .collect();
        barrier.wait();
        barrier.wait();
        let owners: Vec<_> = threads
            .into_iter()
            .filter_map(|thread| thread.join().unwrap())
            .collect();
        assert_eq!(owners.len(), 1);
        assert_eq!(budget.used.load(Ordering::Acquire), unit);
        drop(owners);
        assert_eq!(budget.used.load(Ordering::Acquire), 0);
    }
}
