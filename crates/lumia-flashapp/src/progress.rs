//! Counting the steps of a long operation.

use std::fmt;

/// Counts the steps of a job and tells a callback about them.
///
/// This is the `ProgressUpdater` of the original without its clock. One
/// counter can span several operations, for example all partitions of a ROM.
/// The unit is whatever the operation counts in: chunks for an FFU image,
/// parts for the manufacturing operating system, sectors for raw partitions.
///
/// What is sent to the phone never depends on whether a callback is set.
/// Flashing raw sectors is the one operation that sends the count itself:
/// the phone shows [`Progress::percentage`] on its screen.
pub struct Progress<'a> {
    total: u64,
    done: u64,
    percentage: i32,
    report: Option<Box<dyn FnMut(u64, u64) + 'a>>,
}

impl<'a> Progress<'a> {
    /// A counter for `total` steps without a callback.
    pub fn new(total: u64) -> Self {
        Self {
            total,
            done: 0,
            percentage: 0,
            report: None,
        }
    }

    /// A counter for `total` steps. `report` is called with the steps done
    /// and the total whenever the count changes.
    pub fn with_report(total: u64, report: impl FnMut(u64, u64) + 'a) -> Self {
        Self {
            report: Some(Box::new(report)),
            ..Self::new(total)
        }
    }

    /// Number of steps the job has.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Number of steps that are done.
    pub fn done(&self) -> u64 {
        self.done
    }

    /// The steps done as a percentage of the total, rounded down.
    ///
    /// It is more than 100 when more steps were counted than the job has,
    /// and 0 for a job without steps.
    pub fn percentage(&self) -> i32 {
        self.percentage
    }

    /// Sets the number of steps that are done.
    pub fn set(&mut self, done: u64) {
        if self.done == done {
            return;
        }
        self.done = done;
        self.percentage = if self.total == 0 {
            0
        } else {
            (done as f64 / self.total as f64 * 100.0) as i32
        };
        if let Some(report) = self.report.as_mut() {
            report(done, self.total);
        }
    }

    /// Counts `steps` more steps as done.
    pub fn advance(&mut self, steps: u64) {
        self.set(self.done.saturating_add(steps));
    }
}

impl fmt::Debug for Progress<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Progress")
            .field("total", &self.total)
            .field("done", &self.done)
            .field("percentage", &self.percentage)
            .field("report", &self.report.is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_are_rounded_down() {
        let mut progress = Progress::new(3);
        assert_eq!(progress.percentage(), 0);
        progress.advance(1);
        assert_eq!(progress.percentage(), 33);
        progress.advance(1);
        assert_eq!(progress.percentage(), 66);
        progress.advance(1);
        assert_eq!((progress.done(), progress.percentage()), (3, 100));
        progress.advance(3);
        assert_eq!(progress.percentage(), 200);
        assert_eq!(progress.total(), 3);
    }

    #[test]
    fn the_callback_hears_of_every_change() {
        let mut seen = Vec::new();
        {
            let mut progress = Progress::with_report(10, |done, total| seen.push((done, total)));
            progress.advance(4);
            progress.advance(0);
            progress.set(4);
            progress.set(9);
            assert!(format!("{progress:?}").contains("percentage: 90"));
        }
        assert_eq!(seen, [(4, 10), (9, 10)]);
    }

    #[test]
    fn a_job_without_steps_stays_at_zero() {
        let mut progress = Progress::new(0);
        progress.advance(5);
        assert_eq!(progress.percentage(), 0);
        progress.advance(u64::MAX);
        assert_eq!(progress.done(), u64::MAX);
    }
}
