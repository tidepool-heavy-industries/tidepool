//! Invocation-owned CPU accounting. A segment never outlives its executing thread.
//!
//! Policy is supplied by the host. Neither yielding nor starting another native
//! entry resets the shared allowance. Sampling is separate from cancellation
//! admission: callers must settle a failed segment before reporting success.

use std::{
    marker::PhantomData,
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, OnceLock,
    },
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct CpuBudgetSnapshot {
    pub limit_ns: u64,
    pub consumed_ns: u64,
}

impl std::fmt::Display for CpuBudgetSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "used {:.3} CPU seconds; limit {:.3} CPU seconds",
            self.consumed_ns as f64 / 1_000_000_000.0,
            self.limit_ns as f64 / 1_000_000_000.0
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CpuAccountingFailure {
    #[error("execution CPU budget exceeded ({0})")]
    Exceeded(CpuBudgetSnapshot),
    #[error("execution CPU clock unavailable (OS error {0})")]
    ClockUnavailable(i32),
    #[error("execution CPU clock regressed or returned an invalid value")]
    ClockRegressed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("execution CPU allowance must be positive and representable in nanoseconds")]
pub struct CpuBudgetConfigError;

#[derive(Debug)]
pub struct ExecutionCpuBudget {
    limit_ns: u64,
    consumed_ns: AtomicU64,
    failure: OnceLock<CpuAccountingFailure>,
}

impl ExecutionCpuBudget {
    pub fn new(limit: Duration) -> Result<Self, CpuBudgetConfigError> {
        let limit_ns = u64::try_from(limit.as_nanos()).map_err(|_| CpuBudgetConfigError)?;
        if limit_ns == 0 {
            return Err(CpuBudgetConfigError);
        }
        Ok(Self {
            limit_ns,
            consumed_ns: AtomicU64::new(0),
            failure: OnceLock::new(),
        })
    }

    pub fn snapshot(&self) -> CpuBudgetSnapshot {
        CpuBudgetSnapshot {
            limit_ns: self.limit_ns,
            consumed_ns: self.consumed_ns.load(Ordering::Acquire),
        }
    }

    pub fn failure(&self) -> Option<CpuAccountingFailure> {
        self.failure.get().copied()
    }

    fn record_failure(&self, failure: CpuAccountingFailure) -> CpuAccountingFailure {
        *self.failure.get_or_init(|| failure)
    }

    pub fn check(&self) -> Result<(), CpuAccountingFailure> {
        if let Some(failure) = self.failure() {
            return Err(failure);
        }
        let snapshot = self.snapshot();
        if snapshot.consumed_ns >= snapshot.limit_ns {
            Err(self.record_failure(CpuAccountingFailure::Exceeded(snapshot)))
        } else {
            Ok(())
        }
    }

    fn charge(&self, elapsed: u64) -> Result<(), CpuAccountingFailure> {
        // Saturation preserves exhaustion even when concurrent segments finish
        // after cutoff. No wrapping counter can admit more work.
        let _ = self
            .consumed_ns
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                Some(used.saturating_add(elapsed))
            });
        self.check()
    }
}

/// A synchronous, thread-affine accounting interval. Nesting is managed by the
/// engine's execution scope, not by creating another segment for the same work.
pub struct CpuSegment {
    budget: Arc<ExecutionCpuBudget>,
    sampled_ns: Option<u64>,
    // Thread CPU clocks are unrelated across worker threads.
    _thread: PhantomData<Rc<()>>,
}

impl CpuSegment {
    pub fn enter(budget: Arc<ExecutionCpuBudget>) -> Result<Self, CpuAccountingFailure> {
        budget.check()?;
        let sampled_ns = thread_cpu_ns().map_err(|error| budget.record_failure(error))?;
        Ok(Self {
            budget,
            sampled_ns: Some(sampled_ns),
            _thread: PhantomData,
        })
    }

    pub fn sample(&mut self) -> Result<(), CpuAccountingFailure> {
        let now = thread_cpu_ns().map_err(|error| self.budget.record_failure(error))?;
        self.sample_at(now)
    }

    fn sample_at(&mut self, now: u64) -> Result<(), CpuAccountingFailure> {
        match &mut self.sampled_ns {
            Some(previous) => charge_interval(&self.budget, previous, now)
                .map_err(|error| self.budget.record_failure(error)),
            None => self.budget.check(),
        }
    }

    /// End accounting before the caller releases its result for publication.
    /// Drop will not charge work after this explicit completion sample.
    pub fn finish(mut self) -> Result<(), CpuAccountingFailure> {
        let result = self.sample();
        self.sampled_ns = None;
        result
    }
}

impl Drop for CpuSegment {
    fn drop(&mut self) {
        // Unwind accounting only. Successful callers must explicitly sample
        // while their results and roots can still be refused and released.
        if self.sampled_ns.is_some() {
            let _ = self.sample();
        }
    }
}

fn charge_interval(
    budget: &ExecutionCpuBudget,
    previous: &mut u64,
    now: u64,
) -> Result<(), CpuAccountingFailure> {
    let elapsed = now
        .checked_sub(*previous)
        .ok_or(CpuAccountingFailure::ClockRegressed)?;
    *previous = now;
    budget.charge(elapsed)
}

