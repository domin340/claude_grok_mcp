//! The daily spending limit, shared by every copy of the server through one small file.

use std::fs::File;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::dates;

/// xAI reports costs in units of 1/10,000,000,000 of a dollar.
pub const DOLLAR: u64 = 10_000_000_000;

pub fn dollars(ticks: u64) -> String {
    // Rounded up, so a cost never looks smaller than it is.
    let parts = ticks.div_ceil(DOLLAR / 10_000);
    format!("${}.{:04}", parts / 10_000, parts % 10_000)
}

#[derive(Serialize, Deserialize, Default)]
struct Ledger {
    day: String,
    spent: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetError {
    /// What is already spent today.
    LimitReached(u64),
    /// Paid calls stop when spending can't be tracked.
    CannotTrack,
}

pub struct Budget {
    file: PathBuf,
    limit: u64,
}

impl Budget {
    pub fn new(folder: &Path, limit: u64) -> Self {
        Self { file: folder.join("spending.json"), limit }
    }

    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Runs `change` on today's total while no other copy of the server can touch it.
    fn update<T>(
        &self,
        change: impl FnOnce(&mut u64) -> Result<T, BudgetError>,
    ) -> Result<T, BudgetError> {
        let lost = |_: std::io::Error| BudgetError::CannotTrack;
        if let Some(folder) = self.file.parent() {
            std::fs::create_dir_all(folder).map_err(lost)?;
        }
        let gate = File::create(self.file.with_extension("lock")).map_err(lost)?;
        gate.lock().map_err(lost)?;
        let today = dates::format(dates::today());
        let mut ledger: Ledger = match std::fs::read(&self.file) {
            Ok(text) => serde_json::from_slice(&text).map_err(|_| BudgetError::CannotTrack)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ledger::default(),
            Err(e) => return Err(lost(e)),
        };
        if ledger.day != today {
            ledger = Ledger { day: today, spent: 0 };
        }
        let before = ledger.spent;
        let result = change(&mut ledger.spent)?;
        if ledger.spent != before {
            let text = serde_json::to_vec(&ledger).map_err(|_| BudgetError::CannotTrack)?;
            crate::files::replace(&self.file, &text).map_err(lost)?;
        }
        Ok(result)
    }

    pub fn spent(&self) -> Result<u64, BudgetError> {
        self.update(|spent| Ok(*spent))
    }

    /// Sets aside the likely cost before a call. If the program stops midway, it stays counted.
    pub fn reserve(&self, amount: u64) -> Result<(), BudgetError> {
        self.update(|spent| {
            let total = spent.saturating_add(amount);
            if total > self.limit {
                return Err(BudgetError::LimitReached(*spent));
            }
            *spent = total;
            Ok(())
        })
    }

    /// Swaps the reserved amount for the real cost and returns today's total.
    pub fn settle(&self, reserved: u64, actual: u64) -> Result<u64, BudgetError> {
        self.update(|spent| {
            *spent = spent.saturating_sub(reserved).saturating_add(actual);
            Ok(*spent)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::folder;

    #[test]
    fn stops_at_the_limit_and_settles() {
        let budget = Budget::new(&folder("budget"), DOLLAR);
        budget.reserve(DOLLAR * 6 / 10).unwrap();
        assert_eq!(budget.reserve(DOLLAR / 2), Err(BudgetError::LimitReached(DOLLAR * 6 / 10)));
        assert_eq!(budget.settle(DOLLAR * 6 / 10, DOLLAR / 10), Ok(DOLLAR / 10));
        budget.reserve(DOLLAR / 2).unwrap();
        assert_eq!(budget.spent(), Ok(DOLLAR * 6 / 10));
    }

    #[test]
    fn a_new_day_starts_at_zero() {
        let dir = folder("day");
        std::fs::write(dir.join("spending.json"), r#"{"day":"2020-01-01","spent":99999999999999}"#).unwrap();
        assert_eq!(Budget::new(&dir, DOLLAR).spent(), Ok(0));
    }

    #[test]
    fn a_damaged_file_stops_spending() {
        let dir = folder("damaged");
        std::fs::write(dir.join("spending.json"), "oops").unwrap();
        assert_eq!(Budget::new(&dir, DOLLAR).reserve(1), Err(BudgetError::CannotTrack));
    }

    #[test]
    fn copies_of_the_server_share_one_limit() {
        let dir = folder("shared");
        let allowed: usize = std::thread::scope(|s| {
            let runs: Vec<_> = (0..8)
                .map(|_| s.spawn(|| (0..10).filter(|_| Budget::new(&dir, 25).reserve(1).is_ok()).count()))
                .collect();
            runs.into_iter().map(|r| r.join().unwrap()).sum()
        });
        assert_eq!(allowed, 25);
    }

    #[test]
    fn money_is_rounded_up() {
        assert_eq!(dollars(37_756_000), "$0.0038");
        assert_eq!(dollars(2 * DOLLAR), "$2.0000");
        assert_eq!(dollars(1), "$0.0001");
    }
}
