//! Sparse rotation and exact work ranges. A missing slot never stands for
//! another slot's timestamp, even if a different slot supplies the cover.
pub(super) fn choose(
    frames: usize,
    previous: Option<usize>,
    tick: usize,
    advance: bool,
    pts: impl Fn(usize) -> Option<i64>,
) -> Option<(usize, bool)> {
    let current = previous.filter(|&s| pts(s).is_some());
    let first = current.unwrap_or(tick);
    let valid = (0..frames).map(|i| (first + i) % frames);
    let mut available = valid.filter_map(|slot| Some((slot, pts(slot)?)));
    let (slot, time) = available.next()?;
    let next = available.find(|&(_, other)| time != other);
    Some(match next {
        Some((next, _)) if current.is_some() && advance => (next, true),
        Some(_) => (slot, true),
        None => (slot, false),
    })
}

#[cfg(any(test, target_os = "android"))]
pub(super) fn missing(
    range: std::ops::Range<usize>,
    skip: u16,
) -> impl Iterator<Item = std::ops::Range<usize>> {
    let mut start = range.start;
    std::iter::from_fn(move || {
        start = (start..range.end).find(|s| skip & (1 << s) == 0)?;
        let run = start
            ..(start + 1..range.end)
                .find(|s| skip & (1 << s) != 0)
                .unwrap_or(range.end);
        start = run.end;
        Some(run)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_skips_all_valid_and_deferred_slots() {
        let mut tail = missing(4..10, 0b1111111);
        assert_eq!(tail.next(), Some(7..10));
        assert!(tail.next().is_none());
        let skip = (1 << 4) | (1 << 6) | (1 << 9);
        assert_eq!(missing(4..10, skip).collect::<Vec<_>>(), [5..6, 7..9]);
        assert_eq!(missing(1..7, u16::MAX).count(), 0);
    }

    #[test]
    fn rotate_only_available_distinct_frames_without_jumping_on_upload() {
        let pts = |s| match s {
            2 | 3 => Some(123),
            7 => Some(789),
            _ => None,
        };
        assert_eq!(choose(10, None, 0, false, pts), Some((2, true)));
        assert_eq!(choose(10, Some(2), 3, true, pts), Some((7, true)));
        assert_eq!(choose(10, Some(7), 4, true, pts), Some((2, true)));
        let augmented = |s| if s == 5 { Some(555) } else { pts(s) };
        assert_eq!(choose(10, Some(2), 5, false, augmented), Some((2, true)));
        assert_eq!(choose(10, Some(2), 6, true, augmented), Some((5, true)));
        assert_eq!(choose(10, None, 0, false, |_| None), None);
        assert_eq!(choose(10, None, 0, false, |_| Some(123)), Some((0, false)));
    }
}
