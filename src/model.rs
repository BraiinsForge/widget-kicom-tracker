/// Only explicit source results close a bet. Unknown statuses stay visible.
pub fn finished(status: &str) -> bool {
    matches!(status, "won" | "lost" | "draw" | "cancelled")
}

pub fn visible(status: &str, closed: Option<i64>, now: i64, days: i32) -> bool {
    if !finished(status) {
        return true;
    }
    days > 0 && closed.is_some_and(|at| now.saturating_sub(at).max(0) < i64::from(days) * 86_400)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmc_wasm_sdk::wasm_test;

    #[wasm_test]
    fn retention_boundary_and_zero() {
        assert!(visible("won", Some(100), 86_499, 1));
        assert!(!visible("won", Some(100), 86_500, 1));
        assert!(!visible("lost", Some(100), 100, 0));
        assert!(!visible("won", None, 100, 3));
    }

    #[wasm_test]
    fn unresolved_and_unknown_statuses_are_not_results() {
        for status in ["open", "pending", "disputed", "new-status"] {
            assert!(visible(status, Some(0), i64::MAX, 0));
        }
        assert!(visible("draw", Some(100), 90, 3));
    }
}

#[derive(Clone, Copy)]
pub enum Step {
    Previous,
    Next,
}

/// Wrap navigation safely, including an empty or shortened feed.
pub fn navigate(index: usize, count: usize, step: Step) -> usize {
    if count == 0 {
        return 0;
    }
    let index = index.min(count - 1);
    match step {
        Step::Next => (index + 1) % count,
        Step::Previous => (index + count - 1) % count,
    }
}

#[derive(Default)]
pub struct Rotation {
    pub elapsed_ms: u32,
    pub paused: bool,
}

impl Rotation {
    pub fn tick(&mut self, delta: u32, period: u32, enabled: bool) -> bool {
        if self.paused || !enabled {
            return false;
        }
        self.elapsed_ms = self.elapsed_ms.saturating_add(delta);
        if self.elapsed_ms >= period {
            self.elapsed_ms = 0;
            true
        } else {
            false
        }
    }

    pub fn reset(&mut self) {
        self.elapsed_ms = 0;
    }
}

#[cfg(test)]
mod rotation_tests {
    use super::*;
    use bmc_wasm_sdk::wasm_test;
    #[wasm_test]
    fn navigation_wraps_and_handles_feed_changes() {
        assert_eq!(navigate(0, 6, Step::Previous), 5);
        assert_eq!(navigate(5, 6, Step::Next), 0);
        assert_eq!(navigate(99, 2, Step::Next), 0);
        assert_eq!(navigate(0, 0, Step::Previous), 0);
        assert_eq!(navigate(0, 1, Step::Next), 0);
    }
    #[wasm_test]
    fn rotation_respects_pause_details_and_manual_reset() {
        let mut timer = Rotation::default();
        assert!(!timer.tick(14_999, 15_000, true));
        assert!(timer.tick(1, 15_000, true));
        timer.paused = true;
        assert!(!timer.tick(60_000, 15_000, true));
        timer.paused = false;
        assert!(!timer.tick(60_000, 15_000, false));
        assert!(!timer.tick(10_000, 15_000, true));
        timer.reset();
        assert!(!timer.tick(5_000, 15_000, true));
    }
}

/// A path starting with `/` is relative to Nexus; a full URL is used as it is.
pub fn avatar_url(avatar: &str) -> Option<String> {
    const NEXUS: &str = "https://nexus.braiinsforge.com";
    let url = if avatar.starts_with('/') {
        format!("{NEXUS}{avatar}")
    } else if avatar.starts_with("https://") || avatar.starts_with("http://") {
        avatar.to_owned()
    } else {
        return None;
    };
    // The file name becomes the photo's cache key.
    let file = url
        .rsplit('/')
        .next()
        .expect("BUG: rsplit yields at least one piece");
    if file.is_empty()
        || !file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return None;
    }
    Some(url)
}

#[cfg(test)]
mod avatar_tests {
    use super::*;
    use bmc_wasm_sdk::wasm_test;
    #[wasm_test]
    fn resolves_paths_against_nexus_and_keeps_full_urls() {
        let url = "https://nexus.braiinsforge.com/api/v1/data/kicomtracker/avatar/Kicom21-jpg.jpg";
        assert_eq!(
            avatar_url("/api/v1/data/kicomtracker/avatar/Kicom21-jpg.jpg").as_deref(),
            Some(url)
        );
        assert_eq!(
            avatar_url(url).as_deref(),
            Some(url),
            "a full URL to the same photo resolves alike, so the cached photo stays"
        );
        for full in [
            "https://cdn.example.com/a/b.jpg",
            "http://example.com/b.jpg",
        ] {
            assert_eq!(avatar_url(full).as_deref(), Some(full));
        }
    }

