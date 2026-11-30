//! CSS Grid values: column track lists, named areas and item placement.
//!
//! The subset covers what news and portal layouts use: fixed, percentage,
//! `fr` and `auto` columns, `repeat()` including `auto-fill`, `minmax()`,
//! `grid-template-areas`, and line or span placement. Rows are sized by
//! their content.

use std::hash::{DefaultHasher, Hash, Hasher};

/// Explicit tracks kept per template; longer lists keep the first ones.
const MAX_TRACKS: usize = 8;
const MAX_AREAS: usize = 8;
/// Columns a template may expand to, after `repeat()`.
pub(in crate::layout) const MAX_COLUMNS: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::layout) enum Track {
    Pixels(i32),
    Percent(i32),
    /// Hundredths of `fr`.
    Fraction(i32),
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::layout) struct Tracks {
    list: [Track; MAX_TRACKS],
    len: u8,
    /// The list repeats this many times; with `auto_fill`, as many times as fit.
    repeat: u8,
    auto_fill: bool,
}

impl Tracks {
    pub(in crate::layout) fn parse(
        value: &str,
        length: impl Fn(&str) -> Option<i32>,
    ) -> Option<Self> {
        let parts: Vec<&str> = super::tokens(value).collect();
        let mut tracks = Self {
            list: [Track::Auto; MAX_TRACKS],
            len: 0,
            repeat: 1,
            auto_fill: false,
        };
        if let [only] = parts[..]
            && let Some(inner) = only
                .strip_prefix("repeat(")
                .and_then(|rest| rest.strip_suffix(')'))
        {
            let (count, list) = inner.split_once(',')?;
            match count.trim() {
                "auto-fill" | "auto-fit" => tracks.auto_fill = true,
                count => tracks.repeat = count.parse::<u8>().ok()?.clamp(1, MAX_COLUMNS as u8),
            }
            for part in super::tokens(list.trim()) {
                tracks.push(track(part, &length)?);
            }
        } else {
            for part in parts {
                if let Some(inner) = part
                    .strip_prefix("repeat(")
                    .and_then(|rest| rest.strip_suffix(')'))
                {
                    let (count, list) = inner.split_once(',')?;
                    let count = count.trim().parse::<usize>().ok()?.min(MAX_TRACKS);
                    let list: Vec<Track> = super::tokens(list.trim())
                        .map(|part| track(part, &length))
                        .collect::<Option<_>>()?;
                    for _ in 0..count {
                        for track in &list {
                            tracks.push(*track);
                        }
                    }
                } else {
                    tracks.push(track(part, &length)?);
                }
            }
        }
        (tracks.len > 0).then_some(tracks)
    }

    fn push(&mut self, track: Track) {
        if usize::from(self.len) < MAX_TRACKS {
            self.list[usize::from(self.len)] = track;
            self.len += 1;
        }
    }

    /// Expands `repeat()` for the available width.
    pub(in crate::layout) fn expand(self, available: i32, gap: i32) -> Vec<Track> {
        let list = &self.list[..usize::from(self.len)];
        let times = if self.auto_fill {
            let minimum: i32 = list
                .iter()
                .map(|track| match *track {
                    Track::Pixels(pixels) => pixels.abs(),
                    Track::Percent(percent) => available * percent / 100,
                    _ => 0,
                })
                .sum::<i32>()
                .max(1);
            ((available + gap) / (minimum + gap * list.len() as i32)).max(1) as usize
        } else {
            usize::from(self.repeat)
        };
        list.iter()
            .copied()
            .cycle()
            .take((list.len() * times).min(MAX_COLUMNS))
            .collect()
    }
}

fn track(value: &str, length: &impl Fn(&str) -> Option<i32>) -> Option<Track> {
    if let Some(inner) = value
        .strip_prefix("minmax(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let (minimum, maximum) = inner.split_once(',')?;
        let (minimum, maximum) = (minimum.trim(), maximum.trim());
        // `minmax(200px, 1fr)` grows; in `auto-fill` the minimum sets the count.
        return match track(maximum, length)? {
            Track::Fraction(_) | Track::Auto => match track(minimum, length) {
                Some(Track::Pixels(pixels)) if pixels > 0 && maximum.ends_with("fr") => {
                    Some(Track::Pixels(-pixels))
                }
                _ => track(maximum, length),
            },
            fixed => Some(fixed),
        };
    }
    if let Some(number) = value.strip_suffix("fr") {
        let number: f32 = number.parse().ok()?;
        return (0.0..=100.0)
            .contains(&number)
            .then(|| Track::Fraction((number * 100.0).round() as i32));
    }
    if let Some(number) = value.strip_suffix('%') {
        let number: f32 = number.parse().ok()?;
        return (0.0..=100.0)
            .contains(&number)
            .then_some(Track::Percent(number as i32));
    }
    match value {
        "auto" | "min-content" | "max-content" => Some(Track::Auto),
        _ if value.starts_with("fit-content(") => Some(Track::Auto),
        _ => length(value)
            .filter(|pixels| (0..=8192).contains(pixels))
            .map(Track::Pixels),
    }
}