fn thread_cpu_ns() -> Result<u64, CpuAccountingFailure> {
    #[cfg(test)]
    if let Some(value) = TEST_THREAD_CPU_CLOCK.with(|clock| {
        let mut clock = clock.borrow_mut();
        let clock = clock.as_mut()?;
        let value = clock.values[clock.reads.min(clock.values.len() - 1)];
        clock.reads += 1;
        Some(value)
    }) {
        return value;
    }
    let mut value = std::mem::MaybeUninit::<libc::timespec>::uninit();
    // SAFETY: clock_gettime initializes the timespec on success.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, value.as_mut_ptr()) } != 0 {
        return Err(CpuAccountingFailure::ClockUnavailable(
            std::io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(libc::EIO),
        ));
    }
    let value = unsafe { value.assume_init() };
    let seconds = u64::try_from(value.tv_sec).map_err(|_| CpuAccountingFailure::ClockRegressed)?;
    let nanos = u64::try_from(value.tv_nsec).map_err(|_| CpuAccountingFailure::ClockRegressed)?;
    if nanos >= 1_000_000_000 {
        return Err(CpuAccountingFailure::ClockRegressed);
    }
    seconds
        .checked_mul(1_000_000_000)
        .and_then(|s| s.checked_add(nanos))
        .ok_or(CpuAccountingFailure::ClockRegressed)
}

#[cfg(test)]
struct TestThreadCpuClock {
    values: Vec<Result<u64, CpuAccountingFailure>>,
    reads: usize,
}

#[cfg(test)]
thread_local! {
    static TEST_THREAD_CPU_CLOCK: std::cell::RefCell<Option<TestThreadCpuClock>> = const { std::cell::RefCell::new(None) };
}

/// The final supplied sample remains stable. This clock is thread-local and
/// restored even when an actual engine test unwinds.
#[cfg(test)]
pub(crate) fn with_test_cpu_clock<T>(
    values: &[Result<u64, CpuAccountingFailure>],
    operation: impl FnOnce() -> T,
) -> T {
    assert!(!values.is_empty());
    struct Restore(Option<TestThreadCpuClock>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_THREAD_CPU_CLOCK.with(|clock| {
                *clock.borrow_mut() = self.0.take();
            });
        }
    }
    let _restore = Restore(TEST_THREAD_CPU_CLOCK.with(|clock| {
        clock.replace(Some(TestThreadCpuClock {
            values: values.to_vec(),
            reads: 0,
        }))
    }));
    operation()
}

#[cfg(test)]
pub(crate) fn test_cpu_clock_reads() -> usize {
    TEST_THREAD_CPU_CLOCK.with(|clock| clock.borrow().as_ref().expect("scoped test clock").reads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_refuses_zero_and_overflow() {
        assert!(ExecutionCpuBudget::new(Duration::ZERO).is_err());
        assert!(ExecutionCpuBudget::new(Duration::MAX).is_err());
    }

    #[test]
    fn segments_charge_only_deltas_and_share_exhaustion() {
        let budget = Arc::new(ExecutionCpuBudget::new(Duration::from_nanos(100)).unwrap());
        let (mut first, mut second) = (1000, 9000);
        charge_interval(&budget, &mut first, 1040).unwrap();
        charge_interval(&budget, &mut first, 1045).unwrap();
        charge_interval(&budget, &mut second, 9054).unwrap();
        assert_eq!(budget.snapshot().consumed_ns, 99);
        assert_eq!(
            charge_interval(&budget, &mut second, 9055),
            Err(CpuAccountingFailure::Exceeded(CpuBudgetSnapshot {
                limit_ns: 100,
                consumed_ns: 100
            }))
        );
        assert!(CpuSegment::enter(budget.clone()).is_err());
        assert_eq!(
            charge_interval(&budget, &mut first, 1000),
            Err(CpuAccountingFailure::ClockRegressed)
        );
        assert_eq!(budget.snapshot().consumed_ns, 100);
    }

    #[test]
    fn real_thread_cpu_segment_excludes_sleep_time() {
        let limit = Duration::from_millis(50);
        let budget = Arc::new(ExecutionCpuBudget::new(limit).unwrap());
        let segment = CpuSegment::enter(budget.clone()).unwrap();
        let wall_start = std::time::Instant::now();
        std::thread::sleep(Duration::from_millis(150));
        assert!(wall_start.elapsed() > limit);
        segment
            .finish()
            .expect("sleeping beyond the allowance consumes wall time, not thread CPU");
        assert!(budget.snapshot().consumed_ns < budget.snapshot().limit_ns);
        assert_eq!(budget.failure(), None);
    }

    #[test]
    fn concurrent_charges_cannot_lose_usage_or_wrap() {
        let budget = Arc::new(ExecutionCpuBudget::new(Duration::from_nanos(1000)).unwrap());
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let budget = &budget;
                scope.spawn(move || {
                    for _ in 0..100 {
                        let _ = budget.charge(3);
                    }
                });
            }
        });
        assert_eq!(budget.snapshot().consumed_ns, 1200);
        let _ = budget.charge(u64::MAX);
        assert_eq!(budget.snapshot().consumed_ns, u64::MAX);
        assert!(budget.check().is_err());
    }
}