    #[wasm_test]
    fn rejects_avatars_without_a_usable_file_name() {
        for invalid in [
            "",
            "Kicom21-jpg.jpg",
            "api/v1/data/kicomtracker/avatar/Kicom21-jpg.jpg",
            "ftp://example.com/b.jpg",
            "/api/v1/data/kicomtracker/avatar/",
            "https://example.com/b.jpg?size=480",
        ] {
            assert!(avatar_url(invalid).is_none(), "{invalid} must not resolve");
        }
    }
}

/// Which bet shows, and when the next one replaces it.
#[derive(Default)]
pub struct Carousel {
    selected: Option<String>,
    rotation: Rotation,
    touched: bool,
}

impl Carousel {
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// A touch keeps the rotation from moving in the frame that handles it.
    pub fn touch(&mut self) {
        self.touched = true;
    }

    /// Keep the shown bet among `ids`, rotate once `period_ms` has passed, and return its index.
    pub fn advance(&mut self, ids: &[String], delta_ms: u32, period_ms: u32) -> usize {
        let mut index = self.index(ids);
        let current = ids.get(index).cloned();
        if self.selected != current {
            self.selected = current;
            self.rotation.reset();
        }
        let touched = std::mem::take(&mut self.touched);
        if self
            .rotation
            .tick(delta_ms, period_ms, ids.len() > 1 && !touched)
        {
            index = navigate(index, ids.len(), Step::Next);
            self.selected = ids.get(index).cloned();
        }
        index
    }

    pub fn step(&mut self, ids: &[String], step: Step) {
        self.selected = ids.get(navigate(self.index(ids), ids.len(), step)).cloned();
        self.rotation.reset();
    }

    fn index(&self, ids: &[String]) -> usize {
        self.selected
            .as_ref()
            .and_then(|id| ids.iter().position(|v| v == id))
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod carousel_tests {
    use super::*;
    use bmc_wasm_sdk::wasm_test;

    const PERIOD: u32 = 15_000;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    #[wasm_test]
    fn a_refresh_that_reorders_the_bets_keeps_the_shown_one() {
        let mut carousel = Carousel::default();
        carousel.advance(&ids(&["a", "b", "c"]), 0, PERIOD);
        carousel.step(&ids(&["a", "b", "c"]), Step::Next);
        assert_eq!(carousel.advance(&ids(&["c", "b", "a"]), 0, PERIOD), 1);
        assert_eq!(
            carousel.selected(),
            Some("b"),
            "a refresh must not jump to another bet"
        );
    }

    #[wasm_test]
    fn a_bet_that_drops_out_gives_way_to_the_first() {
        let mut carousel = Carousel::default();
        carousel.advance(&ids(&["a", "b", "c"]), 0, PERIOD);
        carousel.step(&ids(&["a", "b", "c"]), Step::Next);
        assert_eq!(carousel.advance(&ids(&["a", "c"]), 0, PERIOD), 0);
        assert_eq!(carousel.selected(), Some("a"));
    }

    #[wasm_test]
    fn rotation_waits_the_period_and_wraps() {
        let mut carousel = Carousel::default();
        let bets = ids(&["a", "b"]);
        assert_eq!(carousel.advance(&bets, PERIOD - 1, PERIOD), 0);
        assert_eq!(carousel.advance(&bets, 1, PERIOD), 1);
        assert_eq!(carousel.advance(&bets, PERIOD, PERIOD), 0);
        assert_eq!(
            Carousel::default().advance(&ids(&["a"]), PERIOD, PERIOD),
            0,
            "a lone bet stays"
        );
    }

    #[wasm_test]
    fn a_touch_keeps_its_frame_from_rotating() {
        let mut carousel = Carousel::default();
        let bets = ids(&["a", "b"]);
        carousel.advance(&bets, PERIOD - 1, PERIOD);
        carousel.touch();
        assert_eq!(
            carousel.advance(&bets, 1, PERIOD),
            0,
            "a tap on Previous or Next must not race the rotation"
        );
        assert_eq!(
            carousel.advance(&bets, 1, PERIOD),
            1,
            "only that frame is held"
        );
    }

    #[wasm_test]
    fn previous_and_next_wrap_and_restart_the_timer() {
        let mut carousel = Carousel::default();
        let bets = ids(&["a", "b", "c"]);
        carousel.advance(&bets, PERIOD - 1, PERIOD);
        carousel.step(&bets, Step::Previous);
        assert_eq!(carousel.selected(), Some("c"));
        assert_eq!(
            carousel.advance(&bets, PERIOD - 1, PERIOD),
            2,
            "the bet just picked gets a full period"
        );
        carousel.step(&bets, Step::Next);
        assert_eq!(carousel.selected(), Some("a"));
    }
}