/// Column widths for `tracks`. `content` gives the widest item for `auto`
/// columns. A negative pixel track is `minmax(N px, 1fr)`: it grows like
/// `1fr` but never below N.
pub(in crate::layout) fn columns(
    tracks: &[Track],
    available: i32,
    gap: i32,
    content: impl Fn(usize) -> i32,
) -> Vec<i32> {
    let gaps = gap * (tracks.len() as i32 - 1).max(0);
    let space = (available - gaps).max(0);
    let mut widths: Vec<i32> = tracks
        .iter()
        .enumerate()
        .map(|(index, track)| match *track {
            Track::Pixels(pixels) => pixels.max(0),
            Track::Percent(percent) => space * percent / 100,
            Track::Fraction(_) => 0,
            Track::Auto => content(index).clamp(0, space),
        })
        .collect();
    let fraction = |track: &Track| match *track {
        Track::Fraction(hundredths) => hundredths,
        Track::Pixels(pixels) if pixels < 0 => 100,
        _ => 0,
    };
    let fractions: i32 = tracks.iter().map(fraction).sum();
    let used: i32 = widths.iter().sum();
    let free = space - used;
    if free > 0 && fractions > 0 {
        let mut given = 0;
        let mut weight = 0;
        for (width, track) in widths.iter_mut().zip(tracks) {
            let share = fraction(track);
            if share > 0 {
                weight += share;
                let total = free * weight / fractions;
                *width += total - given;
                given = total;
            }
        }
    } else if free > 0 && tracks.contains(&Track::Auto) {
        // Without `fr`, `auto` columns stretch to fill the row.
        let autos = tracks.iter().filter(|track| **track == Track::Auto).count() as i32;
        let mut given = 0;
        let mut seen = 0;
        for (width, track) in widths.iter_mut().zip(tracks) {
            if *track == Track::Auto {
                seen += 1;
                let total = free * seen / autos;
                *width += total - given;
                given = total;
            }
        }
    } else if free < 0 && used > 0 {
        // Too wide: shrink every column in proportion.
        for width in &mut widths {
            *width = (i64::from(*width) * i64::from(space) / i64::from(used)) as i32;
        }
    }
    // `minmax(N px, 1fr)` columns keep their minimum.
    for (width, track) in widths.iter_mut().zip(tracks) {
        if let Track::Pixels(pixels) = *track
            && pixels < 0
        {
            *width = (*width).max(-pixels);
        }
    }
    widths
}

/// One line of `grid-column` or `grid-row`: 1-based lines, negative from the
/// end, or a span. Zero means auto.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::layout) struct Placement {
    pub(in crate::layout) start: i8,
    pub(in crate::layout) end: i8,
    pub(in crate::layout) span: u8,
}

impl Placement {
    pub(in crate::layout) fn parse(value: &str) -> Option<Self> {
        let mut placement = Self::default();
        let (start, end) = value.split_once('/').unwrap_or((value, ""));
        let line = |part: &str, placement: &mut Self, is_start: bool| -> Option<()> {
            let part = part.trim();
            if part.is_empty() || part == "auto" {
                return Some(());
            }
            if let Some(span) = part.strip_prefix("span") {
                placement.span = span.trim().parse::<u8>().ok()?.clamp(1, MAX_COLUMNS as u8);
            } else {
                let number = part.parse::<i8>().ok().filter(|number| *number != 0)?;
                if is_start {
                    placement.start = number;
                } else {
                    placement.end = number;
                }
            }
            Some(())
        };
        line(start, &mut placement, true)?;
        line(end, &mut placement, false)?;
        Some(placement)
    }

    /// Resolves to a zero-based start, if explicit, and a span.
    pub(in crate::layout) fn resolve(self, count: usize) -> (Option<usize>, usize) {
        let count = count as i32;
        let line = |number: i8| -> i32 {
            let number = i32::from(number);
            if number > 0 {
                number - 1
            } else {
                count + 1 + number
            }
        };
        let start = (self.start != 0).then(|| line(self.start).clamp(0, count - 1));
        let span = match (start, self.end) {
            (Some(start), end) if end != 0 => (line(end) - start).max(1),
            _ => i32::from(self.span.max(1)),
        };
        (
            start.map(|start| start as usize),
            span.clamp(1, count) as usize,
        )
    }
}

