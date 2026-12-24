use super::{TransferJob, TransferLocation, TransferStatus};
use dockdrive_providers::Checksum;
use std::{
    collections::HashMap,
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

#[derive(Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        if !self.cancelled.swap(true, Ordering::SeqCst) {
            self.notify.notify_waiters();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub async fn cancelled(&self) {
        loop {
            if self.is_cancelled() {
                return;
            }
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

#[derive(Clone, Default)]
pub struct PauseToken {
    paused: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl PauseToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        if self.paused.swap(false, Ordering::SeqCst) {
            self.notify.notify_waiters();
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub async fn paused(&self) {
        loop {
            if !self.is_paused() {
                return;
            }
            let notified = self.notify.notified();
            if !self.is_paused() {
                return;
            }
            notified.await;
        }
    }
}

async fn wait_while_paused(paused: &PauseToken, cancel: &CancelToken) {
    loop {
        if !paused.is_paused() {
            return;
        }
        tokio::select! {
            _ = paused.paused() => {}
            _ = cancel.cancelled() => return,
        }
    }
}

pub trait Jitter: Send {
    fn fraction(&mut self) -> f64;
}

pub struct RandomJitter;

impl Jitter for RandomJitter {
    fn fraction(&mut self) -> f64 {
        let mut bytes = [0_u8; 8];
        if getrandom::fill(&mut bytes).is_err() {
            return 0.5;
        }
        let value = u64::from_le_bytes(bytes);
        value as f64 / (u64::MAX as f64 + 1.0)
    }
}

pub struct FixedJitter(pub f64);

impl Jitter for FixedJitter {
    fn fraction(&mut self) -> f64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl RetryPolicy {
    pub fn new(max_attempts: u32, base_delay: Duration, max_delay: Duration) -> Option<Self> {
        if max_attempts == 0 || max_delay < base_delay {
            return None;
        }
        Some(Self {
            max_attempts,
            base_delay,
            max_delay,
        })
    }

    pub fn delay(&self, failed_attempt: u32, jitter: &mut dyn Jitter) -> Duration {
        let exponent = failed_attempt.saturating_sub(1).min(30);
        let multiplier = 2_f64.powi(exponent as i32);
        let capped = (self.base_delay.as_secs_f64() * multiplier).min(self.max_delay.as_secs_f64());
        let fraction = jitter.fraction().clamp(0.0, 1.0);
        Duration::from_secs_f64(capped * fraction)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConcurrencyLimits {
    pub global: usize,
    pub per_provider: usize,
}

impl ConcurrencyLimits {
    pub fn new(global: usize, per_provider: usize) -> Option<Self> {
        if global == 0 || per_provider == 0 {
            return None;
        }
        Some(Self {
            global,
            per_provider,
        })
    }
}

pub struct ConcurrencyGate {
    global: Arc<Semaphore>,
    per_provider: usize,
    providers: Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl ConcurrencyGate {
    pub fn new(limits: ConcurrencyLimits) -> Self {
        Self {
            global: Arc::new(Semaphore::new(limits.global)),
            per_provider: limits.per_provider,
            providers: Mutex::new(HashMap::new()),
        }
    }

    pub async fn acquire(
        &self,
        provider: &str,
        cancel: &CancelToken,
    ) -> Result<ConcurrencyPermit, JobFailure> {
        let provider_semaphore = {
            let mut providers = self
                .providers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            Arc::clone(
                providers
                    .entry(provider.to_owned())
                    .or_insert_with(|| Arc::new(Semaphore::new(self.per_provider))),
            )
        };
        let provider_permit = tokio::select! {
            permit = provider_semaphore.acquire_owned() => permit.map_err(|_| JobFailure::Retryable("concurrency gate closed".to_owned()))?,
            _ = cancel.cancelled() => return Err(JobFailure::Cancelled),
        };
        let global_permit = tokio::select! {
            permit = Arc::clone(&self.global).acquire_owned() => permit.map_err(|_| JobFailure::Retryable("global concurrency gate closed".to_owned()))?,
            _ = cancel.cancelled() => return Err(JobFailure::Cancelled),
        };
        Ok(ConcurrencyPermit {
            _global: global_permit,
            _provider: provider_permit,
        })
    }
}

pub struct ConcurrencyPermit {
    _global: OwnedSemaphorePermit,
    _provider: OwnedSemaphorePermit,
}

pub trait TransferJobStore: Send + Sync {
    fn save(&self, job: &TransferJob) -> Result<(), String>;
}

pub trait TransferJobObserver: Send + Sync {
    fn on_job(&self, job: &TransferJob);
}

pub struct NoopJobStore;

impl TransferJobStore for NoopJobStore {
    fn save(&self, _job: &TransferJob) -> Result<(), String> {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobFailure {
    Cancelled,
    Retryable(String),
    Permanent(String),
}

#[derive(Debug, thiserror::Error)]
pub enum SchedulerError {
    #[error("invalid transfer state transition: {0}")]
    State(#[from] super::TransferStateError),
    #[error("transfer job is already active")]
    AlreadyActive,
    #[error("transfer state persistence failed: {0}")]
    Persist(String),
}

#[derive(Clone)]
pub struct JobControl {
    cancel: CancelToken,
    paused: PauseToken,
    job: Arc<Mutex<TransferJob>>,
    store: Arc<dyn TransferJobStore>,
    observer: Option<Arc<dyn TransferJobObserver>>,
    last_persist: Arc<Mutex<Instant>>,
    persistence_error: Arc<Mutex<Option<String>>>,
}

impl JobControl {
    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub async fn wait_if_paused(&self) {
        loop {
            if !self.paused.is_paused() {
                return;
            }
            tokio::select! {
                _ = self.paused.paused() => {}
                _ = self.cancel.cancelled() => return,
            }
        }
    }

    pub fn report_progress(&self, transferred: u64, total: Option<u64>) {
        let (snapshot, should_persist) = {
            let mut job = self
                .job
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            job.apply_progress(transferred, total);
            let now = Instant::now();
            let mut last = self
                .last_persist
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let final_progress = total.is_some_and(|total| transferred >= total);
            let should_persist =
                final_progress || now.duration_since(*last) >= Duration::from_millis(200);
            if should_persist {
                *last = now;
            }
            (job.clone(), should_persist)
        };
        if should_persist {
            if let Err(error) = self.store.save(&snapshot) {
                self.record_persistence_error(error);
            }
        }
        if let Some(observer) = &self.observer {
            observer.on_job(&snapshot);
        }
    }

    pub fn set_checkpoint(
        &self,
        partial_path: Option<std::path::PathBuf>,
        session_key: Option<String>,
    ) {
        let snapshot = {
            let mut job = self
                .job
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            job.checkpoint.partial_path = partial_path;
            job.checkpoint.session_key = session_key;
            job.clone()
        };
        if let Err(error) = self.store.save(&snapshot) {
            self.record_persistence_error(error);
        }
        if let Some(observer) = &self.observer {
            observer.on_job(&snapshot);
        }
    }

    pub fn set_checksum(&self, checksum: Option<Checksum>) {
        let snapshot = {
            let mut job = self
                .job
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            job.checksum = checksum;
            job.clone()
        };
        if let Err(error) = self.store.save(&snapshot) {
            self.record_persistence_error(error);
        }
        if let Some(observer) = &self.observer {
            observer.on_job(&snapshot);
        }
    }

    pub fn set_destination(&self, destination: TransferLocation) {
        let snapshot = {
            let mut job = self
                .job
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            job.destination = destination;
            job.clone()
        };
        if let Err(error) = self.store.save(&snapshot) {
            self.record_persistence_error(error);
        }
        if let Some(observer) = &self.observer {
            observer.on_job(&snapshot);
        }
    }

    fn record_persistence_error(&self, error: String) {
        let mut persistence_error = self
            .persistence_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if persistence_error.is_none() {
            *persistence_error = Some(error);
        }
    }

    fn take_persistence_error(&self) -> Option<String> {
        self.persistence_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }
}

pub struct TransferScheduler {
    policy: RetryPolicy,
    gate: ConcurrencyGate,
    jitter: Mutex<Box<dyn Jitter>>,
    observer: Option<Arc<dyn TransferJobObserver>>,
}

impl TransferScheduler {
    pub fn new(policy: RetryPolicy, limits: ConcurrencyLimits) -> Self {
        Self {
            policy,
            gate: ConcurrencyGate::new(limits),
            jitter: Mutex::new(Box::new(RandomJitter)),
            observer: None,
        }
    }

    pub fn with_jitter(mut self, jitter: Box<dyn Jitter>) -> Self {
        self.jitter = Mutex::new(jitter);
        self
    }

    pub fn with_observer(mut self, observer: Arc<dyn TransferJobObserver>) -> Self {
        self.observer = Some(observer);
        self
    }

    fn save(
        &self,
        store: &Arc<dyn TransferJobStore>,
        job: &TransferJob,
    ) -> Result<(), SchedulerError> {
        store.save(job).map_err(SchedulerError::Persist)?;
        if let Some(observer) = &self.observer {
            observer.on_job(job);
        }
        Ok(())
    }

    pub async fn run<F, Fut>(
        &self,
        job: TransferJob,
        cancel: CancelToken,
        store: Arc<dyn TransferJobStore>,
        execute: F,
    ) -> Result<TransferJob, SchedulerError>
    where
        F: Fn(TransferJob, JobControl) -> Fut,
        Fut: Future<Output = Result<(), JobFailure>>,
    {
        self.run_with_pause(job, cancel, PauseToken::new(), store, execute)
            .await
    }

    pub async fn run_with_pause<F, Fut>(
        &self,
        job: TransferJob,
        cancel: CancelToken,
        paused: PauseToken,
        store: Arc<dyn TransferJobStore>,
        execute: F,
    ) -> Result<TransferJob, SchedulerError>
    where
        F: Fn(TransferJob, JobControl) -> Fut,
        Fut: Future<Output = Result<(), JobFailure>>,
    {
        let shared = Arc::new(Mutex::new(job));
        let pending_retry = {
            let current = lock_job(&shared);
            if current.status == TransferStatus::Completed {
                return Ok(current.clone());
            }
            if matches!(
                current.status,
                TransferStatus::Running | TransferStatus::Paused
            ) {
                return Err(SchedulerError::AlreadyActive);
            }
            if current.status == TransferStatus::Failed {
                current.next_attempt_at
            } else {
                None
            }
        };
        if let Some(retry_at) = pending_retry {
            let now = now_millis();
            if retry_at > now {
                let wait = Duration::from_millis((retry_at - now) as u64);
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = cancel.cancelled() => {
                        return self.finish_cancelled(&shared, &store).await;
                    }
                }
            }
        }
        {
            let mut current = lock_job(&shared);
            if current.status != TransferStatus::Queued {
                current.retry_ready()?;
            }
            current.next_attempt_at = None;
            let snapshot = current.clone();
            drop(current);
            self.save(&store, &snapshot)?;
        }

        loop {
            wait_while_paused(&paused, &cancel).await;
            if cancel.is_cancelled() {
                return self.finish_cancelled(&shared, &store).await;
            }
            let provider = {
                let current = lock_job(&shared);
                if current.status != TransferStatus::Queued {
                    return Err(SchedulerError::State(super::TransferStateError {
                        from: current.status,
                        to: TransferStatus::Running,
                    }));
                }
                provider_key(&current).to_owned()
            };
            let permit = match self.gate.acquire(&provider, &cancel).await {
                Ok(permit) => permit,
                Err(JobFailure::Cancelled) => {
                    return self.finish_cancelled(&shared, &store).await;
                }
                Err(JobFailure::Retryable(message)) | Err(JobFailure::Permanent(message)) => {
                    return self.finish_failed(&shared, &store, message).await;
                }
            };

            let snapshot = {
                let mut current = lock_job(&shared);
                current.attempts = current.attempts.saturating_add(1);
                current.status = current.status.transition(TransferStatus::Running)?;
                current.error = None;
                current.next_attempt_at = None;
                current.clone()
            };
            self.save(&store, &snapshot)?;
            let control = JobControl {
                cancel: cancel.clone(),
                paused: paused.clone(),
                job: Arc::clone(&shared),
                store: Arc::clone(&store),
                observer: self.observer.clone(),
                last_persist: Arc::new(Mutex::new(Instant::now())),
                persistence_error: Arc::new(Mutex::new(None)),
            };
            let result = execute(snapshot, control.clone()).await;
            drop(permit);
            if let Some(error) = control.take_persistence_error() {
                return Err(SchedulerError::Persist(error));
            }

            match result {
                Ok(()) => {
                    let completed = {
                        let mut current = lock_job(&shared);
                        current.status = current.status.transition(TransferStatus::Completed)?;
                        current.error = None;
                        current.next_attempt_at = None;
                        if let Some(total) = current.total {
                            current.transferred = total;
                        }
                        current.clone()
                    };
                    self.save(&store, &completed)?;
                    return Ok(completed);
                }
                Err(JobFailure::Cancelled) => {
                    return self.finish_cancelled(&shared, &store).await;
                }
                Err(JobFailure::Permanent(message)) => {
                    return self.finish_failed(&shared, &store, message).await;
                }
                Err(JobFailure::Retryable(message)) => {
                    let attempts = {
                        let current = lock_job(&shared);
                        current.attempts
                    };
                    let retryable = attempts < self.policy.max_attempts;
                    let delay = if retryable {
                        let mut jitter = self
                            .jitter
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        self.policy.delay(attempts, jitter.as_mut())
                    } else {
                        Duration::ZERO
                    };
                    let failed = {
                        let mut current = lock_job(&shared);
                        current.status = current.status.transition(TransferStatus::Failed)?;
                        current.error = Some(message.clone());
                        current.next_attempt_at = retryable.then(|| {
                            now_millis()
                                .saturating_add(delay.as_millis().min(i64::MAX as u128) as i64)
                        });
                        current.clone()
                    };
                    self.save(&store, &failed)?;
                    if !retryable {
                        return Ok(failed);
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        _ = cancel.cancelled() => {
                            return self.finish_cancelled(&shared, &store).await;
                        }
                    }
                    let queued = {
                        let mut current = lock_job(&shared);
                        current.status = current.status.transition(TransferStatus::Queued)?;
                        current.error = None;
                        current.next_attempt_at = None;
                        current.clone()
                    };
                    self.save(&store, &queued)?;
                }
            }
        }
    }

    async fn finish_cancelled(
        &self,
        shared: &Arc<Mutex<TransferJob>>,
        store: &Arc<dyn TransferJobStore>,
    ) -> Result<TransferJob, SchedulerError> {
        let cancelled = {
            let mut current = lock_job(shared);
            if current.status.can_transition_to(TransferStatus::Cancelled) {
                current.status = current.status.transition(TransferStatus::Cancelled)?;
            } else if current.status != TransferStatus::Cancelled {
                return Ok(current.clone());
            }
            current.error = Some("Transfer cancelled".to_owned());
            current.next_attempt_at = None;
            current.clone()
        };
        self.save(store, &cancelled)?;
        Ok(cancelled)
    }

    async fn finish_failed(
        &self,
        shared: &Arc<Mutex<TransferJob>>,
        store: &Arc<dyn TransferJobStore>,
        message: String,
    ) -> Result<TransferJob, SchedulerError> {
        let failed = {
            let mut current = lock_job(shared);
            if current.status == TransferStatus::Queued {
                current.status = current.status.transition(TransferStatus::Running)?;
            }
            if current.status.can_transition_to(TransferStatus::Failed) {
                current.status = current.status.transition(TransferStatus::Failed)?;
            }
            current.error = Some(message);
            current.next_attempt_at = None;
            current.clone()
        };
        self.save(store, &failed)?;
        Ok(failed)
    }
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn lock_job(shared: &Arc<Mutex<TransferJob>>) -> std::sync::MutexGuard<'_, TransferJob> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn provider_key(job: &TransferJob) -> &str {
    match &job.destination {
        TransferLocation::Provider { provider, .. } => provider,
        _ => match &job.source {
            TransferLocation::Provider { provider, .. } => provider,
            _ => "local",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CancelToken, ConcurrencyLimits, FixedJitter, JobFailure, PauseToken, RetryPolicy,
        SchedulerError, TransferJobStore, TransferScheduler,
    };
    use crate::transfer::{TransferJob, TransferLocation, TransferOperation, TransferStatus};
    use dockdrive_providers::RemotePath;
    use std::{
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc, Mutex,
        },
        time::Duration,
    };

    struct MemoryStore {
        saved: Mutex<Vec<TransferJob>>,
    }

    impl MemoryStore {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                saved: Mutex::new(Vec::new()),
            })
        }

        fn last(&self) -> TransferJob {
            self.saved
                .lock()
                .unwrap()
                .last()
                .cloned()
                .expect("saved job")
        }
    }

    impl TransferJobStore for MemoryStore {
        fn save(&self, job: &TransferJob) -> Result<(), String> {
            self.saved.lock().unwrap().push(job.clone());
            Ok(())
        }
    }

    fn job(id: &str, provider: &str) -> TransferJob {
        TransferJob::new(
            id,
            format!("{id}.bin"),
            TransferOperation::Copy,
            TransferLocation::Provider {
                provider: provider.to_owned(),
                account_id: "account-1".to_owned(),
                path: RemotePath::parse("from.bin").unwrap(),
            },
            TransferLocation::Provider {
                provider: provider.to_owned(),
                account_id: "account-1".to_owned(),
                path: RemotePath::parse("to.bin").unwrap(),
            },
        )
        .unwrap()
    }

    fn scheduler(max_attempts: u32, global: usize, per_provider: usize) -> TransferScheduler {
        TransferScheduler::new(
            RetryPolicy::new(
                max_attempts,
                Duration::from_millis(1),
                Duration::from_millis(4),
            )
            .unwrap(),
            ConcurrencyLimits::new(global, per_provider).unwrap(),
        )
        .with_jitter(Box::new(FixedJitter(1.0)))
    }

    #[test]
    fn retry_policy_applies_exponential_backoff_cap_and_jitter() {
        let policy =
            RetryPolicy::new(5, Duration::from_millis(100), Duration::from_millis(350)).unwrap();
        let mut jitter = FixedJitter(1.0);
        assert_eq!(policy.delay(1, &mut jitter), Duration::from_millis(100));
        assert_eq!(policy.delay(2, &mut jitter), Duration::from_millis(200));
        assert_eq!(policy.delay(3, &mut jitter), Duration::from_millis(350));
        assert_eq!(policy.delay(10, &mut jitter), Duration::from_millis(350));
        let mut half = FixedJitter(0.5);
        assert_eq!(policy.delay(2, &mut half), Duration::from_millis(100));
        let mut zero = FixedJitter(0.0);
        assert_eq!(policy.delay(1, &mut zero), Duration::ZERO);
        assert!(RetryPolicy::new(0, Duration::from_millis(1), Duration::from_millis(1)).is_none());
        assert!(RetryPolicy::new(1, Duration::from_millis(2), Duration::from_millis(1)).is_none());
    }

    #[tokio::test]
    async fn scheduler_retries_until_success_and_persists_attempts() {
        let store = MemoryStore::new();
        let attempts = Arc::new(AtomicUsize::new(0));
        let execute_attempts = Arc::clone(&attempts);
        let result = scheduler(3, 2, 1)
            .run(
                job("retry-1", "local"),
                CancelToken::new(),
                store.clone(),
                move |_job, _control| {
                    let attempts = Arc::clone(&execute_attempts);
                    async move {
                        let attempt = attempts.fetch_add(1, Ordering::SeqCst) + 1;
                        if attempt < 3 {
                            Err(JobFailure::Retryable(format!("transient {attempt}")))
                        } else {
                            Ok(())
                        }
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
        assert_eq!(result.status, TransferStatus::Completed);
        assert_eq!(result.attempts, 3);
        assert!(result.error.is_none());
        assert_eq!(store.last().status, TransferStatus::Completed);
        assert!(store
            .saved
            .lock()
            .unwrap()
            .iter()
            .any(|job| job.status == TransferStatus::Failed));
    }

    #[tokio::test]
    async fn persisted_next_attempt_is_respected_after_restart() {
        let store = MemoryStore::new();
        let mut job = job("persisted-backoff", "local");
        job.transition(TransferStatus::Running).unwrap();
        job.transition(TransferStatus::Failed).unwrap();
        job.error = Some("transient".to_owned());
        let retry_at = super::now_millis() + 30;
        job.next_attempt_at = Some(retry_at);
        store.save(&job).unwrap();
        let started = Arc::new(Mutex::new(None::<i64>));
        let execute_started = Arc::clone(&started);
        let result = scheduler(3, 1, 1)
            .run(
                job,
                CancelToken::new(),
                store.clone(),
                move |_job, _control| {
                    let started = Arc::clone(&execute_started);
                    async move {
                        *started.lock().unwrap() = Some(super::now_millis());
                        Ok(())
                    }
                },
            )
            .await
            .unwrap();
        assert!(started.lock().unwrap().unwrap_or(0) >= retry_at);
        assert_eq!(result.status, TransferStatus::Completed);
        assert!(result.next_attempt_at.is_none());
        assert!(
            store
                .saved
                .lock()
                .unwrap()
                .iter()
                .any(|saved| saved.status == TransferStatus::Failed
                    && saved.next_attempt_at.is_some())
        );
    }

    #[tokio::test]
    async fn scheduler_stops_on_permanent_failure_and_exhausted_retries() {
        let store = MemoryStore::new();
        let result = scheduler(3, 1, 1)
            .run(
                job("permanent", "local"),
                CancelToken::new(),
                store.clone(),
                |_job, _control| async { Err(JobFailure::Permanent("bad path".to_owned())) },
            )
            .await
            .unwrap();
        assert_eq!(result.status, TransferStatus::Failed);
        assert_eq!(result.attempts, 1);
        assert_eq!(result.error.as_deref(), Some("bad path"));

        let store = MemoryStore::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let execute_calls = Arc::clone(&calls);
        let result = scheduler(2, 1, 1)
            .run(
                job("exhausted", "local"),
                CancelToken::new(),
                store.clone(),
                move |_job, _control| {
                    let calls = Arc::clone(&execute_calls);
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Err(JobFailure::Retryable("still failing".to_owned()))
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(result.status, TransferStatus::Failed);
        assert_eq!(result.attempts, 2);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn cancellation_interrupts_execution_and_backoff() {
        let store = MemoryStore::new();
        let cancel = CancelToken::new();
        let cancel_for_execute = cancel.clone();
        let result = scheduler(5, 1, 1)
            .run(
                job("cancel-exec", "local"),
                cancel,
                store.clone(),
                move |_job, _control| {
                    let cancel = cancel_for_execute.clone();
                    async move {
                        cancel.cancel();
                        Err(JobFailure::Cancelled)
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(result.status, TransferStatus::Cancelled);
        assert_eq!(store.last().status, TransferStatus::Cancelled);

        let store = MemoryStore::new();
        let cancel = CancelToken::new();
        let cancel_for_execute = cancel.clone();
        let scheduler = scheduler(5, 1, 1);
        let run = scheduler.run(
            job("cancel-backoff", "local"),
            cancel.clone(),
            store.clone(),
            move |_job, _control| {
                let cancel = cancel_for_execute.clone();
                async move {
                    cancel.cancel();
                    Err(JobFailure::Retryable("retry me".to_owned()))
                }
            },
        );
        let result = run.await.unwrap();
        assert_eq!(result.status, TransferStatus::Cancelled);
    }

    #[tokio::test]
    async fn scheduler_enforces_global_and_per_provider_concurrency() {
        let active_global = Arc::new(AtomicUsize::new(0));
        let max_global = Arc::new(AtomicUsize::new(0));
        let active_provider =
            Arc::new(Mutex::new(std::collections::HashMap::<String, usize>::new()));
        let max_provider = Arc::new(AtomicUsize::new(0));
        let scheduler = Arc::new(scheduler(1, 2, 1));
        let mut handles = Vec::new();
        for index in 0..8 {
            let provider = if index % 2 == 0 { "local" } else { "google" };
            let scheduler = Arc::clone(&scheduler);
            let active_global = Arc::clone(&active_global);
            let max_global = Arc::clone(&max_global);
            let active_provider = Arc::clone(&active_provider);
            let max_provider = Arc::clone(&max_provider);
            let store = MemoryStore::new();
            handles.push(tokio::spawn(async move {
                scheduler
                    .run(
                        job(&format!("job-{index}"), provider),
                        CancelToken::new(),
                        store,
                        move |_job, _control| {
                            let active_global = Arc::clone(&active_global);
                            let max_global = Arc::clone(&max_global);
                            let active_provider = Arc::clone(&active_provider);
                            let max_provider = Arc::clone(&max_provider);
                            async move {
                                let global = active_global.fetch_add(1, Ordering::SeqCst) + 1;
                                max_global.fetch_max(global, Ordering::SeqCst);
                                {
                                    let mut providers = active_provider.lock().unwrap();
                                    let count = providers.entry(provider.to_owned()).or_insert(0);
                                    *count += 1;
                                    max_provider.fetch_max(*count, Ordering::SeqCst);
                                }
                                tokio::time::sleep(Duration::from_millis(20)).await;
                                active_global.fetch_sub(1, Ordering::SeqCst);
                                active_provider
                                    .lock()
                                    .unwrap()
                                    .entry(provider.to_owned())
                                    .and_modify(|count| *count -= 1);
                                Ok(())
                            }
                        },
                    )
                    .await
                    .unwrap()
            }));
        }
        for handle in handles {
            assert_eq!(handle.await.unwrap().status, TransferStatus::Completed);
        }
        assert!(max_global.load(Ordering::SeqCst) <= 2);
        assert!(max_provider.load(Ordering::SeqCst) <= 1);
    }

    #[tokio::test]
    async fn cancelled_waiter_does_not_start() {
        let store = MemoryStore::new();
        let cancel = CancelToken::new();
        cancel.cancel();
        let result = scheduler(3, 1, 1)
            .run(
                job("cancel-before", "local"),
                cancel,
                store.clone(),
                |_job, _control| async { panic!("should not execute") },
            )
            .await
            .unwrap();
        assert_eq!(result.status, TransferStatus::Cancelled);
        assert_eq!(result.attempts, 0);
    }

    #[tokio::test]
    async fn progress_reports_update_and_persist_job() {
        let store = MemoryStore::new();
        let result = scheduler(2, 1, 1)
            .run(
                job("progress", "local"),
                CancelToken::new(),
                store.clone(),
                |_job, control| async move {
                    control.report_progress(4, Some(10));
                    control.report_progress(10, Some(10));
                    Ok(())
                },
            )
            .await
            .unwrap();
        assert_eq!(result.transferred, 10);
        assert_eq!(result.total, Some(10));
        assert_eq!(result.status, TransferStatus::Completed);
        assert!(store
            .saved
            .lock()
            .unwrap()
            .iter()
            .any(|saved| saved.transferred == 10 && saved.total == Some(10)));
    }

    #[tokio::test]
    async fn paused_job_waits_until_resumed() {
        let store = MemoryStore::new();
        let paused = PauseToken::new();
        paused.pause();
        let started = Arc::new(AtomicBool::new(false));
        let execute_started = Arc::clone(&started);
        let paused_run = paused.clone();
        let handle = tokio::spawn(async move {
            scheduler(2, 1, 1)
                .run_with_pause(
                    job("paused", "local"),
                    CancelToken::new(),
                    paused_run,
                    store,
                    move |_job, control| {
                        let started = Arc::clone(&execute_started);
                        async move {
                            control.wait_if_paused().await;
                            started.store(true, Ordering::SeqCst);
                            Ok(())
                        }
                    },
                )
                .await
                .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!started.load(Ordering::SeqCst));
        paused.resume();
        let result = tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("paused job should finish after resume")
            .unwrap();
        assert_eq!(result.status, TransferStatus::Completed);
        assert!(started.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn active_job_is_rejected() {
        let store = MemoryStore::new();
        let mut active = job("active", "local");
        active.status = TransferStatus::Running;
        let result = scheduler(3, 1, 1)
            .run(active, CancelToken::new(), store, |_job, _control| async {
                Ok(())
            })
            .await;
        assert!(matches!(result, Err(SchedulerError::AlreadyActive)));
    }
}
