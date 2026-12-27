//! The columns the list can show beside each name, picked one by one in a
//! small panel (`i`) where each has its own letter.

use std::time::SystemTime;

use serde::Deserialize;

use crate::fs::{Entry, Kind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    Size,
    Modified,
    Created,
    Kind,
    Permissions,
}

impl Column {
    /// Every column, in the order they stand in the list.
    pub const ALL: [Column; 5] = [
        Column::Kind,
        Column::Size,
        Column::Modified,
        Column::Created,
        Column::Permissions,
    ];

    /// The letter that turns it on or off in the panel.
    pub fn letter(self) -> &'static str {
        match self {
            Column::Size => "s",
            Column::Modified => "m",
            Column::Created => "c",
            Column::Kind => "k",
            Column::Permissions => "p",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Column::Size => "Size",
            Column::Modified => "Modified",
            Column::Created => "Created",
            Column::Kind => "Kind",
            Column::Permissions => "Permissions",
        }
    }

    pub fn for_letter(letter: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.letter() == letter)
    }

    /// How wide it is in the list.
    pub fn width(self) -> f32 {
        match self {
            Column::Size => 64.0,
            Column::Modified | Column::Created => 104.0,
            Column::Kind => 80.0,
            Column::Permissions => 84.0,
        }
    }

    /// Whether its values line up on the right, like numbers.
    pub fn right(self) -> bool {
        self == Column::Size
    }

    /// What it says for `entry`; empty when there is nothing to say.
    pub fn value(self, entry: &Entry, kind: impl FnOnce(&Entry) -> String) -> String {
        match self {
            Column::Size if entry.kind == Kind::File => crate::fs::format_size(entry.size),
            Column::Size => String::new(),
            Column::Modified => entry.modified.map(short_date).unwrap_or_default(),
            Column::Created => entry.created.map(short_date).unwrap_or_default(),
            Column::Kind => kind(entry),
            Column::Permissions => permissions(entry.mode),
        }
    }
}

/// Puts `columns` in list order, without repeats.
pub fn tidy(columns: &mut Vec<Column>) {
    columns.sort_by_key(|c| Column::ALL.iter().position(|a| a == c));
    columns.dedup();
}

/// "27 Dec 14:05" this year, "27 Dec 2025" before.
fn short_date(time: SystemTime) -> String {
    use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
    let Ok(timestamp) = Timestamp::try_from(time) else {
        return String::new();
    };
    let tz = TimeZone::system();
    let date = timestamp.to_zoned_datetime(tz.clone());
    let now = ZonedDateTime::now().with_time_zone(tz);
    let format = if date.year() == now.year() {
        "%-d %b %H:%M"
    } else {
        "%-d %b %Y"
    };
    date.strftime(format).to_string()
}

/// `rwxr-xr-x`, as `ls` shows it.
pub fn permissions(mode: u32) -> String {
    let bits = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    bits.iter()
        .map(|&(bit, c)| if mode & bit != 0 { c } else { '-' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_names_and_order() {
        for column in Column::ALL {
            assert_eq!(Column::for_letter(column.letter()), Some(column));
        }
        assert_eq!(permissions(0o755), "rwxr-xr-x");
        assert_eq!(permissions(0o640), "rw-r-----");
        let mut columns = vec![Column::Modified, Column::Size, Column::Modified];
        tidy(&mut columns);
        assert_eq!(columns, [Column::Size, Column::Modified]);
        let parsed: Vec<Column> = toml::from_str::<std::collections::HashMap<String, Vec<Column>>>(
            "d = [\"size\", \"permissions\"]",
        )
        .unwrap()
        .remove("d")
        .unwrap();
        assert_eq!(parsed, [Column::Size, Column::Permissions]);
    }
}