/// Named areas from `grid-template-areas`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::layout) struct Areas {
    /// Name hash, first row, last row, first column, last column.
    list: [(u32, u8, u8, u8, u8); MAX_AREAS],
    len: u8,
    pub(in crate::layout) columns: u8,
}

impl Areas {
    pub(in crate::layout) fn parse(value: &str) -> Option<Self> {
        let mut areas = Self {
            list: [(0, 0, 0, 0, 0); MAX_AREAS],
            len: 0,
            columns: 0,
        };
        let rows = value
            .split(['"', '\''])
            .map(str::trim)
            .filter(|row| !row.is_empty());
        for (row, names) in rows.enumerate().take(MAX_COLUMNS) {
            let names: Vec<&str> = names.split_ascii_whitespace().take(MAX_COLUMNS).collect();
            areas.columns = areas.columns.max(names.len() as u8);
            for (column, name) in names.into_iter().enumerate() {
                if name.chars().all(|ch| ch == '.') {
                    continue;
                }
                let (row, column) = (row as u8, column as u8);
                let key = area_key(name);
                let count = usize::from(areas.len);
                if let Some(area) = areas.list[..count].iter_mut().find(|area| area.0 == key) {
                    area.1 = area.1.min(row);
                    area.2 = area.2.max(row);
                    area.3 = area.3.min(column);
                    area.4 = area.4.max(column);
                } else if count < MAX_AREAS {
                    areas.list[count] = (key, row, row, column, column);
                    areas.len += 1;
                }
            }
        }
        (areas.len > 0).then_some(areas)
    }

    /// Zero-based row and column of an area and its row and column spans.
    pub(in crate::layout) fn find(&self, key: u32) -> Option<(usize, usize, usize, usize)> {
        self.list[..usize::from(self.len)]
            .iter()
            .find(|area| area.0 == key)
            .map(|&(_, top, bottom, left, right)| {
                (
                    usize::from(top),
                    usize::from(bottom - top) + 1,
                    usize::from(left),
                    usize::from(right - left) + 1,
                )
            })
    }
}

/// Identifies a `grid-area` name without storing the string.
pub(in crate::layout) fn area_key(name: &str) -> u32 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    (hasher.finish() as u32).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(value: &str) -> Option<i32> {
        value.strip_suffix("px")?.parse().ok()
    }

    #[test]
    fn sizes_fixed_fraction_and_auto_columns() {
        let tracks = Tracks::parse("200px 1fr 2fr", pixels).unwrap();
        assert_eq!(
            columns(&tracks.expand(620, 10), 620, 10, |_| 0),
            [200, 133, 267]
        );
        let tracks = Tracks::parse("auto 1fr", pixels).unwrap();
        assert_eq!(columns(&tracks.expand(500, 0), 500, 0, |_| 120), [120, 380]);
        let tracks = Tracks::parse("33% 1fr 33%", pixels).unwrap();
        assert_eq!(
            columns(&tracks.expand(300, 0), 300, 0, |_| 0),
            [99, 102, 99]
        );
    }

    #[test]
    fn auto_fill_repeats_as_many_columns_as_fit() {
        let tracks = Tracks::parse("repeat(auto-fill, minmax(200px, 1fr))", pixels).unwrap();
        let list = tracks.expand(900, 20);
        assert_eq!(list.len(), 4);
        assert_eq!(columns(&list, 900, 20, |_| 0), [210, 210, 210, 210]);
        let tracks = Tracks::parse("repeat(3, 1fr)", pixels).unwrap();
        assert_eq!(tracks.expand(300, 0).len(), 3);
    }

    #[test]
    fn placements_and_areas_resolve_to_cells() {
        assert_eq!(Placement::parse("1 / -1").unwrap().resolve(3), (Some(0), 3));
        assert_eq!(Placement::parse("2/3").unwrap().resolve(3), (Some(1), 1));
        assert_eq!(Placement::parse("span 2").unwrap().resolve(3), (None, 2));
        let areas = Areas::parse(r#""a a a" "b c c""#).unwrap();
        assert_eq!(areas.columns, 3);
        assert_eq!(areas.find(area_key("a")), Some((0, 1, 0, 3)));
        assert_eq!(areas.find(area_key("c")), Some((1, 1, 1, 2)));
    }
}
