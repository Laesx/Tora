//! What the app's memory is made of.

/// What was measured, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measured {
    /// As the system shows it
    pub total: u64,
    /// Everything Tora's own code allocated, the next two included
    pub own: u64,
    pub covers: u64,
    pub list: u64,
    pub database: u64,
    pub graphics: u64,
    pub libraries: u64,
    pub threads: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub label: &'static str,
    /// What it is
    pub info: &'static str,
    pub bytes: u64,
    /// Tora's data; else what the system and its libraries need
    pub own: bool,
}

/// The parts, largest first. Together they are the total, unless the system moved some of it out of RAM.
pub fn parts(m: &Measured) -> Vec<Part> {
    let known = m.own + m.database + m.graphics + m.libraries + m.threads;
    let part = |label, info, bytes, own| Part { label, info, bytes, own };
    let mut all = vec![
        part("Covers", "Pictures on screen and the last ones seen. At most about 32 MB, more only if that many are on screen.", m.covers, true),
        part("Anime list", "Your list and its search.", m.list, true),
        part("Database", "What SQLite keeps at hand of your library.", m.database, true),
        part(
            "Rest of Tora",
            "The interface, fonts, file matching, feeds, pages you opened.",
            m.own.saturating_sub(m.covers + m.list),
            true,
        ),
        part("Graphics", "On its way to the graphics card.", m.graphics, false),
        part("System libraries", "What Windows' and the graphics driver's files need for themselves.", m.libraries, false),
        part("Threads", "The working space of each thread.", m.threads, false),
        part(
            "Driver and reserve",
            "The graphics driver's data, and memory that was freed and is kept for what comes next.",
            m.total.saturating_sub(known),
            false,
        ),
    ];
    all.retain(|p| p.bytes > 0);
    all.sort_by_key(|p| std::cmp::Reverse(p.bytes));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_make_the_total() {
        let m = Measured { total: 130, own: 50, covers: 30, list: 8, database: 6, graphics: 10, libraries: 12, threads: 0 };
        let all = parts(&m);
        assert_eq!(all.iter().map(|p| p.bytes).sum::<u64>(), 130);
        assert!(all.windows(2).all(|w| w[0].bytes >= w[1].bytes));
        assert!(!all.iter().any(|p| p.label == "Threads"));
        assert_eq!(all.iter().find(|p| p.label == "Rest of Tora").unwrap().bytes, 12);
    }

    #[test]
    fn what_was_moved_out_of_ram_leaves_no_rest() {
        let m = Measured { total: 20, own: 50, covers: 30, ..Default::default() };
        assert!(!parts(&m).iter().any(|p| p.label == "Driver and reserve"));
    }
}
