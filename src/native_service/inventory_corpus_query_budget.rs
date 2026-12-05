//! Data ceilings within ACTUAL already prepaid scope/Claim resources.
//! No Core account/queue/promise/refund/source grant or permission cache is constructed here.
use super::*;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
/// Fixed typed refusal, never source absence/empty success or an admission grant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::native_service) enum QueryBudgetExhausted {
    /// Another applicable limit stopped the stage.
    Other,
    /// The aggregate admitted read bytes reached their ceiling.
    Bytes,
    /// The aggregate admitted object examinations reached their ceiling.
    Objects,
    /// The original query wall-clock deadline elapsed.
    Millis,
}
impl QueryBudgetExhausted {
    /// Fixed public diagnostic for an exhausted data counter.
    pub(super) fn data_message(self) -> Option<&'static str> {
        match self {
            Self::Bytes => Some("actual Query byte budget exhausted"),
            Self::Objects => Some("actual Query object budget exhausted"),
            Self::Millis => Some("actual Query millisecond budget exhausted"),
            Self::Other => None,
        }
    }
}

impl std::fmt::Display for QueryBudgetExhausted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            self.data_message()
                .unwrap_or("actual Query budget exhausted"),
        )
    }
}
impl std::error::Error for QueryBudgetExhausted {}
/// Scalar DATA only: admitted bytes and source/metadata object examinations, not distinct hits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::native_service) struct DataAmount {
    pub bytes: u64,
    pub objects: u64,
}
/// Counts conservative admitted work, not measured RSS or invented completed IO.
/// Repeated source/metadata examinations are work; unavailable entries are not free objects.
/// Failed opaque calls keep their possible span. This is not a second Core resource account.
pub(in crate::native_service) struct ReadAllowance {
    used: AtomicU64,
    objects: AtomicU64,
    denied: AtomicU8,
    io: std::sync::Mutex<()>,
}
impl ReadAllowance {
    pub(in crate::native_service) fn new(used: u64) -> Self {
        Self::from_amount(DataAmount {
            bytes: used,
            objects: 0,
        })
    }
    pub(super) fn from_amount(amount: DataAmount) -> Self {
        Self {
            used: AtomicU64::new(amount.bytes),
            objects: AtomicU64::new(amount.objects),
            denied: AtomicU8::new(0),
            io: std::sync::Mutex::new(()),
        }
    }
    pub(in crate::native_service) fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }
    pub(in crate::native_service) fn amount(&self) -> DataAmount {
        DataAmount {
            bytes: self.used(),
            objects: self.objects.load(Ordering::Relaxed),
        }
    }
    /// Returns the first terminal data refusal, including on later reads.
    pub(in crate::native_service) fn check(&self) -> Result<()> {
        self.refusal().map_or(Ok(()), |reason| Err(reason.into()))
    }

    /// Supplies the original data reason after a downstream adapter maps its error.
    pub(super) fn refusal(&self) -> Option<QueryBudgetExhausted> {
        match self.denied.load(Ordering::Relaxed) {
            0 => None,
            1 => Some(QueryBudgetExhausted::Bytes),
            2 => Some(QueryBudgetExhausted::Objects),
            _ => unreachable!("only a data ceiling can stop the allowance"),
        }
    }

    /// Records a terminal refusal while the caller holds the I/O lock.
    fn refuse(&self, reason: QueryBudgetExhausted) -> anyhow::Error {
        self.denied.store(
            match reason {
                QueryBudgetExhausted::Bytes => 1,
                QueryBudgetExhausted::Objects => 2,
                QueryBudgetExhausted::Other | QueryBudgetExhausted::Millis => {
                    unreachable!("not a data ceiling")
                }
            },
            Ordering::Relaxed,
        );
        reason.into()
    }

    /// Charges one of the two data counters against its own ceiling.
    fn add(
        &self,
        counter: &AtomicU64,
        amount: u64,
        limit: u64,
        reason: QueryBudgetExhausted,
    ) -> Result<()> {
        self.check()?;
        if counter
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                n.checked_add(amount).filter(|n| *n <= limit)
            })
            .is_err()
        {
            return Err(self.refuse(reason));
        }
        Ok(())
    }
    pub(in crate::native_service) fn admit(&self, bytes: u64, limit: u64) -> Result<()> {
        let _io = self
            .io
            .lock()
            .map_err(|_| anyhow::anyhow!("actual Query read allowance poisoned"))?;
        self.add(&self.used, bytes, limit, QueryBudgetExhausted::Bytes)
    }
    pub(in crate::native_service) fn admit_object(&self, limit: u64) -> Result<()> {
        let _io = self
            .io
            .lock()
            .map_err(|_| anyhow::anyhow!("actual Query read allowance poisoned"))?;
        self.add(&self.objects, 1, limit, QueryBudgetExhausted::Objects)
    }
    /// Exclude competing admissions while the existing synchronous M1 decoder owns its complete
    /// possible byte/object span. Only known unconsumed DATA returns; Core holdings never change.
    pub(super) fn with_remaining<T>(
        &self,
        limit: DataAmount,
        call: impl FnOnce(DataAmount) -> Result<(T, DataAmount)>,
    ) -> Result<T> {
        let _io = self
            .io
            .lock()
            .map_err(|_| anyhow::anyhow!("actual Query read allowance poisoned"))?;
        self.check()?;
        let before = self.amount();
        let left = DataAmount {
            bytes: limit
                .bytes
                .checked_sub(before.bytes)
                .filter(|n| *n > 0)
                .ok_or_else(|| self.refuse(QueryBudgetExhausted::Bytes))?,
            objects: limit
                .objects
                .checked_sub(before.objects)
                .filter(|n| *n > 0)
                .ok_or_else(|| self.refuse(QueryBudgetExhausted::Objects))?,
        };
        self.used.store(limit.bytes, Ordering::Relaxed);
        self.objects.store(limit.objects, Ordering::Relaxed);
        let (value, spent) = call(left)?;
        if spent.bytes > left.bytes {
            return Err(self.refuse(QueryBudgetExhausted::Bytes));
        }
        if spent.objects > left.objects {
            return Err(self.refuse(QueryBudgetExhausted::Objects));
        }
        self.used
            .store(before.bytes + spent.bytes, Ordering::Relaxed);
        self.objects
            .store(before.objects + spent.objects, Ordering::Relaxed);
        Ok(value)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    /// A terminal byte refusal survives later attempts to admit objects.
    #[test]
    fn exact_read_ceiling_is_terminal_and_never_a_fresh_counter() {
        let budget = ReadAllowance::new(0);
        budget.admit(4, 4).unwrap();
        assert_eq!(budget.used(), 4);
        assert_eq!(
            budget.admit(1, 4).unwrap_err().downcast_ref(),
            Some(&QueryBudgetExhausted::Bytes)
        );
        assert_eq!(
            budget.admit_object(1000).unwrap_err().downcast_ref(),
            Some(&QueryBudgetExhausted::Bytes)
        );
    }
    /// A terminal object refusal survives later attempts to admit bytes.
    #[test]
    fn object_examinations_including_unavailable_are_terminal_work() {
        let budget = ReadAllowance::new(0);
        budget.admit_object(1).unwrap();
        assert_eq!(budget.amount().objects, 1);
        assert_eq!(
            budget.admit_object(1).unwrap_err().downcast_ref(),
            Some(&QueryBudgetExhausted::Objects)
        );
        assert_eq!(
            budget.admit(0, 1000).unwrap_err().downcast_ref(),
            Some(&QueryBudgetExhausted::Objects)
        );
    }
    /// A failed opaque decoder retains its possible reads under the same allowance.
    #[test]
    fn opaque_sync_read_keeps_whole_span_until_known_cursor_returns() {
        let budget = ReadAllowance::from_amount(DataAmount {
            bytes: 7,
            objects: 2,
        });
        budget
            .with_remaining(
                DataAmount {
                    bytes: 100,
                    objects: 12,
                },
                |left| {
                    assert_eq!(
                        left,
                        DataAmount {
                            bytes: 93,
                            objects: 10
                        }
                    );
                    assert_eq!(
                        budget.amount(),
                        DataAmount {
                            bytes: 100,
                            objects: 12
                        }
                    );
                    Ok((
                        (),
                        DataAmount {
                            bytes: 13,
                            objects: 3,
                        },
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            budget.amount(),
            DataAmount {
                bytes: 20,
                objects: 5
            }
        );
        budget.admit(80, 100).unwrap();
        assert_eq!(budget.used(), 100);
        let failed = ReadAllowance::new(7);
        assert!(
            failed
                .with_remaining::<()>(
                    DataAmount {
                        bytes: 100,
                        objects: 12
                    },
                    |_| Err(anyhow::anyhow!("actual opaque read failed"))
                )
                .is_err()
        );
        assert_eq!(
            failed.amount(),
            DataAmount {
                bytes: 100,
                objects: 12
            }
        );
        assert!(failed.admit(1, 100).is_err());
    }
}
