//! Fetches the wagers, keeps the last snapshot that parsed, and tells the widget what changed.
use bmc_wasm_sdk::*;

use crate::feed::Bet;
use crate::model::finished;

const FEED: &str = "https://nexus.braiinsforge.com/api/v1/data/kicomtracker/wagers";
const SNAPSHOT: &str = "kicom.snapshot.v2";
// A snapshot in the aox.cz feed format, which nothing reads.
const UNREAD_SNAPSHOT: &str = "kicom.snapshot.v1";
const MAX_BODY_BYTES: usize = 512_000;

pub enum Update {
    Snapshot(Vec<Bet>),
    Failed,
}

pub struct FeedSource {
    poll: Poll,
    on_update: Notify<Update>,
}

pub type Source = Part<FeedSource>;

fn interval() -> u32 {
    let minutes = params::current().get_i32("refresh_minutes").unwrap_or(15);
    (minutes.clamp(5, 60) as u32) * 60_000
}

impl FeedSource {
    pub fn new(on_update: Notify<Update>) -> Source {
        Part::new_cyclic(|me| Self {
            poll: Poll::register(
                me,
                Self::build_request,
                Self::on_reply,
                PollConfig {
                    interval_ms: Some(interval()),
                    ..Default::default()
                },
            ),
            on_update,
        })
    }

    /// The snapshot an earlier run saved, if it still parses.
    pub fn restore() -> Option<Vec<Bet>> {
        kv::delete(UNREAD_SNAPSHOT);
        kv::get(SNAPSHOT)
            .filter(|body| body.len() <= MAX_BODY_BYTES)
            .and_then(|body| parse_snapshot(&body))
    }

    /// Apply a changed refresh interval now.
    pub fn retune(&self) {
        self.poll.set_interval(interval());
        self.poll.invalidate();
    }

    fn build_request(&mut self, _poll: &Poll) -> Option<FetchSpec> {
        Some(FetchSpec::get(FEED))
    }

    fn on_reply(&mut self, _poll: &Poll, response: &FetchResponse) -> Verdict {
        let (update, verdict) = judge(response.status, response.body());
        self.on_update.send(update);
        verdict
    }
}

fn judge(status: u32, body: &[u8]) -> (Update, Verdict) {
    let answered = (200..300).contains(&status);
    let parsed = if answered && body.len() <= MAX_BODY_BYTES {
        parse_snapshot(body)
    } else {
        None
    };
    if let Some(bets) = parsed {
        kv::set(SNAPSHOT, body);
        (Update::Snapshot(bets), Verdict::Accept)
    } else if answered {
        // A body that does not parse, such as a newer schema, fails the next try too,
        // so it waits the interval rather than `retry_ms`.
        (Update::Failed, Verdict::RetryAfter(interval()))
    } else {
        (Update::Failed, Verdict::Accept)
    }
}

fn parse_snapshot(body: &[u8]) -> Option<Vec<Bet>> {
    let (mut bets, _) = crate::feed::parse(body)?;
    // Persist retention state only after the entire snapshot has been validated.
    for bet in &mut bets {
        let key = format!("kicom.closed.{}", bet.id);
        if !finished(&bet.status) {
            kv::delete(&key);
            bet.closed = None;
        } else if bet.closed.is_none() {
            bet.closed = Some(
                kv::get_string(&key)
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or_else(|| {
                        let now = SystemTime::now().unix_secs;
                        kv::set(&key, now.to_string().as_bytes());
                        now
                    }),
            );
        }
    }
    Some(bets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmc_wasm_sdk::wasm_test;

    const WAGERS: &str = include_str!("../tests/fixtures/wagers-v1.json");
    const UNRESOLVED: &str = "vzorkoin-cena-2026";

    fn oversized() -> String {
        // Whitespace keeps it valid JSON, so only the size can refuse it.
        format!("{WAGERS}{}", " ".repeat(MAX_BODY_BYTES))
    }

    /// The fixture with its open bets resolved, none of them carrying a date.
    fn resolved() -> String {
        WAGERS.replace("\"status\": \"open\"", "\"status\": \"won\"")
    }

    fn closed_at(bets: &[Bet], id: &str) -> Option<i64> {
        bets.iter()
            .find(|b| b.id == id)
            .expect("BUG: the fixture lists the bet")
            .closed
    }

    #[wasm_test]
    fn a_valid_snapshot_is_shown_and_saved_for_the_next_start() {
        let (Update::Snapshot(bets), Verdict::Accept) = judge(200, WAGERS.as_bytes()) else {
            panic!("a valid feed is shown and accepted");
        };
        assert_eq!(bets.len(), 13);
        assert_eq!(
            FeedSource::restore().map(|bets| bets.len()),
            Some(13),
            "the next start shows it before the first fetch"
        );
    }

    #[wasm_test]
    fn an_unreadable_answer_keeps_the_saved_snapshot_and_waits_the_interval() {
        judge(200, WAGERS.as_bytes());
        let newer = WAGERS.replace("\"schema_version\": 1", "\"schema_version\": 2");
        assert!(matches!(
            judge(200, newer.as_bytes()),
            (Update::Failed, Verdict::RetryAfter(ms)) if ms == interval()
        ));
        assert!(
            FeedSource::restore().is_some(),
            "a schema the widget cannot read must not replace the snapshot"
        );
    }

    #[wasm_test]
    fn a_failed_request_leaves_the_retry_to_the_poll() {
        assert!(matches!(
            judge(503, WAGERS.as_bytes()),
            (Update::Failed, Verdict::Accept)
        ));
        assert!(
            FeedSource::restore().is_none(),
            "an error page is not saved, even one that parses"
        );
    }

    #[wasm_test]
    fn a_body_over_the_cap_is_refused_unparsed() {
        assert!(matches!(
            judge(200, oversized().as_bytes()),
            (Update::Failed, Verdict::RetryAfter(_))
        ));
        assert!(FeedSource::restore().is_none());
    }

    #[wasm_test]
    fn a_saved_snapshot_over_the_cap_is_not_restored() {
        kv::set(SNAPSHOT, oversized().as_bytes());
        assert!(FeedSource::restore().is_none());
    }

    #[wasm_test]
    fn a_result_without_a_date_counts_from_when_it_was_first_seen_closed() {
        let resolved = resolved();
        let first = parse_snapshot(resolved.as_bytes()).expect("the fixture parses");
        assert_eq!(
            closed_at(&first, UNRESOLVED),
            Some(SystemTime::now().unix_secs)
        );
        kv::set(&format!("kicom.closed.{UNRESOLVED}"), b"100");
        let later = parse_snapshot(resolved.as_bytes()).expect("the fixture parses");
        assert_eq!(
            closed_at(&later, UNRESOLVED),
            Some(100),
            "a refresh must not restart the retention period"
        );
    }

    #[wasm_test]
    fn a_reopened_bet_forgets_when_it_closed() {
        kv::set(&format!("kicom.closed.{UNRESOLVED}"), b"100");
        let open = parse_snapshot(WAGERS.as_bytes()).expect("the fixture parses");
        assert_eq!(closed_at(&open, UNRESOLVED), None);
        let resolved = resolved();
        let closed = parse_snapshot(resolved.as_bytes()).expect("the fixture parses");
        assert_eq!(
            closed_at(&closed, UNRESOLVED),
            Some(SystemTime::now().unix_secs),
            "closing again starts a new retention period"
        );
    }
}
