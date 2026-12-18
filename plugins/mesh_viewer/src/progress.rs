//! Reports how far a read has got, and stops it once nobody wants the result.

use std::io::{self, Read};
use std::ops::ControlFlow;

/// How much of the file has to be read between two reports.
const REPORT_STEP: f32 = 0.01;

/// Wraps a reader of `len` bytes. Every percent or so it calls `report`
/// with the fraction read so far; when `report` breaks, reading fails.
pub(crate) struct ProgressReader<R, F> {
    inner: R,
    len: u64,
    read: u64,
    next_report: f32,
    report: F,
}

impl<R, F> ProgressReader<R, F>
where
    R: Read,
    F: FnMut(f32) -> ControlFlow<()>,
{
    pub(crate) fn new(inner: R, len: u64, report: F) -> Self {
        Self {
            inner,
            len,
            read: 0,
            next_report: REPORT_STEP,
            report,
        }
    }
}

impl<R, F> Read for ProgressReader<R, F>
where
    R: Read,
    F: FnMut(f32) -> ControlFlow<()>,
{
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.read += read as u64;
        let fraction = (self.read as f32 / self.len.max(1) as f32).min(1.);
        if fraction >= self.next_report {
            // The whole file is reported once, however many reads hit its end.
            self.next_report = if fraction < 1. {
                (fraction + REPORT_STEP).min(1.)
            } else {
                f32::INFINITY
            };
            if (self.report)(fraction).is_break() {
                return Err(io::Error::other("loading was cancelled"));
            }
        }
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reports_rise_in_small_steps_to_the_whole_file() {
        let bytes = vec![7; 100_000];
        let mut reports = Vec::new();
        let mut reader = ProgressReader::new(Cursor::new(&bytes), bytes.len() as u64, |fraction| {
            reports.push(fraction);
            ControlFlow::Continue(())
        });
        let mut buffer = [0; 100];
        while reader.read(&mut buffer).expect("reading continues") > 0 {}

        assert!(reports.len() >= 95 && reports.len() <= 101, "{reports:?}");
        assert!(reports.windows(2).all(|pair| pair[1] > pair[0]));
        assert_eq!(reports.last(), Some(&1.));
    }

    #[test]
    fn breaking_stops_the_read_with_an_error() {
        let bytes = vec![7; 1000];
        let mut reader = ProgressReader::new(Cursor::new(&bytes), 1000, |fraction| {
            if fraction < 0.5 {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        });
        let mut contents = Vec::new();

        let error = reader.read_to_end(&mut contents).expect_err("cancelled");

        assert_eq!(error.to_string(), "loading was cancelled");
        assert!(contents.len() < 1000);
    }

    #[test]
    fn an_empty_file_reports_nothing_and_reads_nothing() {
        let mut reported = false;
        let mut reader = ProgressReader::new(Cursor::new(Vec::new()), 0, |_| {
            reported = true;
            ControlFlow::Continue(())
        });

        assert_eq!(reader.read(&mut [0; 10]).expect("empty read"), 0);
        assert!(!reported);
    }
}
